//! T.800 tile-component pipeline.
//!
//! LRCP and RLCP differ in the order of layers and resolutions. Each component
//! has independent code-block and tag-tree state, per precinct and band.
//!
//! `Mb` (the maximum number of magnitude bit-planes for a band, `Mb = εb + G −
//! 1`) is supplied per band by the `mb_for(kind, level)` closure, where `level`
//! is the band's *decomposition level* (`NL` for the LL band, `NL..=1` for the
//! detail bands) — the same key the QCD marker uses to order its step sizes.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use crate::dwt;
use crate::ebcot::{decode_code_block_with, BlockInput};
use crate::error::CodecError;
use crate::geometry::{tile_geometry, Band, BandKind, CodeBlockGeom, Rect};
use crate::markers::{CodMarker, ProgressionOrder, CODING_STYLE_EPH, CODING_STYLE_SOP};
use crate::packet::{read_packet, PrecinctState};
#[cfg(any(feature = "encode", test))]
use crate::{
    ebcot::{encode_code_block, CodedBlock},
    packet::write_packet,
};

/// Maximum tile area (samples) we will allocate for, guarding against hostile
/// dimensions (matches the codestream-level cap in the plan).
const MAX_TILE_AREA: usize = 1 << 28;

/// Decomposition level of a resolution's bands: `NL` for the coarsest
/// resolution (`r = 0`, the LL band) and for `r = 1`, decreasing to `1` at the
/// finest resolution. This mirrors `geometry`'s `n = NL − r + 1`.
fn decomposition_level(r: u8, num_levels: u8) -> u8 {
    if r == 0 {
        num_levels
    } else {
        num_levels - r + 1
    }
}

/// Validate dimensions and return the sample count `w * h`.
fn checked_area(w: u32, h: u32) -> Result<usize, CodecError> {
    if w == 0 || h == 0 {
        return Err(CodecError::InvalidData("tile has a zero dimension".into()));
    }
    let n = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| CodecError::InvalidData("tile dimensions overflow usize".into()))?;
    if n > MAX_TILE_AREA {
        return Err(CodecError::InvalidData(format!(
            "tile area {n} exceeds the {MAX_TILE_AREA} sample cap"
        )));
    }
    Ok(n)
}

/// Gather a code-block's coefficients out of the packed Mallat tile buffer.
///
/// The block rectangle is band-native; its physical position in the full tile
/// buffer is `band.placement + cb.rect.(x0, y0)`, indexed at the full tile
/// `stride`.
#[cfg(any(feature = "encode", test))]
fn gather<T: dwt::Coefficient>(
    buf: &Plane<T>,
    stride: usize,
    band: &Band,
    cb: &CodeBlockGeom,
    quantization: (u32, f32),
    mask: &[bool],
    shift: u8,
) -> Result<Vec<i128>, CodecError> {
    let (mb, step) = quantization;
    let bw = cb.rect.width() as usize;
    let bh = cb.rect.height() as usize;
    let x_off = band.placement.x_off as usize + cb.rect.x0 as usize;
    let y_off = band.placement.y_off as usize + cb.rect.y0 as usize;
    let mut v = vec![0i128; bw * bh];
    for yy in 0..bh {
        let src = (y_off + yy) * stride + x_off;
        let row = &mut v[yy * bw..yy * bw + bw];
        match buf {
            Plane::Integer(samples) => {
                for (dst, &value) in row.iter_mut().zip(&samples[src..src + bw]) {
                    *dst = i128::from(value.into());
                }
            }
            Plane::Float(samples) => {
                // T.800 E.1 dead-zone quantizer truncates toward zero.
                for (dst, &value) in row.iter_mut().zip(&samples[src..src + bw]) {
                    *dst = (value / step) as i128;
                }
            }
        }
        // Check the unscaled width too. A background coefficient with
        // an extra bit could otherwise be mistaken for a selected one.
        if row.iter().any(|v| v.unsigned_abs() >= (1u128 << mb)) {
            if mb == 37 {
                return Err(CodecError::CoefficientOverflow);
            }
            return Err(CodecError::InvalidData(format!(
                "coefficient exceeds Mb {mb} (band {:?})",
                band.kind
            )));
        }
        if shift != 0 {
            for (i, value) in row.iter_mut().enumerate() {
                if !mask.is_empty() && mask[src + i] {
                    // Mb and the encoder's shift are each at most 37.
                    *value <<= shift;
                } else if value.unsigned_abs() >= 1u128 << shift {
                    return Err(CodecError::Unsupported(
                        "Maxshift cannot separate background within 164 passes per packet and the coding magnitude limit".into(),
                    ));
                }
            }
        }
    }
    Ok(v)
}

/// Scatter a code-block's decoded coefficients back into the Mallat buffer.
fn scatter<T: Copy>(buf: &mut [T], stride: usize, band: &Band, cb: &CodeBlockGeom, coeffs: &[T]) {
    let bw = cb.rect.width() as usize;
    let bh = cb.rect.height() as usize;
    let x_off = band.placement.x_off as usize + cb.rect.x0 as usize;
    let y_off = band.placement.y_off as usize + cb.rect.y0 as usize;
    for yy in 0..bh {
        let dst = (y_off + yy) * stride + x_off;
        buf[dst..dst + bw].copy_from_slice(&coeffs[yy * bw..yy * bw + bw]);
    }
}

#[cfg(test)]
pub fn encode_tile(
    component: &[i32],
    w: u32,
    h: u32,
    num_levels: u8,
    xcb: u8,
    ycb: u8,
    mb_for: impl Fn(BandKind, u8) -> u32,
) -> Result<Vec<u8>, CodecError> {
    let cod = crate::markers::build_cod(num_levels, xcb, ycb);
    encode_components(
        vec![Plane::Integer(component.to_vec())],
        Rect::origin(w, h),
        &cod,
        &[full_resolution(&cod)],
        &crate::Jpeg2kOptions::default(),
        &[],
        None,
        None,
        &mut [],
        |_, k, l| (mb_for(k, l), 1.0),
    )
    .map(|v| v.0)
}

pub(crate) struct TileStyle<'a> {
    pub cod: &'a CodMarker,
    pub kernel: Option<&'a crate::codestream::atk::Kernel>,
    pub reversible: bool,
    pub step: (u8, u8),
    pub roi: u8,
}

// T.800 B.10.6 permits 164 passes per packet contribution. The first
// populated layer needs 3*n-2 passes (55 planes), later layers need
// 3*n (54 planes). From the finest boundary up, the first gap of 55
// or more must therefore contain the first significant plane or be empty.
#[cfg(any(feature = "encode", test))]
pub(crate) fn mq_plane_limit(previews: &[u8]) -> u8 {
    let mut low = 0;
    for &high in previews.iter().rev() {
        if high - low >= 55 {
            break;
        }
        low = high;
    }
    low + 55
}

impl crate::Jpeg2kOptions {
    #[cfg(any(feature = "encode", test))]
    pub(crate) fn mq_limit(&self) -> u8 {
        // Whole blocks must fit all passes in one contribution.
        mq_plane_limit(if self.whole_blocks() {
            &[]
        } else {
            &self.preview_layers
        })
    }
}

impl TileStyle<'_> {
    #[cfg(any(feature = "encode", test))]
    pub(crate) fn plane_limit(&self, options: &crate::Jpeg2kOptions) -> u8 {
        use crate::markers::BlockCoding;
        // HT emits a single cleanup without previews. With 56 significant
        // planes, only a final jump from 55 omitted planes to zero can
        // require 165 HT passes.
        let ht = if !options.whole_blocks() && options.preview_layers.last() == Some(&55) {
            55
        } else {
            56
        };
        match self.cod.block_coding {
            BlockCoding::Ht => ht,
            BlockCoding::Mixed => ht.max(options.mq_limit()),
            BlockCoding::Part1 => options.mq_limit(),
        }
    }
}

#[cfg(test)]
fn full_resolution(cod: &CodMarker) -> TileStyle<'_> {
    TileStyle {
        cod,
        kernel: None,
        reversible: cod.transform == crate::markers::TransformType::Reversible53,
        step: (1, 1),
        roi: 0,
    }
}

/// Visit (resolution, component, precinct, layer) in wire order. Position
/// progressions merge resolution grids without allocating a full packet list.
fn visit_packets(
    tile: Rect,
    geom: &[Vec<crate::geometry::PrecinctGrid>],
    styles: &[TileStyle],
    progression: ProgressionOrder,
    layers: u16,
    changes: &[crate::ProgressionChange],
    mut visit: impl FnMut(
        usize,
        usize,
        u32,
        usize,
        usize,
        (u64, u64),
    ) -> Result<ControlFlow<()>, CodecError>,
) -> Result<(), CodecError> {
    use std::cmp::Reverse;
    use ProgressionOrder::*;
    let default = [crate::ProgressionChange {
        resolutions: 0..33,
        components: 0..geom.len() as u16,
        layer_end: layers,
        order: progression,
    }];
    let changes = if changes.is_empty() {
        &default[..]
    } else {
        changes
    };
    // Each progression starts at layer zero and includes every precinct
    // for its (component,resolution) pairs. One high-water mark per pair
    // therefore suffices to skip all earlier packets, even with overlap.
    let mut covered = vec![[0usize; 33]; geom.len()];
    let mut remaining = geom.iter().flatten().filter(|g| g.count > 0).count();
    for (volume, change) in changes.iter().enumerate() {
        if remaining == 0 {
            break;
        }
        let end = usize::from(change.layer_end.min(layers));
        let mut active = Vec::new();
        for c in
            usize::from(change.components.start)..usize::from(change.components.end).min(geom.len())
        {
            for r in usize::from(change.resolutions.start)
                ..usize::from(change.resolutions.end).min(geom[c].len())
            {
                if geom[c][r].count > 0 && covered[c][r] < end {
                    active.push((c, r, covered[c][r]));
                    covered[c][r] = end;
                    if end == usize::from(layers) {
                        remaining -= 1;
                    }
                }
            }
        }
        match change.order {
            Lrcp | Rlcp => {
                // Merge only active grids, ordered by layer then resolution
                // (or vice versa), then component and precinct.
                let key = |c, r, l| {
                    Reverse(if change.order == Lrcp {
                        (l, r, c)
                    } else {
                        (r, l, c)
                    })
                };
                let mut queue = std::collections::BinaryHeap::new();
                for (c, r, start) in active {
                    queue.push(key(c, r, start));
                }
                while let Some(Reverse((a, b, c))) = queue.pop() {
                    let (l, r) = if change.order == Lrcp { (a, b) } else { (b, a) };
                    for p in 0..geom[c][r].count {
                        if visit(r, c, p, l, volume, (0, u64::from(p)))?.is_break() {
                            return Ok(());
                        }
                    }
                    if l + 1 < end {
                        queue.push(key(c, r, l + 1));
                    }
                }
            }
            Rpcl | Pcrl | Cprl => {
                let key = |c: usize, r: usize, p: u32, start| {
                    let outer = match change.order {
                        Rpcl => r,
                        Cprl => c,
                        _ => 0,
                    };
                    let levels = (geom[c].len() - 1) as u8;
                    Reverse((
                        outer,
                        geom[c][r].position(p, levels, tile, styles[c].step),
                        c,
                        r,
                        p,
                        start,
                    ))
                };
                let mut queue = std::collections::BinaryHeap::new();
                for (c, r, start) in active {
                    queue.push(key(c, r, 0, start));
                }
                while let Some(Reverse((_, position, c, r, p, start))) = queue.pop() {
                    for l in start..end {
                        if visit(r, c, p, l, volume, position)?.is_break() {
                            return Ok(());
                        }
                    }
                    if p + 1 < geom[c][r].count {
                        queue.push(key(c, r, p + 1, start));
                    }
                }
            }
        }
    }
    if remaining != 0 {
        return Err(CodecError::InvalidData(
            "POC does not cover all packet layers".into(),
        ));
    }
    Ok(())
}

/// Convert image-relative rectangles to a tile-component mask. Sampling
/// rounds absolute endpoints only after adding the reference-grid origin.
#[cfg(any(feature = "encode", test))]
fn region_mask(
    options: &crate::Jpeg2kOptions,
    c: usize,
    rect: Rect,
    style: &TileStyle,
) -> Vec<bool> {
    let mut mask = Vec::new();
    if style.roi == 0 || rect.is_empty() {
        return mask;
    }
    let (ox, oy) = options.image_origin;
    let stride = rect.width() as usize;
    for region in &options.regions_of_interest {
        if region
            .component
            .is_some_and(|index| usize::from(index) != c)
        {
            continue;
        }
        let area = Rect {
            x0: ox + region.x.start,
            x1: ox + region.x.end,
            y0: oy + region.y.start,
            y1: oy + region.y.end,
        }
        .sampled(style.step);
        let x0 = area.x0.max(rect.x0);
        let x1 = area.x1.min(rect.x1);
        if x1 <= x0 {
            continue;
        }
        for y in area.y0.max(rect.y0)..area.y1.min(rect.y1) {
            if mask.is_empty() {
                mask.resize(rect.area() as usize, false);
            }
            let row = (y - rect.y0) as usize * stride;
            mask[row + (x0 - rect.x0) as usize..row + (x1 - rect.x0) as usize].fill(true);
        }
    }
    if !mask.is_empty() {
        synthesis_mask(&mut mask, rect, style, style.cod.decomp_levels);
    }
    mask
}

#[cfg(any(feature = "encode", test))]
pub(crate) struct EncodedPart {
    pub end: usize,
    pub plt: Vec<u8>,
    pub ppt: Vec<u8>,
}

#[cfg(any(feature = "encode", test))]
fn finish_part(
    end: usize,
    lengths: crate::plt::Writer,
    packed: Option<&mut crate::packed::Writer>,
) -> Result<EncodedPart, CodecError> {
    Ok(EncodedPart {
        end,
        plt: lengths.finish(),
        ppt: match packed {
            Some(writer) => writer.end_tile_part()?,
            None => Vec::new(),
        },
    })
}

// Keep only coordinates up to and including the requested dimension.
// LRCP and RLCP visit local precinct indices. The other orders merge
// precincts by reference-grid position across components or resolutions.
#[cfg(any(feature = "encode", test))]
fn part_key(
    split: crate::TileParts,
    order: ProgressionOrder,
    layer: usize,
    r: usize,
    c: usize,
    pos: (u64, u64),
) -> (usize, usize, usize, (u64, u64)) {
    use crate::TileParts::*;
    use ProgressionOrder::*;
    let zero = (0, 0);
    match (order, split) {
        (_, Auto | Single) => (0, 0, 0, zero),
        (Lrcp, Layer) => (layer, 0, 0, zero),
        (Lrcp, Resolution) | (Rlcp, Layer) => (layer, r, 0, zero),
        (Lrcp | Rlcp, Component) => (layer, r, c, zero),
        (Lrcp | Rlcp, Position) => (layer, r, c, pos),
        (Rpcl, Position) => (0, r, 0, pos),
        (Pcrl, Position) => (0, 0, 0, pos),
        (Cprl, Position) => (0, 0, c, pos),
        (Rlcp | Rpcl, Resolution) => (0, r, 0, zero),
        (Cprl, Component) => (0, 0, c, zero),
        (Pcrl, Component) => (0, 0, c, pos),
        (Rpcl, Component) | (Pcrl | Cprl, Resolution) => (0, r, c, pos),
        (Rpcl | Pcrl | Cprl, Layer) => (layer, r, c, pos),
    }
}

#[cfg(any(feature = "encode", test))]
pub(crate) enum ShiftMeasure<'a> {
    Selected(&'a mut [u8]),
    Background {
        floors: &'a mut [u8],
        overflow: &'a mut [bool],
    },
}

/// Encode each code-block once and emit its contributions in packet order.
#[allow(clippy::too_many_arguments)]
#[cfg(any(feature = "encode", test))]
pub fn encode_components<T: dwt::Coefficient>(
    mut planes: Vec<Plane<T>>,
    tile: Rect,
    cod: &CodMarker,
    styles: &[TileStyle],
    options: &crate::Jpeg2kOptions,
    changes: &[crate::ProgressionChange],
    mut packed: Option<&mut crate::packed::Writer>,
    measure: Option<ShiftMeasure<'_>>,
    counts: &mut [usize],
    quantization: impl Fn(usize, BandKind, u8) -> (u32, f32),
) -> Result<(Vec<u8>, Vec<EncodedPart>), CodecError> {
    checked_area(tile.width(), tile.height())?;
    let mut geom = Vec::with_capacity(styles.len());
    let mut masks = Vec::with_capacity(styles.len());
    for (c, (buf, style)) in planes.iter().zip(styles).enumerate() {
        let rect = tile.sampled(style.step);
        let n = rect.area() as usize;
        let len = match buf {
            Plane::Integer(v) => v.len(),
            Plane::Float(v) => v.len(),
        };
        if len != n {
            return Err(CodecError::DimensionMismatch {
                expected: n,
                actual: len,
            });
        }
        geom.push(tile_geometry(rect, style.cod));
        masks.push(region_mask(options, c, rect, style));
    }
    if cod.mct == 1 {
        match planes.as_mut_slice() {
            [Plane::Integer(r), Plane::Integer(g), Plane::Integer(b), ..] => {
                crate::rct::forward_rct_in_place(r, g, b)
            }
            [Plane::Float(r), Plane::Float(g), Plane::Float(b), ..] => {
                crate::rct::forward_ict_in_place(r, g, b)
            }
            _ => {
                return Err(CodecError::InvalidData(
                    "MCT requires three matching transforms".into(),
                ))
            }
        }
    }
    for (plane, style) in planes.iter_mut().zip(styles) {
        let rect = tile.sampled(style.step);
        if rect.area() == 0 {
            continue;
        }
        if let Some(kernel) = style.kernel {
            kernel.spatial(plane, rect, style.cod.decomp_levels, false)?;
            continue;
        }
        match plane {
            Plane::Integer(buf) => dwt::transform_53(buf, rect, style.cod.decomp_levels, false),
            Plane::Float(buf) => dwt::forward_97(buf, rect, style.cod.decomp_levels),
        }
    }

    let code_block = |c: usize,
                      cb: &CodeBlockGeom,
                      kind: BandKind,
                      mb: u32,
                      coeffs: &[i128]|
     -> Result<Option<CodedBlock>, CodecError> {
        let bw = cb.rect.width() as usize;
        let bh = cb.rect.height() as usize;
        #[cfg(not(feature = "htj2k"))]
        let _ = mb;
        let mq = || {
            let mut block = encode_code_block(
                coeffs,
                bw,
                bh,
                kind,
                styles[c].cod.cb_style,
                cod.num_layers > 1 && !options.whole_blocks(),
            );
            if options.ht_whole_block_layers && !options.resolution_layers {
                block.whole_layer = Some(
                    options
                        .preview_layers
                        .partition_point(|&skip| u32::from(skip) >= block.num_bitplanes),
                );
            }
            block
        };
        #[cfg(feature = "htj2k")]
        if styles[c].cod.block_coding != crate::markers::BlockCoding::Part1 {
            let ht = crate::ht::encode(
                coeffs,
                bw,
                bh,
                mb + u32::from(styles[c].roi),
                options,
                styles[c].cod.cb_style.vertical_causal,
            );
            if styles[c].cod.block_coding != crate::markers::BlockCoding::Mixed {
                return ht;
            }
            return crate::ht::choose_mixed(ht, mq, options.mq_limit());
        }
        let coded = mq();
        Ok((coded.num_bitplanes != 0).then_some(coded))
    };
    if let Some(measure) = measure {
        let (shifts, mut overflow) = match measure {
            ShiftMeasure::Selected(shifts) => (shifts, None),
            ShiftMeasure::Background { floors, overflow } => (floors, Some(overflow)),
        };
        for (c, style) in styles.iter().enumerate() {
            let limit = style.plane_limit(options);
            // A tile outside the ROI can still set the global background floor.
            if style.roi == 0
                || shifts[c] == 0
                || (overflow.is_none() && (2 * style.roi <= limit || masks[c].is_empty()))
            {
                continue;
            }
            let stride = tile.sampled(style.step).width() as usize;
            for res in &geom[c] {
                let level = decomposition_level(res.r, style.cod.decomp_levels);
                for p in 0..res.count {
                    for band in res.bands(p) {
                        let q = quantization(c, band.kind, level);
                        for cb in &band.cbs {
                            let values =
                                gather(&planes[c], stride, &band, cb, q, &masks[c], style.roi)?;
                            // A capacity error in one component says nothing about the
                            // others. Probe each candidate until its first failure.
                            if let Some(failed) = overflow.as_deref_mut() {
                                if !failed[c] {
                                    match code_block(c, cb, band.kind, q.0, &values) {
                                        Err(CodecError::HtBlockCapacity(_)) => failed[c] = true,
                                        Err(e) => return Err(e),
                                        Ok(_) => {}
                                    }
                                }
                            }
                            // At the original conservative shift, every background
                            // magnitude vanishes when the low bits are discarded.
                            for value in values {
                                let magnitude = value.unsigned_abs();
                                let selected = magnitude >> style.roi;
                                if overflow.is_some() {
                                    if selected == 0 {
                                        shifts[c] =
                                            shifts[c].max(128 - magnitude.leading_zeros() as u8);
                                    }
                                    continue;
                                }
                                let bits = 128 - selected.leading_zeros() as u8;
                                shifts[c] = shifts[c].min(limit - bits);
                            }
                        }
                    }
                }
            }
        }
        return Ok((Vec::new(), Vec::new()));
    }

    let mut out = Vec::new();

    let split = match options.tile_parts {
        crate::TileParts::Auto
            if options.high_throughput
                && cod.progression == ProgressionOrder::Rpcl
                && changes.is_empty()
                && packed.is_none() =>
        {
            crate::TileParts::Resolution
        }
        crate::TileParts::Auto => crate::TileParts::Single,
        other => other,
    };
    let mut parts = Vec::new();
    let mut lengths = crate::plt::Writer::default();
    let auto_plm = options.plm && options.tile_parts == crate::TileParts::Auto;
    let mut header = packed.as_ref().map(|_| Vec::new());
    let eph = cod.scod & CODING_STYLE_EPH != 0;
    let mut previous = None;
    let mut sequence = 0u16;
    let mut pending = std::collections::HashMap::new();
    visit_packets(
        tile,
        &geom,
        styles,
        cod.progression,
        cod.num_layers,
        changes,
        |r, c, p, layer, volume, position| {
            let start = out.len();
            let res = &geom[c][r];
            let buf = &planes[c];
            let stride = tile.sampled(styles[c].step).width() as usize;
            let level = decomposition_level(res.r, styles[c].cod.decomp_levels);
            if cod.scod & CODING_STYLE_SOP != 0 {
                out.extend_from_slice(&[0xff, 0x91, 0, 4]);
                out.extend_from_slice(&sequence.to_be_bytes());
                sequence = sequence.wrapping_add(1);
            }
            let key = (r, c, p);
            let (bands, mut states, mbs, all_blocks) = if let Some(saved) = pending.remove(&key) {
                saved
            } else {
                let bands = res.bands(p);
                let states: Vec<PrecinctState> = bands
                    .iter()
                    .map(|b| PrecinctState::new(b.cb_grid_w, b.cb_grid_h))
                    .collect();
                let mut mbs: Vec<u32> = Vec::with_capacity(bands.len());
                let mut all_blocks: Vec<Vec<Option<CodedBlock>>> = Vec::with_capacity(bands.len());

                for band in &bands {
                    let (mb, step) = quantization(c, band.kind, level);
                    mbs.push(mb + u32::from(styles[c].roi));
                    let mut blocks: Vec<Option<CodedBlock>> = Vec::with_capacity(band.cbs.len());
                    for cb in &band.cbs {
                        let coeffs =
                            gather(buf, stride, band, cb, (mb, step), &masks[c], styles[c].roi)?;
                        blocks.push(code_block(c, cb, band.kind, mb, &coeffs)?);
                    }
                    if options.resolution_layers {
                        // LL is always present, even for components with fewer levels.
                        let first = if res.r == 0 {
                            0
                        } else {
                            options
                                .preview_layers
                                .partition_point(|&skip| skip >= level)
                        };
                        for block in blocks.iter_mut().flatten() {
                            block.whole_layer = Some(first);
                        }
                    }
                    all_blocks.push(blocks);
                }

                (bands, states, mbs, all_blocks)
            };
            let block_refs: Vec<&[Option<CodedBlock>]> =
                all_blocks.iter().map(|v| v.as_slice()).collect();
            write_packet(
                &mut states,
                &bands,
                &block_refs,
                &mbs,
                crate::packet::Layer {
                    index: layer,
                    previews: &options.preview_layers,
                    eph,
                },
                header.as_mut(),
                &mut out,
            )?;
            let length = out.len() - start;
            // PLM counts encoded length bytes. Keep the packed header pending
            // until the body length determines which part owns this packet.
            let boundary = split != crate::TileParts::Single && {
                let order = changes.get(volume).map_or(cod.progression, |v| v.order);
                let key = (volume, part_key(split, order, layer, r, c, position));
                previous.replace(key).is_some_and(|last| last != key)
            };
            if boundary || (auto_plm && lengths.would_exceed_plm(length)) {
                if parts.len() >= 254 {
                    return Err(CodecError::Unsupported("more than 255 tile-parts".into()));
                }
                parts.push(finish_part(
                    start,
                    std::mem::take(&mut lengths),
                    packed.as_deref_mut(),
                )?);
            }
            if let (Some(writer), Some(bytes)) = (packed.as_deref_mut(), header.as_ref()) {
                writer.push(bytes, eph)?;
            }
            if !counts.is_empty() {
                counts[layer] += length;
            }
            if options.plt || options.plm {
                lengths.push(length)?;
            }
            if layer + 1 < usize::from(cod.num_layers) {
                pending.insert(key, (bands, states, mbs, all_blocks));
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    parts.push(finish_part(out.len(), lengths, packed)?);
    Ok((out, parts))
}

/// Decode a tile-component from a concatenation of packets in any progression order.
#[cfg(test)]
pub fn decode_tile(
    bitstream: &[u8],
    w: u32,
    h: u32,
    num_levels: u8,
    xcb: u8,
    ycb: u8,
    mb_for: impl Fn(BandKind, u8) -> u32,
) -> Result<Vec<i32>, CodecError> {
    let cod = crate::markers::build_cod(num_levels, xcb, ycb);
    let mut decoded = decode_subbands(
        TilePackets {
            selected: None,
            jpt_prefix: false,
            reduce: 0,
            read_skip: 0,
            concealed_blocks: None,
            plt: None,
            incomplete_tiles: None,
            max_layers: None,
            bitstream,
            packed: None,
            precincts: None,
            window: None,
            changes: &[],
        },
        Rect::origin(w, h),
        &cod,
        &[full_resolution(&cod)],
        |_, kind, level| mb_for(kind, level),
        |_, _, _| unreachable!(),
        None,
    )?;
    let Plane::Integer(mut buf) = decoded.pop().unwrap() else {
        unreachable!()
    };
    dwt::inverse_multi_level_conformant(&mut buf, w as usize, h as usize, num_levels as usize);
    Ok(buf)
}

pub(crate) enum Plane<T> {
    Integer(Vec<T>),
    Float(Vec<f32>),
}

pub(crate) struct PrecinctBin {
    pub data: Vec<u8>,
    pub complete: bool,
}

fn synthesis_mask(mask: &mut [bool], rect: Rect, style: &TileStyle, levels: u8) {
    if let Some(kernel) = style.kernel {
        kernel.mask(mask, rect, levels);
    } else {
        dwt::forward_mask(
            mask,
            rect,
            levels,
            style.cod.transform == crate::markers::TransformType::Irreversible97,
        );
    }
}

type PacketKey = (usize, usize, u32);

fn window_mask(rect: Rect, area: Rect, style: &TileStyle, levels: u8) -> Vec<bool> {
    let area = area.sampled(style.step);
    let stride = rect.width() as usize;
    let mut mask = vec![false; rect.area() as usize];
    for y in area.y0..area.y1 {
        let start = (y - rect.y0) as usize * stride + (area.x0 - rect.x0) as usize;
        mask[start..start + area.width() as usize].fill(true);
    }
    synthesis_mask(&mut mask, rect, style, levels);
    mask
}

// All progression orders visit a component-resolution's precincts in raster
// order. Its final contributing precinct in the requested layer is a proof
// that the prefix covers that grid, even with interleaved progression changes.
fn last_precincts(
    geom: &[Vec<crate::geometry::PrecinctGrid>],
    styles: &[TileStyle],
    output: Rect,
    window: Option<Rect>,
    reduce: u8,
    read_skip: u8,
) -> Vec<Vec<Option<u32>>> {
    geom.iter()
        .zip(styles)
        .map(|(grids, style)| {
            let rect = output.sampled(style.step);
            let levels = style.cod.decomp_levels - reduce;
            let mask = window.map(|area| window_mask(rect, area, style, levels));
            grids
                .iter()
                .map(|grid| {
                    if grid.r > style.cod.decomp_levels - read_skip {
                        return None;
                    }
                    match &mask {
                        None => grid.count.checked_sub(1),
                        Some(mask) => (0..grid.count)
                            .rev()
                            .find(|&p| grid.contributes(p, mask, rect.width() as usize)),
                    }
                })
                .collect()
        })
        .collect()
}

// Trace the requested samples through the inverse lifting steps. A precinct
// just beyond a window can still supply coefficients needed at its edge.
#[allow(clippy::too_many_arguments)]
fn select_precincts<'a>(
    source: &'a BTreeMap<u64, PrecinctBin>,
    geom: &[Vec<crate::geometry::PrecinctGrid>],
    styles: &[TileStyle],
    output: Rect,
    window: Option<Rect>,
    reduce: u8,
    read_skip: u8,
    require_complete: bool,
    wanted: impl Fn(usize) -> bool,
) -> Result<BTreeMap<PacketKey, &'a [u8]>, CodecError> {
    let mut selected = BTreeMap::new();
    let components = geom.len() as u64;
    let mut totals = Vec::with_capacity(geom.len());
    for (c, (grids, style)) in geom.iter().zip(styles).enumerate() {
        if !wanted(c) {
            // Bin IDs still use the original component count. Validate any
            // supplied IDs even when this plane needs no reconstruction.
            totals.push(grids.iter().map(|grid| u64::from(grid.count)).sum());
            continue;
        }
        let rect = output.sampled(style.step);
        let levels = style.cod.decomp_levels - reduce;
        let stride = rect.width() as usize;
        let mask = window.map(|area| window_mask(rect, area, style, levels));
        let mut prior = 0u64;
        for grid in grids {
            if grid.r <= style.cod.decomp_levels - read_skip {
                for p in 0..grid.count {
                    if mask
                        .as_ref()
                        .is_some_and(|m| !grid.contributes(p, m, stride))
                    {
                        continue;
                    }
                    // T.808 A.3, after removing the tile index.
                    let id = (prior + u64::from(p)) * components + c as u64;
                    let bin = source
                        .get(&id)
                        .ok_or_else(|| CodecError::InvalidData("missing JPP precinct".into()))?;
                    if require_complete && !bin.complete {
                        return Err(CodecError::InvalidData("incomplete JPP precinct".into()));
                    }
                    selected.insert((usize::from(grid.r), c, p), bin.data.as_slice());
                }
            }
            prior += u64::from(grid.count);
        }
        totals.push(prior);
    }
    if source
        .keys()
        .any(|&id| id / components >= totals[(id % components) as usize])
    {
        return Err(CodecError::InvalidData("unknown JPP precinct".into()));
    }
    Ok(selected)
}

pub(crate) struct TilePackets<'a> {
    /// Skip tier-1 decoding for unselected components, retaining wire order.
    pub selected: Option<&'a [bool]>,
    pub jpt_prefix: bool,
    pub window: Option<Rect>,
    pub reduce: u8,
    pub read_skip: u8,
    pub concealed_blocks: Option<&'a std::sync::atomic::AtomicUsize>,
    pub plt: Option<&'a crate::plt::Lengths>,
    pub incomplete_tiles: Option<&'a std::sync::atomic::AtomicUsize>,
    pub max_layers: Option<std::num::NonZeroU16>,
    pub bitstream: &'a [u8],
    pub packed: Option<crate::packed::Cursor<'a>>,
    pub precincts: Option<&'a BTreeMap<u64, PrecinctBin>>,
    pub changes: &'a [crate::ProgressionChange],
}

/// Tier 2 and tier 1 are common to the integer and floating-point transforms.
pub fn decode_subbands<'a, T: dwt::Coefficient>(
    input: TilePackets<'a>,
    tile: Rect,
    cod: &CodMarker,
    styles: &[TileStyle],
    mb_for: impl Fn(usize, BandKind, u8) -> u32,
    step_for: impl Fn(usize, BandKind, u8) -> f32,
    mut packets: Option<&mut Vec<crate::codestream::PacketInfo>>,
) -> Result<Vec<Plane<T>>, CodecError> {
    checked_area(tile.width(), tile.height())?;
    let TilePackets {
        selected,
        jpt_prefix,
        reduce,
        read_skip,
        concealed_blocks,
        plt,
        incomplete_tiles,
        max_layers,
        bitstream,
        mut packed,
        precincts,
        window,
        changes,
    } = input;
    if selected.is_some_and(|mask| mask.len() != styles.len()) {
        return Err(CodecError::InvalidData("invalid component mask".into()));
    }
    let wanted = |c: usize| selected.is_none_or(|mask| mask[c]);
    let geom: Vec<_> = styles
        .iter()
        .map(|s| tile_geometry(tile.sampled(s.step), s.cod))
        .collect();
    let layers = max_layers.map_or(cod.num_layers, |n| n.get().min(cod.num_layers));
    let limit = usize::from(layers);
    // Inline JPP bins are independent. Packed headers share one cursor, so
    // even skipped packets must advance their tag trees in codestream order.
    let inline_jpp = precincts.is_some() && packed.is_none();
    let visit_layers = if inline_jpp { layers } else { cod.num_layers };
    let nl = usize::from(visit_layers);
    // A partial tile may end before the final coded layer. Reconstruct at
    // the quality limit but retain header state for any intervening packets.
    let finish = if jpt_prefix { limit } else { nl };
    let output = tile.reduced(reduce.into());
    let mut bins = precincts
        .map(|source| {
            select_precincts(
                source,
                &geom,
                styles,
                output,
                window,
                reduce,
                read_skip,
                layers == cod.num_layers,
                wanted,
            )
        })
        .transpose()?;
    let inline_keys = bins
        .as_ref()
        .filter(|_| inline_jpp && (selected.is_some() || window.is_some() || read_skip != 0))
        .map(|b| b.keys().copied().collect::<Vec<_>>());
    let count: u64 = if let Some(keys) = &inline_keys {
        keys.len() as u64
    } else {
        geom.iter().flatten().map(|g| u64::from(g.count)).sum()
    };
    let available = if let Some(headers) = &packed {
        headers.len()
    } else if let Some(bins) = &bins {
        bins.values().map(|bytes| bytes.len() as u64).sum()
    } else {
        bitstream.len() as u64
    };
    let recovery =
        incomplete_tiles.filter(|_| !jpt_prefix && precincts.is_none() && packets.is_none());
    if recovery.is_none() && !jpt_prefix && available < count * u64::from(visit_layers) {
        return Err(CodecError::InvalidData("missing packet headers".into()));
    }
    struct Packet<'a> {
        bands: Vec<Band>,
        states: Vec<PrecinctState>,
        mbs: Vec<u32>,
        blocks: Vec<Vec<Option<BlockInput<'a>>>>,
    }
    let mut planes: Vec<_> = styles
        .iter()
        .enumerate()
        .map(|(c, style)| {
            let n = if wanted(c) {
                output.sampled(style.step).area() as usize
            } else {
                0
            };
            if style.reversible {
                Plane::Integer(vec![T::default(); n])
            } else {
                Plane::Float(vec![0.; n])
            }
        })
        .collect();
    // Only retain precincts that have contributed data and need another layer.
    let mut pending = std::collections::HashMap::new();
    let mut stream = bitstream;
    let after_header = |data: &'a [u8]| -> Result<&'a [u8], CodecError> {
        if cod.scod & CODING_STYLE_EPH == 0 {
            return Ok(data);
        }
        data.strip_prefix(&[0xff, 0x92])
            .ok_or_else(|| CodecError::InvalidData("missing EPH marker".into()))
    };
    // Only errors at these packet framing sites may end a tile early.
    // Entropy, geometry and progression errors keep their own policies.
    let mut bounded = None;
    let mut lengths = recovery
        .and(plt)
        .and_then(|table| table.get(count * u64::from(visit_layers)))
        .filter(|lengths| {
            let Some(cursor) = &packed else {
                // Inline packets always have at least one header byte.
                return !lengths.contains(&0);
            };
            if cod.scod & CODING_STYLE_EPH == 0 {
                return false;
            }
            bounded = cursor.bounded_headers(lengths).map(Vec::into_iter);
            bounded.is_some()
        })
        .map(|v| v.iter());
    if bounded.is_some() {
        packed = None;
    }

    let mut visit_one = |r: usize,
                         component: usize,
                         p: u32,
                         layer: usize,
                         stream: &mut &'a [u8],
                         isolated_header: Option<&mut &'a [u8]>,
                         damaged: &mut bool|
     -> Result<(), CodecError> {
        let mut mark_damage =
            |err: &CodecError| *damaged = matches!(err, CodecError::InvalidData(_));
        let grid = &geom[component][r];
        let num_levels = styles[component].cod.decomp_levels;
        let level = decomposition_level(grid.r, num_levels);
        let reconstruct = wanted(component)
            && num_levels
                .checked_sub(read_skip)
                .is_some_and(|max| grid.r <= max);
        let buf = &mut planes[component];
        let shift = u32::from(styles[component].roi);
        let stride = output.sampled(styles[component].step).width() as usize;
        let consumed = bitstream.len() - stream.len();
        let key = (r, component, p);
        let mut absent = &[][..];
        let (rest, skip_body) = match &mut bins {
            None => (stream, false),
            Some(bins) => match bins.get_mut(&key) {
                Some(bytes) if layer < limit => (bytes, false),
                _ => (&mut absent, true),
            },
        };
        if cod.scod & CODING_STYLE_SOP != 0 && rest.starts_with(&[0xff, 0x91]) {
            *rest = rest
                .strip_prefix(&[0xff, 0x91, 0, 4])
                .and_then(|b| b.get(2..))
                .ok_or_else(|| CodecError::InvalidData("invalid SOP marker".into()))
                .inspect_err(&mut mark_damage)?;
        }
        let packed_body =
            (packets.is_some() && packed.is_some()).then(|| bitstream.len() - rest.len());
        let headers = match packed.as_mut() {
            Some(cursor) => cursor.next(consumed)?,
            None => isolated_header.unwrap_or(&mut *rest),
        };
        let packets_enabled = packets.is_some();
        // Packed headers borrow the original marker bytes, while bodies
        // use the concatenated tile buffer. The caller rebases both.
        let header_start = headers.as_ptr() as usize;
        let mut record = |tail: &[u8], end: Option<usize>| -> Result<(), CodecError> {
            if let Some(entries) = &mut packets {
                if entries.len() >= 524_288 {
                    return Err(CodecError::Unsupported(
                        "packet index exceeds 524288 entries".into(),
                    ));
                }
                let header_end = packed_body.unwrap_or_else(|| bitstream.len() - tail.len());
                entries.push(crate::codestream::PacketInfo {
                    tile: 0,
                    component: component as u16,
                    resolution: r as u8,
                    precinct: p,
                    layer: layer as u16,
                    range: consumed..end.unwrap_or(header_end),
                    packed_header: packed_body.map(|_| header_start..tail.as_ptr() as usize),
                    header_end,
                });
            }
            Ok(())
        };
        // Recovery permits fewer header bytes than packets. Detect exhaustion
        // before allocating tag trees and block state for the next precinct.
        if headers.is_empty() {
            *damaged = true;
            return Err(CodecError::InvalidData("packet header truncated".into()));
        }
        let empty = headers[0] == 0;
        if empty {
            *headers = after_header(&headers[1..]).inspect_err(&mut mark_damage)?;
            if packets_enabled {
                record(headers, None)?;
            }
            if (layer + 1 < nl && layer + 1 != finish) || !pending.contains_key(&key) {
                return Ok(());
            }
        }
        let mut packet = pending.remove(&key).unwrap_or_else(|| {
            let bands = grid.bands(p);
            Packet {
                states: bands
                    .iter()
                    .map(|b| {
                        let mut state = PrecinctState::new(b.cb_grid_w, b.cb_grid_h);
                        state.style = styles[component].cod.cb_style;
                        state.coding = styles[component].cod.block_coding;
                        state
                    })
                    .collect(),
                mbs: bands
                    .iter()
                    .map(|b| mb_for(component, b.kind, level) + shift)
                    .collect(),
                blocks: if reconstruct {
                    bands
                        .iter()
                        .map(|b| (0..b.cbs.len()).map(|_| None).collect())
                        .collect()
                } else {
                    Vec::new()
                },
                bands,
            }
        });
        if !empty {
            let (contribs, header) = read_packet(
                layer as u32,
                &mut packet.states,
                &packet.bands,
                &packet.mbs,
                headers,
            )
            .inspect_err(&mut mark_damage)?;
            *headers = after_header(&headers[header..]).inspect_err(&mut mark_damage)?;
            let header_tail = *headers;
            for (bi, band) in contribs.into_iter().enumerate() {
                if skip_body {
                    break;
                }
                for (block_index, c) in band.into_iter().enumerate() {
                    let Some(c) = c else { continue };
                    let data = rest
                        .get(..c.len)
                        .ok_or_else(|| CodecError::InvalidData("code-block body truncated".into()))
                        .inspect_err(&mut mark_damage)?;
                    *rest = &rest[c.len..];
                    // Keep parsing packet headers and checking body lengths.
                    // Later layers can precede other precincts in wire order.
                    if layer >= limit || !reconstruct {
                        continue;
                    }
                    let block = packet.blocks[bi][block_index].get_or_insert_with(|| BlockInput {
                        concealed_blocks,
                        #[cfg(feature = "htj2k")]
                        ht_mb: c.ht.then_some(packet.mbs[bi]),
                        style: styles[component].cod.cb_style,
                        roi: styles[component].roi,
                        segments: Vec::new(),
                        planes: packet.mbs[bi].saturating_sub(c.zero_bitplanes),
                        passes: 0,
                        bytes: std::borrow::Cow::Borrowed(data),
                    });
                    if block.passes != 0 {
                        block.bytes.to_mut().extend_from_slice(data);
                    }
                    #[cfg(feature = "htj2k")]
                    if !c.ht && block.ht_mb.take().is_some() {
                        // The first nonempty contribution resolved an
                        // ambiguous zero-byte prefix to MQ.
                        block.segments = vec![(block.passes, 0)];
                    }
                    if !c.ht && !block.style.starts_segment(block.passes) {
                        // The first contribution continues the previous layer's last segment.
                        let (count, len) = block.segments.last_mut().unwrap();
                        *count += c.segments[0].0;
                        *len += c.segments[0].1;
                        block.segments.extend_from_slice(&c.segments[1..]);
                    } else if block.passes == 0 {
                        block.segments = c.segments;
                    } else {
                        block.segments.extend(c.segments);
                    }
                    block.passes += c.num_passes;
                    if block.planes == 0 || block.passes > 3 * block.planes - 2 {
                        return Err(CodecError::InvalidData(
                            "invalid code-block bit-plane or pass count".into(),
                        ));
                    }
                }
            }
            if packets_enabled {
                record(header_tail, Some(bitstream.len() - rest.len()))?;
            }
        }
        if layer + 1 == finish {
            for (band, blocks) in packet.bands.iter().zip(&mut packet.blocks) {
                for (cb, slot) in band.cbs.iter().zip(blocks) {
                    let Some(block) = slot.take() else { continue };
                    let w = cb.rect.width() as usize;
                    let h = cb.rect.height() as usize;
                    match buf {
                        Plane::Integer(dst) => {
                            let coeffs = decode_code_block_with(
                                &block,
                                w,
                                h,
                                band.kind,
                                T::MAGNITUDE_BITS,
                                |v, _| T::from_i64(v),
                            )?;
                            scatter(dst, stride, band, cb, &coeffs);
                        }
                        Plane::Float(dst) => {
                            let step = step_for(component, band.kind, level);
                            let coeffs = decode_code_block_with(
                                &block,
                                w,
                                h,
                                band.kind,
                                <i64 as dwt::Coefficient>::MAGNITUDE_BITS,
                                |v, half| {
                                    let doubled = v * 2 + if half { v.signum() } else { 0 };
                                    doubled as f32 * 0.5 * step
                                },
                            )?;
                            scatter(dst, stride, band, cb, &coeffs);
                        }
                    }
                }
            }
        }
        if layer + 1 < nl {
            pending.insert(key, packet);
        }
        Ok(())
    };
    let mut damaged = false;
    let mut isolated = false;
    let mut lost = std::collections::HashSet::new();
    let mut visit = |r, c, p, layer| {
        let Some(lengths) = &mut lengths else {
            return visit_one(r, c, p, layer, &mut stream, None, &mut damaged);
        };
        let size = lengths
            .next()
            .ok_or_else(|| CodecError::InvalidData("missing PLT entry".into()))?;
        let (mut packet, tail) = stream
            .split_at_checked(*size as usize)
            .ok_or_else(|| CodecError::InvalidData("PLT exceeds tile".into()))?;
        stream = tail;
        // Consume the header even for skipped layers and corrupt SOP markers.
        let mut header = bounded.as_mut().and_then(Iterator::next);
        // Later layers reuse tag trees and code-block state from this precinct.
        let key = (r, c, p);
        if lost.contains(&key) {
            return Ok(());
        }
        let mut framing = false;
        let result = visit_one(r, c, p, layer, &mut packet, header.as_mut(), &mut framing);
        if framing {
            isolated = true;
            if layer + 1 < nl {
                lost.insert(key);
            }
            return Ok(());
        }
        result?;
        if !packet.is_empty() || header.is_some_and(|h| !h.is_empty()) {
            return Err(CodecError::InvalidData("PLT packet length mismatch".into()));
        }
        Ok(())
    };
    if let Some(keys) = inline_keys {
        // Independent bins need no global progression walk. Visit only
        // supplied dependencies, completing one precinct before the next.
        for (r, c, p) in keys {
            for layer in 0..nl {
                visit(r, c, p, layer)?;
            }
        }
    } else {
        let last = jpt_prefix.then(|| {
            let mut last = last_precincts(&geom, styles, output, window, reduce, read_skip);
            for (c, resolutions) in last.iter_mut().enumerate() {
                if !wanted(c) {
                    resolutions.fill(None);
                }
            }
            last
        });
        let mut remaining = last
            .iter()
            .flatten()
            .flatten()
            .filter(|p| p.is_some())
            .count();
        let result = visit_packets(
            tile,
            &geom,
            styles,
            cod.progression,
            visit_layers,
            changes,
            |r, c, p, layer, _, _| {
                if let Some(last) = &last {
                    if remaining == 0 {
                        return Ok(ControlFlow::Break(()));
                    }
                    if layer + 1 == limit && last[c][r] == Some(p) {
                        remaining -= 1;
                    }
                }
                visit(r, c, p, layer)?;
                Ok(if jpt_prefix && remaining == 0 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                })
            },
        );
        if let Some(counter) = recovery.filter(|_| damaged) {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Ok(planes);
        }
        result?;
        if let Some(counter) = recovery.filter(|_| isolated) {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if jpt_prefix {
            if remaining != 0 {
                return Err(CodecError::InvalidData("incomplete JPT packets".into()));
            }
            return Ok(planes);
        }
    }
    if let Some(mut cursor) = packed {
        if !cursor.next(bitstream.len() - stream.len())?.is_empty() {
            return Err(CodecError::InvalidData(
                "extra packed packet headers".into(),
            ));
        }
    }
    if !stream.is_empty()
        || (layers == cod.num_layers
            && bins.is_some_and(|b| b.values().any(|data| !data.is_empty())))
    {
        return Err(CodecError::InvalidData(
            "unexpected bytes after tile packets".into(),
        ));
    }
    Ok(planes)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// A comfortable constant Mb: 16-bit-ish input through a few DWT levels
    /// never needs this many magnitude bit-planes, so encode never overflows.
    /// Step 9 will supply real per-band values from the QCD marker.
    fn mb40(_: BandKind, _: u8) -> u32 {
        40
    }

    fn roundtrip(component: &[i32], w: u32, h: u32, nl: u8, xcb: u8, ycb: u8) {
        let enc = encode_tile(component, w, h, nl, xcb, ycb, mb40)
            .unwrap_or_else(|e| panic!("encode {w}x{h} nl={nl} cb=({xcb},{ycb}): {e}"));
        let dec = decode_tile(&enc, w, h, nl, xcb, ycb, mb40)
            .unwrap_or_else(|e| panic!("decode {w}x{h} nl={nl} cb=({xcb},{ycb}): {e}"));
        assert_eq!(
            dec, component,
            "round-trip mismatch {w}x{h} nl={nl} cb=({xcb},{ycb})"
        );
    }

    /// Deterministic pixel patterns, values kept < 4096 (12-bit) so the DWT
    /// output stays well within Mb=40.
    fn pattern(kind: usize, w: u32, h: u32) -> Vec<i32> {
        let n = (w * h) as usize;
        match kind {
            0 => vec![1234i32; n], // constant
            1 => (0..n as u32) // gradient
                .map(|i| ((i % w) as i32 * 3 + (i / w) as i32 * 5) % 4096)
                .collect(),
            2 => {
                // seeded pseudo-random
                let mut s = 0x9E37_79B9_7F4A_7C15u64 ^ ((w as u64) << 20) ^ (h as u64);
                (0..n)
                    .map(|_| {
                        s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                        ((s >> 40) as i32) & 0xFFF
                    })
                    .collect()
            }
            _ => {
                // sparse
                let mut v = vec![0i32; n];
                if n > 0 {
                    v[0] = 2000;
                    v[n / 2] = -1500;
                    v[n - 1] = 999;
                }
                v
            }
        }
    }

    #[test]
    fn unselected_packets_consume_bytes_without_allocating_planes() {
        let cod = crate::markers::build_cod(0, 4, 4);
        let first = encode_tile(&pattern(2, 8, 8), 8, 8, 0, 4, 4, mb40).unwrap();
        let second = pattern(1, 8, 8);
        let last = encode_tile(&second, 8, 8, 0, 4, 4, mb40).unwrap();
        let decode = |bitstream: &[u8], precincts: Option<&BTreeMap<u64, PrecinctBin>>| {
            decode_subbands::<i32>(
                TilePackets {
                    selected: Some(&[false, true]),
                    jpt_prefix: false,
                    reduce: 0,
                    read_skip: 0,
                    concealed_blocks: None,
                    plt: None,
                    incomplete_tiles: None,
                    max_layers: None,
                    bitstream,
                    packed: None,
                    precincts,
                    window: None,
                    changes: &[],
                },
                Rect::origin(8, 8),
                &cod,
                &[full_resolution(&cod), full_resolution(&cod)],
                |_, kind, level| mb40(kind, level),
                |_, _, _| unreachable!(),
                None,
            )
        };
        assert!(decode(&first[..first.len() - 1], None).is_err());
        let planes = decode(&[first, last.clone()].concat(), None).unwrap();
        let [Plane::Integer(a), Plane::Integer(b)] = planes.as_slice() else {
            panic!("expected two reversible planes")
        };
        assert_eq!(a.capacity(), 0);
        assert_eq!(b, &second);

        let mut bins = BTreeMap::new();
        assert!(decode(&[], Some(&bins)).is_err());
        bins.insert(
            1,
            PrecinctBin {
                data: last,
                complete: true,
            },
        );
        let sparse = decode(&[], Some(&bins)).unwrap();
        let Plane::Integer(plane) = &sparse[1] else {
            panic!("expected reversible plane")
        };
        assert_eq!(plane, &second);
        // Nonexistent second precinct on unselected component zero.
        bins.insert(
            2,
            PrecinctBin {
                data: vec![],
                complete: true,
            },
        );
        assert!(decode(&[], Some(&bins)).is_err());
    }

    #[test]
    fn roundtrip_matrix() {
        let dims = [1u32, 2, 3, 5, 8, 13, 16, 31, 64, 65, 130];
        let levels = [0u8, 1, 2, 5];
        let cbs = [(2u8, 2u8), (6, 6), (10, 2)];
        for &w in &dims {
            for &h in &dims {
                for &nl in &levels {
                    for &(xcb, ycb) in &cbs {
                        for kind in 0..4 {
                            let comp = pattern(kind, w, h);
                            roundtrip(&comp, w, h, nl, xcb, ycb);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn all_zero_image_empty_packets_to_zeros() {
        let w = 64;
        let h = 48;
        let comp = vec![0i32; (w * h) as usize];
        let enc = encode_tile(&comp, w, h, 5, 6, 6, mb40).unwrap();
        // Every resolution's packet is empty (a single 0x00 byte). With NL=5
        // there are 6 resolutions.
        assert_eq!(enc, vec![0x00; 6]);
        let dec = decode_tile(&enc, w, h, 5, 6, 6, mb40).unwrap();
        assert_eq!(dec, comp);
    }

    #[test]
    fn tight_mb_equal_to_actual_bitplanes() {
        // Discover the minimal Mb for which encode succeeds (== global max
        // num_bitplanes), then round-trip at exactly that Mb.
        let w = 31;
        let h = 17;
        let comp = pattern(2, w, h);
        let nl = 3u8;
        let (xcb, ycb) = (4u8, 4u8);

        let tight = (0..=48u32)
            .find(|&mb| encode_tile(&comp, w, h, nl, xcb, ycb, |_, _| mb).is_ok())
            .expect("some Mb must work");
        assert!(tight > 0, "non-zero image needs at least one bit-plane");

        let enc = encode_tile(&comp, w, h, nl, xcb, ycb, |_, _| tight).unwrap();
        let dec = decode_tile(&enc, w, h, nl, xcb, ycb, |_, _| tight).unwrap();
        assert_eq!(dec, comp, "tight-Mb round-trip");

        // One below the tight value must fail cleanly at encode time.
        let err = encode_tile(&comp, w, h, nl, xcb, ycb, |_, _| tight - 1);
        assert!(matches!(err, Err(CodecError::InvalidData(_))));
    }

    #[test]
    fn mismatched_mb_decode_errors_cleanly() {
        let w = 32;
        let h = 32;
        let comp = pattern(1, w, h);
        let nl = 2u8;
        let enc = encode_tile(&comp, w, h, nl, 6, 6, mb40).unwrap();
        // Decoding with an Mb far smaller than the encoded bit-planes must
        // error, not panic and not silently corrupt.
        let dec = decode_tile(&enc, w, h, nl, 6, 6, |_, _| 5);
        assert!(matches!(dec, Err(CodecError::InvalidData(_))));
    }

    #[test]
    fn truncated_bitstream_never_panics() {
        let w = 16;
        let h = 13;
        let comp = pattern(2, w, h);
        let nl = 2u8;
        let enc = encode_tile(&comp, w, h, nl, 4, 4, mb40).unwrap();
        for cut in 0..enc.len() {
            // Must return Ok or Err but never panic.
            let _ = decode_tile(&enc[..cut], w, h, nl, 4, 4, mb40);
        }
        // The full stream decodes.
        assert_eq!(decode_tile(&enc, w, h, nl, 4, 4, mb40).unwrap(), comp);
    }

    #[test]
    fn zero_dimension_rejected() {
        assert!(matches!(
            encode_tile(&[], 0, 4, 0, 6, 6, mb40),
            Err(CodecError::InvalidData(_))
        ));
        assert!(matches!(
            decode_tile(&[0], 4, 0, 0, 6, 6, mb40),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn dimension_mismatch_rejected() {
        let comp = vec![0i32; 10];
        assert!(matches!(
            encode_tile(&comp, 4, 4, 0, 6, 6, mb40),
            Err(CodecError::DimensionMismatch { .. })
        ));
    }

    #[test]
    fn single_pixel() {
        for v in [0i32, 1, 2047, -2047] {
            roundtrip(&[v], 1, 1, 0, 2, 2);
            roundtrip(&[v], 1, 1, 3, 6, 6);
        }
    }
}

#[cfg(test)]
#[test]
fn mq_plane_limit_matches_packet_prefixes() {
    for high in 1..=73 {
        for low in 0..high {
            let schedule = [high, low];
            let previews = if low == 0 {
                &schedule[..1]
            } else {
                &schedule[..]
            };
            let limit = mq_plane_limit(previews);
            for planes in 1u8..=74 {
                let mut prior = 0;
                let fits = previews.iter().copied().chain([0]).all(|skip| {
                    let total = (3 * u32::from(planes.saturating_sub(skip))).saturating_sub(2);
                    let fits = total - prior <= 164;
                    prior = total;
                    fits
                });
                assert_eq!(planes <= limit, fits, "{previews:?} {planes}");
            }
        }
    }
}
