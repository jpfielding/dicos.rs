//! JPEG 2000 codestream reader / writer and public encode / decode functions.
//!
//! Generates and parses the conformant (ITU-T T.800) codestream structure:
//! `SOC → SIZ → COD → QCD → (SOT → SOD → packets)+ → EOC`.
//!
//! Supported profile (everything else is rejected loudly by the decode support
//! matrix): one or more tiles, 1 to 16,384 components (1–38 bits), 5/3, 9/7 or Part 2 custom DWT, all five
//! progression orders, all six Part 1 code-block styles, arbitrary valid grid origins.
//!
//! The public [`encode`] emits this conformant stream. [`decode`] parses it and,
//! by default ([`LegacyPolicy::Auto`]), also transparently decodes the
//! non-conformant v1.0.0 / Go "legacy" raw-DWT format (gated behind the
//! `legacy-decode` feature).

#[cfg(any(feature = "encode", test))]
use crate::{packed::Writer as PackedWriter, tile::encode_components, HtBlockCoding, Quantization};
#[cfg(any(feature = "encode", test))]
use std::io::Write;
use std::sync::Arc;

use crate::bitstream::{ByteReader, ByteWriter};
use crate::dwt::Coefficient;
use crate::error::CodecError;
use crate::geometry::{BandKind, Rect};
use crate::markers::*;
use crate::packed::{Headers, MainHeaders, Segments};
use crate::tile::{decode_subbands, Plane, TileStyle};
#[cfg(any(feature = "encode", test))]
use crate::Jpeg2kOptions;
use crate::ProgressionChange;
use std::borrow::Cow;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Profile constants and the single-source-of-truth quantization helpers
// ---------------------------------------------------------------------------

/// Guard bits `G` (T.800 E.1) for our profile.
const GUARD_BITS: u8 = 2;
/// Allocation cap on `Xsiz · Ysiz` (samples), guarding hostile SIZ dimensions.
const MAX_IMAGE_AREA: u64 = 1 << 28;

/// `log2` of the nominal sub-band gain (T.800 E.1 / Table E.1): 0/1/1/2.
fn gain_log2(kind: BandKind) -> u8 {
    match kind {
        BandKind::LL => 0,
        BandKind::HL | BandKind::LH => 1,
        BandKind::HH => 2,
    }
}

/// QCD exponent `εb` for the reversible, no-quantization case (T.800 E-10):
/// `εb = RI + log2(gain_b)`. Level-independent for the reversible transform.
///
/// This is the single source of truth shared by the QCD marker builder and the
/// `mb_for` closure handed to the tile pipeline.
fn qcd_epsilon(precision: u8, kind: BandKind) -> u8 {
    precision + gain_log2(kind)
}

/// `Mb = εb + G − 1`, the maximum magnitude bit-plane count for a band.
fn mb_from_epsilon(epsilon: u8, guard_bits: u8) -> u32 {
    (epsilon as u32 + guard_bits as u32).saturating_sub(1)
}

/// QCD `SPqcd` exponents in T.800 spec order for `num_levels` decompositions:
/// `LL_NL` first, then for `n = NL … 1` the triple `HL_n, LH_n, HH_n`
/// (just `[LL]` when `NL = 0`). Length `3·NL + 1`.
fn qcd_epsilons(precision: u8, num_levels: u8) -> Vec<i16> {
    let mut v = Vec::with_capacity(3 * num_levels as usize + 1);
    v.push(qcd_epsilon(precision, BandKind::LL) as i16);
    for _ in 0..num_levels {
        v.push(qcd_epsilon(precision, BandKind::HL) as i16);
        v.push(qcd_epsilon(precision, BandKind::LH) as i16);
        v.push(qcd_epsilon(precision, BandKind::HH) as i16);
    }
    v
}

/// Index into the spec-order QCD exponent list for band `kind` at decomposition
/// `level` (`1..=NL` for detail bands, `NL` for LL).
fn qcd_band_index(kind: BandKind, level: u8, num_levels: u8) -> usize {
    match kind {
        BandKind::LL => 0,
        BandKind::HL => 1 + 3 * (num_levels - level) as usize,
        BandKind::LH => 2 + 3 * (num_levels - level) as usize,
        BandKind::HH => 3 + 3 * (num_levels - level) as usize,
    }
}

// ---------------------------------------------------------------------------
// Codestream writer (encoder side)
// ---------------------------------------------------------------------------

#[cfg(any(feature = "encode", test))]
struct CodestreamWriter {
    wide: bool,
    bw: ByteWriter,
}

#[cfg(any(feature = "encode", test))]
impl CodestreamWriter {
    fn new() -> Self {
        Self {
            bw: ByteWriter::new(),
            wide: false,
        }
    }

    fn write_soc(&mut self) {
        self.bw.write_u16(MARKER_SOC);
    }

    fn write_siz(&mut self, siz: &SizMarker) {
        self.wide = siz.components.len() > 256;
        self.bw.write_u16(MARKER_SIZ);
        // Lsiz = 38 + 3 · Csiz.
        let length = 38 + 3 * siz.components.len() as u16;
        self.bw.write_u16(length);
        self.bw.write_u16(siz.rsiz);
        self.bw.write_u32(siz.x_siz);
        self.bw.write_u32(siz.y_siz);
        self.bw.write_u32(siz.x_osiz);
        self.bw.write_u32(siz.y_osiz);
        self.bw.write_u32(siz.x_tsiz);
        self.bw.write_u32(siz.y_tsiz);
        self.bw.write_u32(siz.x_tosiz);
        self.bw.write_u32(siz.y_tosiz);
        self.bw.write_u16(siz.components.len() as u16);
        for comp in &siz.components {
            let mut ssiz = comp.precision - 1;
            if comp.signed {
                ssiz |= 0x80;
            }
            self.bw.write_u8(ssiz);
            self.bw.write_u8(comp.x_rsiz);
            self.bw.write_u8(comp.y_rsiz);
        }
    }

    // T.814 CAP, Part 15 only. MAGB bounds the magnitude across all
    // components, including component-specific quantization tables.
    fn write_cap(
        &mut self,
        bands: &[Cow<'_, QcdMarker>],
        styles: &[TileStyle],
        options: &Jpeg2kOptions,
        tile_offsets: bool,
    ) {
        // T.814 8.5: tile-local transforms and packed tile headers both
        // require the HETEROGENEOUS capability.
        let heterogeneous = options.packet_headers == crate::PacketHeaders::TilePart
            || !options.tile_point_transforms.is_empty()
            || !options.part2_tile_transforms.is_empty()
            || tile_offsets;
        let mut magnitude = 0;
        for (q, style) in bands.iter().zip(styles) {
            let levels = (q.step_sizes.len() - 1) / 3;
            for (i, &e) in q.step_sizes.iter().enumerate() {
                let mb = mb_from_epsilon(e as u8, q.guard_bits) + u32::from(style.roi);
                let scale = levels - i.saturating_sub(1) / 3;
                magnitude = magnitude.max(if q.sqcd == 0 || mb > 31 {
                    mb
                } else {
                    (mb + 1).saturating_sub(scale as u32)
                });
            }
        }
        let bp = if magnitude < 28 {
            magnitude.saturating_sub(8)
        } else {
            13 + (magnitude >> 2)
        };
        self.bw.write_u16(MARKER_CAP);
        self.bw.write_u16(8);
        self.bw.write_u32(0x0002_0000);
        self.bw.write_u16(
            bp as u16
                | match options.ht_block_coding {
                    HtBlockCoding::HtOnly => 0,
                    HtBlockCoding::Part1Components(_) => 0x8000,
                    HtBlockCoding::Mixed => 0xc000,
                }
                | (u16::from(!options.whole_blocks() && !options.preview_layers.is_empty()) << 13)
                | (u16::from(styles.iter().any(|s| s.roi != 0)) << 12)
                | (u16::from(heterogeneous) << 11)
                | (u16::from(bands[0].sqcd != 0) << 5),
        );
    }

    fn write_cod(&mut self, cod: &CodMarker) {
        self.bw.write_u16(MARKER_COD);
        let mut length = 12u16;
        if cod.scod & CODING_STYLE_PRECINCTS_USER != 0 {
            length += cod.precinct_sizes.len() as u16;
        }
        self.bw.write_u16(length);
        self.bw.write_u8(cod.scod);
        self.bw.write_u8(cod.progression as u8);
        self.bw.write_u16(cod.num_layers);
        self.bw.write_u8(cod.mct);
        self.write_coding_fields(cod);
    }

    fn write_index(&mut self, c: u16) {
        if self.wide {
            self.bw.write_u16(c);
        } else {
            self.bw.write_u8(c as u8);
        }
    }

    fn write_rgn(&mut self, c: u16, shift: u8) {
        self.bw.write_u16(MARKER_RGN);
        self.bw.write_u16(5 + u16::from(self.wide));
        self.write_index(c);
        self.bw.write_u8(0); // Part 1 implicit ROI (Maxshift)
        self.bw.write_u8(shift);
    }

    fn write_coc(&mut self, c: u16, cod: &CodMarker) {
        self.bw.write_u16(MARKER_COC);
        self.bw
            .write_u16(9 + u16::from(self.wide) + cod.precinct_sizes.len() as u16);
        self.write_index(c);
        self.bw.write_u8(cod.scod & CODING_STYLE_PRECINCTS_USER);
        self.write_coding_fields(cod);
    }

    fn write_coding_fields(&mut self, cod: &CodMarker) {
        self.bw.write_u8(cod.decomp_levels);
        self.bw.write_u8(cod.cb_width_exp);
        self.bw.write_u8(cod.cb_height_exp);
        self.bw
            .write_u8(cod.cb_style.bits() | cod.block_coding as u8);
        self.bw.write_u8(cod.transform.byte());
        if cod.scod & CODING_STYLE_PRECINCTS_USER != 0 {
            self.bw.write_bytes(&cod.precinct_sizes);
        }
    }

    fn write_quantization(&mut self, component: Option<u16>, qcd: &QcdMarker) {
        self.bw.write_u16(if component.is_some() {
            MARKER_QCC
        } else {
            MARKER_QCD
        });
        let length = 3
            + qcd.step_sizes.len() as u16
            + qcd.mantissas.len() as u16
            + u16::from(component.is_some()) * (1 + u16::from(self.wide));
        self.bw.write_u16(length);
        if let Some(c) = component {
            self.write_index(c);
        }
        let sqcd = (qcd.guard_bits << 5) | (qcd.sqcd & 0x1F);
        self.bw.write_u8(sqcd);
        for (i, &eps) in qcd.step_sizes.iter().enumerate() {
            if qcd.sqcd == 0 {
                self.bw.write_u8((eps << 3) as u8);
            } else {
                self.bw.write_u16(((eps as u16) << 11) | qcd.mantissas[i]);
            }
        }
    }

    fn write_poc(&mut self, changes: &[ProgressionChange]) {
        if changes.is_empty() {
            return;
        }
        self.bw.write_u16(MARKER_POC);
        self.bw
            .write_u16(2 + (if self.wide { 9 } else { 7 }) * changes.len() as u16);
        for change in changes {
            self.bw.write_u8(change.resolutions.start);
            self.write_index(change.components.start);
            self.bw.write_u16(change.layer_end);
            self.bw.write_u8(change.resolutions.end);
            // CEpoc encodes 256 as zero for an eight-bit component field.
            self.write_index(change.components.end);
            self.bw.write_u8(change.order as u8);
        }
    }

    fn write_comment(&mut self, comment: &crate::Comment) -> Result<(), CodecError> {
        let (registration, len) = match comment {
            crate::Comment::Binary(bytes) => (0, bytes.len()),
            crate::Comment::Text(text) => (1, text.chars().count()),
        };
        if len > usize::from(u16::MAX) - 4 {
            return Err(CodecError::InvalidData(
                "JPEG 2000 comment exceeds 65531 bytes".into(),
            ));
        }
        self.bw.write_u16(MARKER_COM);
        self.bw.write_u16(4 + len as u16);
        self.bw.write_u16(registration);
        match comment {
            crate::Comment::Binary(bytes) => self.bw.write_bytes(bytes),
            crate::Comment::Text(text) => {
                for ch in text.chars() {
                    self.bw.write_u8(u8::try_from(ch).map_err(|_| {
                        CodecError::InvalidData("JPEG 2000 comment requires Latin-1 text".into())
                    })?);
                }
            }
        }
        Ok(())
    }

    fn write_sot(&mut self, sot: &SotMarker) {
        self.bw.write_u16(MARKER_SOT);
        self.bw.write_u16(10); // Lsot (fixed for one tile-part)
        self.bw.write_u16(sot.tile_index);
        self.bw.write_u32(sot.tile_part_len);
        self.bw.write_u8(sot.tile_part_idx);
        self.bw.write_u8(sot.num_tile_parts);
    }

    // T.800 A.7.1. Explicit tile indices also cover multiple parts per tile.
    fn write_tlm(&mut self, parts: &[(u16, u32)]) -> Result<(), CodecError> {
        let wide = parts.iter().any(|&(tile, _)| tile > 255);
        let stride = if wide { 6 } else { 5 };
        for (index, entries) in parts
            .chunks((usize::from(u16::MAX) - 4) / stride)
            .enumerate()
        {
            let index = u8::try_from(index)
                .map_err(|_| CodecError::Unsupported("too many TLM segments".into()))?;
            self.bw.write_u16(MARKER_TLM);
            self.bw.write_u16((4 + stride * entries.len()) as u16);
            self.bw.write_u8(index);
            self.bw.write_u8(if wide { 0x60 } else { 0x50 });
            for &(tile, length) in entries {
                if wide {
                    self.bw.write_u16(tile);
                } else {
                    self.bw.write_u8(tile as u8);
                }
                self.bw.write_u32(length);
            }
        }
        Ok(())
    }

    fn write_sod(&mut self) {
        self.bw.write_u16(MARKER_SOD);
    }

    fn write_eoc(&mut self) {
        self.bw.write_u16(MARKER_EOC);
    }

    fn write_bytes(&mut self, data: &[u8]) {
        self.bw.write_bytes(data);
    }

    fn into_bytes(self) -> Vec<u8> {
        self.bw.into_bytes()
    }
}

fn io_err(e: std::io::Error) -> CodecError {
    CodecError::Io(e)
}

// ---------------------------------------------------------------------------
// Public API: encode
// ---------------------------------------------------------------------------

/// Encode a 1–16 bit grayscale image into a conformant JPEG 2000 (T.800)
/// codestream.
///
/// `pixels` is a row-major buffer of length `img_width · img_height`. The
/// resulting codestream is single-component with optional preview layers. Defaults to reversible 5/3 and LRCP. Set [`Jpeg2kOptions::signed`] for signed samples,
/// passing each `i16` as `u16` to preserve its bits.
#[cfg(any(feature = "encode", test))]
pub fn encode(
    pixels: &[u16],
    img_width: u32,
    img_height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<1, _>(
        pixels.iter().map(|&v| [v]),
        img_width,
        img_height,
        options,
        w,
    )
}

/// Encode unsigned RGB triplets, optionally applying RCT or ICT.
#[cfg(any(feature = "encode", test))]
pub fn encode_rgb(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<3, _>(pixels.iter().copied(), width, height, options, w)
}

/// Encode wide grayscale words. Signed values are sign-extended i32 cast to u32.
#[cfg(any(feature = "encode", test))]
pub fn encode_gray32(
    pixels: &[u32],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<1, _>(pixels.iter().map(|&v| [v]), width, height, options, w)
}

/// Encode wide unsigned RGB triplets.
#[cfg(any(feature = "encode", test))]
pub fn encode_rgb32(
    pixels: &[[u32; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<3, _>(pixels.iter().copied(), width, height, options, w)
}

/// Encode up to 38 significant bits. Signed samples are sign-extended i64 cast to u64.
/// Reversible coding fails if a transformed magnitude exceeds the QCD bit budget.
#[cfg(any(feature = "encode", test))]
pub fn encode_gray64(
    pixels: &[u64],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<1, _>(pixels.iter().map(|&v| [v]), width, height, options, w)
}

/// Encode RGB triplets with up to 38 significant bits per channel.
#[cfg(any(feature = "encode", test))]
pub fn encode_rgb64(
    pixels: &[[u64; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples::<3, _>(pixels.iter().copied(), width, height, options, w)
}

#[cfg(any(feature = "encode", test))]
fn encode_samples<const N: usize, S: Sample>(
    pixels: impl ExactSizeIterator<Item = [S; N]>,
    img_width: u32,
    img_height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_samples_inner(pixels, img_width, img_height, options, w, &mut [])
}

/// Cumulative packet bytes with all framing and packed headers charged
/// to layer one. Each entry includes the complete previous layers.
#[cfg(any(feature = "encode", test))]
pub(crate) fn encode_counted<const N: usize>(
    pixels: impl ExactSizeIterator<Item = [u16; N]>,
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    out: &mut Vec<u8>,
) -> Result<Vec<usize>, CodecError> {
    options.validate()?;
    let mut counts = vec![0; options.preview_layers.len() + 1];
    encode_samples_inner(pixels, width, height, options, out, &mut counts)?;
    Ok(cumulative_counts(counts, out.len()))
}

#[cfg(any(feature = "encode", test))]
pub(crate) fn encode_planar_counted(
    image: &PlanarImage<u64>,
    options: &Jpeg2kOptions,
    threads: usize,
    out: &mut Vec<u8>,
) -> Result<Vec<usize>, CodecError> {
    let mut counts = vec![0; options.preview_layers.len() + 1];
    encode_native_inner(image, options, threads, out, &mut counts)?;
    Ok(cumulative_counts(counts, out.len()))
}

#[cfg(any(feature = "encode", test))]
fn cumulative_counts(mut counts: Vec<usize>, mut total: usize) -> Vec<usize> {
    // Subtract later packets from the final size. This includes all PLT,
    // TLM, SOT and packed-header bytes regardless of progression order.
    for count in counts.iter_mut().rev() {
        let packets = *count;
        *count = total;
        total -= packets;
    }
    counts
}

#[cfg(any(feature = "encode", test))]
fn encode_samples_inner<const N: usize, S: Sample>(
    pixels: impl ExactSizeIterator<Item = [S; N]>,
    img_width: u32,
    img_height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
    counts: &mut [usize],
) -> Result<(), CodecError> {
    options.validate()?;
    S::check(options.precision)?;
    if N >= 3 && options.signed {
        return Err(CodecError::Unsupported("signed RGB".into()));
    }

    let width = img_width as usize;
    let height = img_height as usize;
    let expected = width
        .checked_mul(height)
        .ok_or_else(|| CodecError::InvalidData("image dimensions overflow usize".into()))?;

    if pixels.len() != expected {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: pixels.len(),
        });
    }
    if expected as u64 > S::MAX_SAMPLES / N as u64 {
        return Err(CodecError::InvalidData("too many samples".into()));
    }
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidData("image has zero dimension".into()));
    }

    if options.component_styles().skip(N).any(Option::is_some) {
        return Err(CodecError::InvalidData(
            "coding override for absent component".into(),
        ));
    }

    let info = ComponentInfo {
        precision: options.precision,
        signed: options.signed,
        x_rsiz: 1,
        y_rsiz: 1,
    };
    let mut components: Vec<_> = (0..N).map(|_| Vec::with_capacity(expected)).collect();
    for pixel in pixels {
        for (plane, word) in components.iter_mut().zip(pixel) {
            plane.push(info.center(word)?);
        }
    }
    encode_with_shifts(
        components.into_iter().map(Plane::Integer).collect(),
        vec![info; N],
        img_width,
        img_height,
        options,
        None,
        options.threads.map_or(1, usize::from),
        w,
        None,
        counts,
    )
}

/// Encode native planes, optionally transforming the first three. The image supplies
/// the origin, sampling, signedness and precision. Options control the tile
/// grid, coding and packet layout. Tile coordinates are absolute.
#[cfg(any(feature = "encode", test))]
pub fn encode_planar(
    image: &PlanarImage,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_native(image, options, w)
}

/// Encode native planes with up to 32 significant bits per sample.
#[cfg(any(feature = "encode", test))]
pub fn encode_planar32(
    image: &PlanarImage<u32>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_native(image, options, w)
}

/// Encode native planes with up to 38 significant bits per component.
#[cfg(any(feature = "encode", test))]
pub fn encode_planar64(
    image: &PlanarImage<u64>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_native(image, options, w)
}

/// Encode like [encode_planar64], processing independent tiles concurrently.
/// The nonzero thread count includes the caller and is capped at the number
/// of tiles and available CPUs. WebAssembly encodes serially. Tile output remains
/// in raster order, and each worker needs scratch space for one tile.
#[cfg(any(feature = "encode", test))]
pub fn encode_planar64_parallel(
    image: &PlanarImage<u64>,
    options: &Jpeg2kOptions,
    threads: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_native_inner(image, options, threads, w, &mut [])
}

#[cfg(any(feature = "encode", test))]
fn encode_native<S: Sample>(
    image: &PlanarImage<S>,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_native_inner(
        image,
        options,
        options.threads.map_or(1, usize::from),
        w,
        &mut [],
    )
}

#[cfg(any(feature = "encode", test))]
fn encode_native_inner<S: Sample>(
    image: &PlanarImage<S>,
    options: &Jpeg2kOptions,
    threads: usize,
    w: &mut dyn Write,
    counts: &mut [usize],
) -> Result<(), CodecError> {
    if threads == 0 {
        return Err(CodecError::InvalidData(
            "zero JPEG 2000 thread count".into(),
        ));
    }
    let frame = image.frame()?;
    let count = image.components.len();
    let mut options = options.clone();
    options.image_origin = image.origin;
    // The widest component determines the available preview and scalar
    // ranges. The first still supplies the default QCD for other planes.
    options.precision = image.components.iter().map(|c| c.precision).max().unwrap();
    options.validate()?;
    options.precision = image.components[0].precision;
    if options.component_styles().skip(count).any(Option::is_some) {
        return Err(CodecError::InvalidData(
            "coding override for absent component".into(),
        ));
    }
    let mut infos = Vec::with_capacity(count);
    let mut components = Vec::with_capacity(count);
    let mut total = 0;
    for plane in &image.components {
        let info = ComponentInfo {
            precision: plane.precision,
            signed: plane.signed,
            x_rsiz: plane.sampling.0,
            y_rsiz: plane.sampling.1,
        };
        info.validate()?;
        S::check(info.precision)?;
        let rect = frame.sampled(info.step());
        total += rect.area();
        if total > S::MAX_SAMPLES
            || rect.is_empty()
            || (rect.width(), rect.height()) != (plane.width, plane.height)
        {
            return Err(CodecError::InvalidData(
                "invalid native plane dimensions".into(),
            ));
        }
        if plane.samples.len() != rect.area() as usize {
            return Err(CodecError::DimensionMismatch {
                expected: rect.area() as usize,
                actual: plane.samples.len(),
            });
        }
        components.push(
            plane
                .samples
                .iter()
                .map(|&v| info.center(v))
                .collect::<Result<Vec<_>, _>>()?,
        );
        infos.push(info);
    }
    encode_with_shifts(
        components.into_iter().map(Plane::Integer).collect(),
        infos,
        image.width,
        image.height,
        &options,
        None,
        threads,
        w,
        None,
        counts,
    )
}

fn crop_plane<T: Copy>(plane: &[T], bounds: Rect, rect: Rect) -> Vec<T> {
    let mut samples = Vec::with_capacity(rect.area() as usize);
    for y in rect.y0..rect.y1 {
        let row = (y - bounds.y0) as usize * bounds.width() as usize;
        samples.extend_from_slice(
            &plane[row + (rect.x0 - bounds.x0) as usize..row + (rect.x1 - bounds.x0) as usize],
        );
    }
    samples
}

#[cfg(any(feature = "encode", test))]
fn encoding_siz(
    img_width: u32,
    img_height: u32,
    comp_info: Vec<ComponentInfo>,
    options: &Jpeg2kOptions,
) -> Result<SizMarker, CodecError> {
    let (ox, oy) = options.image_origin;
    let (tx, ty) = options.tile_origin;
    let overflow = || CodecError::InvalidData("invalid JPEG 2000 reference grid".into());
    let mut siz = build_siz(
        ox.checked_add(img_width).ok_or_else(overflow)?,
        oy.checked_add(img_height).ok_or_else(overflow)?,
        comp_info,
        options.tile_width,
        options.tile_height,
    );

    siz.x_osiz = ox;
    siz.y_osiz = oy;
    siz.x_tosiz = tx;
    siz.y_tosiz = ty;
    if options.tile_width == 0 {
        siz.x_tsiz = siz.x_siz.checked_sub(tx).ok_or_else(overflow)?;
    }
    if options.tile_height == 0 {
        siz.y_tsiz = siz.y_siz.checked_sub(ty).ok_or_else(overflow)?;
    }

    Ok(siz)
}

#[cfg(any(feature = "encode", test))]
fn encode_planes<T: Coefficient + Sync>(
    components: Vec<Plane<T>>,
    comp_info: Vec<ComponentInfo>,
    img_width: u32,
    img_height: u32,
    options: &Jpeg2kOptions,
    component_header: Option<&mct::Encoding>,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_with_shifts(
        components,
        comp_info,
        img_width,
        img_height,
        options,
        component_header,
        options.threads.map_or(1, usize::from),
        w,
        None,
        &mut [],
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(any(feature = "encode", test))]
fn encode_with_shifts<T: Coefficient + Sync>(
    mut components: Vec<Plane<T>>,
    comp_info: Vec<ComponentInfo>,
    img_width: u32,
    img_height: u32,
    options: &Jpeg2kOptions,
    component_header: Option<&mct::Encoding>,
    threads: usize,
    w: &mut dyn Write,
    shifts: Option<&[u8]>,
    counts: &mut [usize],
) -> Result<(), CodecError> {
    // An HT retry must discard counts from earlier tiles.
    counts.fill(0);
    for region in &options.regions_of_interest {
        if region.x.end > img_width
            || region.y.end > img_height
            || region
                .component
                .is_some_and(|c| usize::from(c) >= components.len())
        {
            return Err(CodecError::InvalidData(
                "region of interest outside image or component range".into(),
            ));
        }
    }
    let wide = components.len() > 256;
    let tile_changes = &options.tile_progression_changes;
    for changes in std::iter::once(&options.progression_changes).chain(tile_changes.values()) {
        let entry_size = if wide { 9 } else { 7 };
        if changes.len() > (u16::MAX as usize - 2) / entry_size
            || changes
                .iter()
                .any(|v| usize::from(v.components.end) > components.len())
        {
            return Err(CodecError::InvalidData(
                "progression changes exceed POC length or component range".into(),
            ));
        }
    }
    let (ox, oy) = options.image_origin;
    let overflow = || CodecError::InvalidData("invalid JPEG 2000 reference grid".into());
    let mut siz = encoding_siz(img_width, img_height, comp_info, options)?;

    let coding = |style: &crate::ComponentCoding| {
        let mut cod = build_cod(
            style.num_decomp_levels,
            style.cb_width_exp,
            style.cb_height_exp,
        );
        if options.spatial_kernel.is_some() {
            cod.transform = TransformType::Custom(2);
        } else if options.quantization.is_lossy() {
            cod.transform = TransformType::Irreversible97;
        }
        cod.cb_style = options.code_block_style;
        cod.block_coding = if options.ht_block_coding == HtBlockCoding::Mixed {
            BlockCoding::Mixed
        } else if options.high_throughput {
            // Only the vertical causal flag applies to pure HT components.
            cod.cb_style = crate::CodeBlockStyle::from_bits(options.code_block_style.bits() & 8);
            BlockCoding::Ht
        } else {
            BlockCoding::Part1
        };
        if !style.precinct_exponents.is_empty() {
            cod.scod = CODING_STYLE_PRECINCTS_USER;
            cod.precinct_sizes = style
                .precinct_exponents
                .iter()
                .map(|&(x, y)| x | (y << 4))
                .collect();
        }
        cod
    };
    let mut cod = coding(&options.default_coding());
    if options.multi_component_transform {
        if siz.components.len() < 3
            || siz.components[..3]
                .iter()
                .any(|c| c.step() != siz.components[0].step())
        {
            return Err(CodecError::InvalidData(
                "MCT requires three matching sample grids".into(),
            ));
        }
        cod.mct = 1;
    }
    cod.num_layers = 1 + options.preview_layers.len() as u16;
    cod.progression = options.progression;
    if options.sop {
        cod.scod |= CODING_STYLE_SOP;
    }
    if options.eph {
        cod.scod |= CODING_STYLE_EPH;
    }
    // Each reversible difference can need one more bit than the widest
    // input. Preserve the original sample precisions in SIZ.
    let rct = options.multi_component_transform && !options.quantization.is_lossy();
    let default_precision = if rct {
        siz.components[..3]
            .iter()
            .map(|c| c.precision)
            .max()
            .unwrap()
    } else {
        options.precision
    };
    let tables = &options.component_quantization;
    if tables
        .iter()
        .skip(siz.components.len())
        .any(Option::is_some)
    {
        return Err(CodecError::InvalidData(
            "quantization component outside SIZ".into(),
        ));
    }
    let override_steps = |c: usize| tables.get(c).and_then(Option::as_deref);
    let quantization =
        |precision: u8, num_levels: u8, steps: Option<&[crate::QuantizationStep]>| {
            let mut q = QcdMarker {
                sqcd: 0,
                guard_bits: options.guard_bits.unwrap_or(GUARD_BITS + u8::from(rct)),
                step_sizes: Vec::new(),
                mantissas: Vec::new(),
            };
            let scalar = |q: &mut QcdMarker, steps: &[crate::QuantizationStep]| {
                q.sqcd = 2;
                for step in steps.iter().cycle().take(1 + 3 * usize::from(num_levels)) {
                    q.step_sizes.push(i16::from(step.exponent));
                    q.mantissas.push(step.mantissa);
                }
            };
            if let Some(steps) = steps {
                scalar(&mut q, steps);
                return q;
            }
            match &options.quantization {
                Quantization::Reversible => {
                    // Five exponent bits and three guard bits give at most
                    // 37 magnitude planes (T.800 E-2). Use all available
                    // headroom per band. The block encoder checks actual magnitudes.
                    let growth = if num_levels == 0 { 0 } else { 2 };
                    let extra = if options.guard_bits.is_none() {
                        (precision + growth)
                            .saturating_sub(31)
                            .min(7 - q.guard_bits)
                    } else {
                        0
                    };
                    q.guard_bits += extra;
                    q.step_sizes = qcd_epsilons(precision - extra, num_levels);
                    for exponent in &mut q.step_sizes {
                        *exponent = (*exponent).min(31);
                    }
                }
                Quantization::ScalarDerived(step) => {
                    q.sqcd = 1;
                    q.step_sizes.push(i16::from(step.exponent));
                    q.mantissas.push(step.mantissa);
                }
                Quantization::ScalarExpounded(steps) => scalar(&mut q, steps),
            }
            q
        };
    let default_qcd = quantization(default_precision, cod.decomp_levels, None);
    let mut bands = Vec::with_capacity(siz.components.len());
    let mut cw = CodestreamWriter::new();
    cw.write_soc();
    if options.high_throughput {
        siz.rsiz |= 0x4000;
    }
    if let Some(header) = component_header {
        siz.rsiz |= 0x8100 | header.capabilities;
        cod.mct = mct::flags(&options.part2_transform);
    }
    if options.has_point_transforms() {
        siz.rsiz |= 0x8200;
    }
    if let Some(kernel) = &options.spatial_kernel {
        siz.rsiz |= kernel.capability();
    }
    cw.write_siz(&siz);
    // Compile the kernel for the tile styles, but keep CAP next to SIZ.
    let mut atk = ByteWriter::default();
    let kernel = options
        .spatial_kernel
        .as_ref()
        .map(|k| k.write_atk(2, options.wavelet_parameter_format, &mut atk))
        .transpose()?;
    let mut overrides = options
        .component_styles()
        .map(|v| v.as_ref().map(coding))
        .collect::<Vec<_>>();
    if let HtBlockCoding::Part1Components(indices) = &options.ht_block_coding {
        overrides.resize_with(siz.components.len(), || None);
        for &c in indices {
            let entry = overrides
                .get_mut(usize::from(c))
                .ok_or_else(|| CodecError::InvalidData("Part 1 component outside SIZ".into()))?;
            let style = entry.get_or_insert_with(|| cod.clone());
            style.block_coding = BlockCoding::Part1;
            style.cb_style = options.code_block_style;
        }
    }
    let styles: Vec<_> = siz
        .components
        .iter()
        .enumerate()
        .map(|(c, info)| {
            let style = if let Some(Some(style)) = overrides.get(c) {
                style
            } else {
                &cod
            };
            let precision = if rct && c < 3 {
                default_precision
            } else {
                info.precision
            };
            if style.decomp_levels != cod.decomp_levels
                || precision != default_precision
                || override_steps(c).is_some()
            {
                let q = quantization(precision, style.decomp_levels, override_steps(c));
                bands.push(Cow::Owned(
                    quantization_bands(&q, style.decomp_levels).into_owned(),
                ));
            } else {
                bands.push(quantization_bands(&default_qcd, style.decomp_levels));
            }
            // H.2.2: separate every background magnitude from the
            // selected coefficients, across all tiles of this component.
            let mut roi = 0;
            if options
                .regions_of_interest
                .iter()
                .any(|r| r.component.is_none_or(|index| usize::from(index) == c))
            {
                let q = &bands[c];
                let max_exp = *q.step_sizes.iter().max().unwrap();
                roi = shifts.map_or_else(
                    || mb_from_epsilon(max_exp as u8, q.guard_bits) as u8,
                    |s| s[c],
                );
            }
            TileStyle {
                cod: style,
                reversible: !options.quantization.is_lossy(),
                kernel: kernel.as_ref(),
                step: info.step(),
                roi,
            }
        })
        .collect();
    if options.high_throughput {
        cw.write_cap(
            &bands,
            &styles,
            options,
            component_header.is_some_and(mct::Encoding::has_tile_offsets),
        );
    }
    cw.bw.write_bytes(&atk.into_bytes());
    cw.write_cod(&cod);
    cw.write_quantization(None, &default_qcd);
    for comment in &options.comments {
        cw.write_comment(comment)?;
    }
    let offsets = &options.component_registration;
    if !offsets.is_empty() {
        if offsets.len() != siz.components.len() || offsets.len() > (u16::MAX as usize - 2) / 4 {
            return Err(CodecError::InvalidData(
                "invalid JPEG 2000 CRG component count".into(),
            ));
        }
        cw.bw.write_u16(MARKER_CRG);
        cw.bw.write_u16(2 + 4 * offsets.len() as u16);
        for &(x, y) in offsets {
            cw.bw.write_u16(x);
            cw.bw.write_u16(y);
        }
    }
    for (c, style) in styles.iter().enumerate() {
        if overrides.get(c).is_some_and(Option::is_some) {
            cw.write_coc(c as u16, style.cod);
        }
        let precision = if rct && c < 3 {
            default_precision
        } else {
            siz.components[c].precision
        };
        if style.cod.decomp_levels != cod.decomp_levels
            || precision != default_precision
            || override_steps(c).is_some()
        {
            let q = if default_qcd.sqcd == 1 && override_steps(c).is_none() {
                &default_qcd
            } else {
                &bands[c]
            };
            cw.write_quantization(Some(c as u16), q);
        }
        if style.roi != 0 {
            cw.write_rgn(c as u16, style.roi);
        }
    }
    let frame = Rect {
        x0: ox,
        y0: oy,
        x1: siz.x_siz,
        y1: siz.y_siz,
    };
    let grid = tile_grid(&siz)?;
    if tile_changes.keys().any(|&t| usize::from(t) >= grid.len()) {
        return Err(CodecError::InvalidData(
            "progression changes for absent tile".into(),
        ));
    }
    // T.800 B.12.1.3–4 require power-of-two sampling for RPCL and PCRL.
    // A tile POC replaces the main progression, including its grid constraints.
    let interleaves = |order| matches!(order, ProgressionOrder::Rpcl | ProgressionOrder::Pcrl);
    let binary_grid = |changes: &[ProgressionChange]| {
        if changes.is_empty() {
            interleaves(options.progression)
        } else {
            changes.iter().any(|p| interleaves(p.order))
        }
    };
    if ((tile_changes.len() < grid.len() && binary_grid(&options.progression_changes))
        || tile_changes.values().any(|v| binary_grid(v)))
        && siz
            .components
            .iter()
            .any(|p| !p.x_rsiz.is_power_of_two() || !p.y_rsiz.is_power_of_two())
    {
        return Err(CodecError::InvalidData(
            "RPCL and PCRL require power-of-two sampling intervals".into(),
        ));
    }
    let raw_points;
    let points = if let Some(header) = component_header {
        header.write_main(&mut cw.bw, &options.part2_transform);
        &header.points
    } else {
        raw_points = nlt::Encoding::new(options, components.len(), |c| {
            let info = &siz.components[c];
            (info.precision, info.signed)
        })?;
        &raw_points
    };
    points.write_main(&mut cw.bw, grid.len())?;
    // OpenJPEG can accumulate main and tile POC entries. Use a single
    // source of progression volumes per tile for interoperable overrides.
    if tile_changes.is_empty() {
        cw.write_poc(&options.progression_changes);
    }
    // T.800 H.2.2's conservative shift can put the selected coefficients
    // beyond the backend or packet pass limit. Measure the largest actually
    // selected magnitude across all tiles before fixing the main RGN.
    let mut measure = (shifts.is_none()
        && styles.iter().any(|s| 2 * s.roi > s.plane_limit(options)))
    .then(|| styles.iter().map(|s| s.roi).collect::<Vec<_>>());
    use crate::tile::ShiftMeasure;
    // With Maxshift the cleanup can exceed the backend's 24,030-byte
    // MagSgn buffer. Retain the source for a retry only when a full
    // block could need it. Each sample uses at most Mb+roi+1 bits
    // here, with at least seven payload bits per byte after stuffing.
    // Keep every preview cutoff within the added zero planes, so a
    // reduced shift never discards a selected coefficient bit or changes
    // whole-block inclusion. Resolution layers have no magnitude cutoff.
    let shift_floor = if options.resolution_layers {
        1
    } else {
        options.preview_layers.first().copied().unwrap_or(1).max(1)
    };
    let needs_retry_source = |c: usize| {
        let style = &styles[c];
        let width = style.cod.code_block_width() as u32;
        let height = style.cod.code_block_height() as u32;
        (width == 64 && height == 64 || style.roi > shift_floor)
            && style.cod.block_coding != BlockCoding::Part1
            && style.plane_limit(options) <= 56
            && style.roi != 0
            && {
                let q = &bands[c];
                let max_exp = *q.step_sizes.iter().max().unwrap();
                let mb = mb_from_epsilon(max_exp as u8, q.guard_bits);
                img_width.min(siz.x_tsiz).min(width)
                    * img_height.min(siz.y_tsiz).min(height)
                    * (mb + u32::from(style.roi) + 1)
                    >= 24_030 * 7
            }
    };
    let retry_ht = (0..styles.len()).any(needs_retry_source);
    // Keep the main header open until the tile lengths and packed headers are known.
    if options.plm && options.plt {
        return Err(CodecError::InvalidData(
            "choose either PLM or PLT packet lengths".into(),
        ));
    }
    let mut plm = options.plm.then(crate::plm::Writer::default);
    let emit_tlm = options.tlm
        || options.high_throughput
            && cod.progression == ProgressionOrder::Rpcl
            && options.progression_changes.is_empty();
    let mut lengths = Vec::new();
    let mut ppm = (options.packet_headers == crate::PacketHeaders::Main)
        .then(|| PackedWriter::new(MARKER_PPM));
    let main = (emit_tlm || ppm.is_some() || options.plm)
        .then(|| std::mem::replace(&mut cw, CodestreamWriter::new()));
    let crop = |components: &[Plane<T>], tile: Rect| -> Vec<Plane<T>> {
        components
            .iter()
            .zip(&styles)
            .map(|(plane, style)| {
                let bounds = frame.sampled(style.step);
                let rect = tile.sampled(style.step);
                match plane {
                    Plane::Integer(p) => Plane::Integer(crop_plane(p, bounds, rect)),
                    Plane::Float(p) => Plane::Float(crop_plane(p, bounds, rect)),
                }
            })
            .collect()
    };
    struct EncodedTile {
        header: Vec<u8>,
        bytes: Vec<u8>,
        parts: Vec<crate::tile::EncodedPart>,
    }
    let encode_tile = |index: usize,
                       mut planes: Vec<Plane<T>>,
                       packed: Option<&mut PackedWriter>,
                       measurement: Option<ShiftMeasure<'_>>,
                       totals: &mut [usize]|
     -> Result<EncodedTile, CodecError> {
        let tile = grid[index];
        // A tile COD can require re-emitting main COCs. Component index
        // width still comes from the codestream SIZ in that case.
        let mut local = CodestreamWriter {
            wide,
            ..CodestreamWriter::new()
        };
        if let Some(header) = component_header {
            let transform = options
                .part2_tile_transforms
                .get(&(index as u16))
                .or_else(|| {
                    header
                        .overrides_offsets(index as u16)
                        .then_some(&options.part2_transform)
                });
            if let Some(transform) = transform {
                let tile_flags = mct::flags(transform);
                if tile_flags != cod.mct {
                    local.write_cod(&CodMarker {
                        mct: tile_flags,
                        ..cod.clone()
                    });
                    // Tile COD takes precedence over main-header COC.
                    for (c, style) in overrides.iter().enumerate() {
                        if let Some(style) = style {
                            local.write_coc(c as u16, style);
                        }
                    }
                }
                header.write_definition(&mut local.bw, transform, Some(index as u16));
            }
            header.check_work(transform.unwrap_or(&options.part2_transform), tile.area())?;
        }
        points.write_tile(&mut local.bw, index as u16);
        let changes = tile_changes
            .get(&(index as u16))
            .unwrap_or(&options.progression_changes);
        if !tile_changes.is_empty() {
            local.write_poc(changes);
        }
        // Annex J analysis already consumed point-transformed input planes.
        // Other raw inputs are still centered and in native sampling order.
        if component_header.is_none() && options.has_point_transforms() {
            for (c, plane) in planes.iter_mut().enumerate() {
                if let Plane::Integer(samples) = plane {
                    points.apply(index as u16, c as u16, samples, true)?;
                }
            }
        }
        let planes: Vec<_> = planes
            .into_iter()
            .map(|plane| match plane {
                Plane::Integer(buf) if options.quantization.is_lossy() => {
                    Plane::Float(buf.into_iter().map(|v| v.into() as f32).collect())
                }
                other => other,
            })
            .collect();
        let mut ppt = (options.packet_headers == crate::PacketHeaders::TilePart)
            .then(|| PackedWriter::new(MARKER_PPT));
        let payload = encode_components(
            planes,
            tile,
            &cod,
            &styles,
            options,
            changes,
            packed.or(ppt.as_mut()),
            measurement,
            totals,
            |c, kind, level| {
                let i = qcd_band_index(kind, level, styles[c].cod.decomp_levels);
                let q = &bands[c];
                let mb = mb_from_epsilon(q.step_sizes[i] as u8, q.guard_bits);
                let step = if q.sqcd == 0 {
                    1.0
                } else {
                    scalar_step(
                        q,
                        i,
                        siz.components[c].precision
                            + if kernel.is_some() { gain_log2(kind) } else { 0 },
                    )
                };
                (mb, step)
            },
        );

        let (bytes, parts) = payload?;
        Ok(EncodedTile {
            header: local.into_bytes(),
            bytes,
            parts,
        })
    };
    let mut tile_comments = BTreeMap::new();
    if measure.is_none() {
        for entry in &options.tile_part_comments {
            tile_comments
                .entry((entry.tile, entry.part))
                .or_insert_with(CodestreamWriter::new)
                .write_comment(&entry.comment)?;
        }
    }
    let mut emit = |index: usize, tile: EncodedTile| -> Result<(), CodecError> {
        let EncodedTile {
            header: local,
            bytes: tile_bitstream,
            parts,
        } = tile;
        let num_tile_parts = u8::try_from(parts.len()).map_err(|_| overflow())?;
        let mut start = 0;
        for (part, encoded) in parts.into_iter().enumerate() {
            let payload = &tile_bitstream[start..encoded.end];
            start = encoded.end;
            let comments = tile_comments
                .remove(&(index as u16, part as u8))
                .map(CodestreamWriter::into_bytes)
                .unwrap_or_default();
            let plt = if let Some(writer) = &mut plm {
                writer.push_part(&encoded.plt)?;
                &[][..]
            } else {
                &encoded.plt[..]
            };
            let headers = plt.len() + encoded.ppt.len() + if part == 0 { local.len() } else { 0 };
            let length = u32::try_from(payload.len())
                .ok()
                .and_then(|n| n.checked_add(14))
                .and_then(|n| n.checked_add(u32::try_from(headers).ok()?))
                .and_then(|n| n.checked_add(u32::try_from(comments.len()).ok()?))
                .ok_or_else(overflow)?;
            if emit_tlm {
                lengths.push((index as u16, length));
            }
            cw.write_sot(&SotMarker {
                tile_index: index as u16,
                tile_part_len: length,
                tile_part_idx: part as u8,
                num_tile_parts,
            });
            if part == 0 {
                cw.write_bytes(&local);
            }
            cw.write_bytes(&comments);
            cw.write_bytes(&encoded.ppt);
            cw.write_bytes(plt);
            cw.write_sod();
            cw.write_bytes(payload);
        }

        Ok(())
    };
    let concurrent = threads > 1 && grid.len() > 1;
    let result = if let Some(global) = measure.as_mut().filter(|_| concurrent) {
        // Each tile only tightens the per-component shift. The main RGN
        // must fit the largest selected coefficient anywhere in the image.
        parallel::ordered(
            grid.len(),
            threads,
            |index| {
                let mut limits: Vec<_> = styles.iter().map(|s| s.roi).collect();
                encode_tile(
                    index,
                    crop(&components, grid[index]),
                    None,
                    Some(ShiftMeasure::Selected(&mut limits)),
                    &mut [],
                )?;
                Ok(limits)
            },
            |_, limits| {
                for (shift, limit) in global.iter_mut().zip(limits) {
                    *shift = (*shift).min(limit);
                }
                Ok(())
            },
        )
    } else if concurrent {
        let pack_main = ppm.is_some();
        let layers = counts.len();
        parallel::ordered(
            grid.len(),
            threads,
            |index| {
                let mut headers = pack_main.then(|| PackedWriter::new(MARKER_PPM));
                let mut lengths = vec![0; layers];
                let tile = encode_tile(
                    index,
                    crop(&components, grid[index]),
                    headers.as_mut(),
                    None,
                    &mut lengths,
                )?;
                Ok((tile, headers, lengths))
            },
            |index, (tile, headers, lengths)| {
                for (total, length) in counts.iter_mut().zip(lengths) {
                    *total = total.checked_add(length).ok_or_else(overflow)?;
                }
                if let (Some(main), Some(headers)) = (&mut ppm, headers) {
                    main.append_tile(headers)?;
                }
                emit(index, tile)
            },
        )
    } else {
        grid.iter().enumerate().try_for_each(|(index, &tile)| {
            let planes = if grid.len() == 1 && !retry_ht && measure.is_none() {
                std::mem::take(&mut components)
            } else {
                crop(&components, tile)
            };
            let payload = encode_tile(
                index,
                planes,
                ppm.as_mut(),
                measure.as_deref_mut().map(ShiftMeasure::Selected),
                counts,
            )?;
            if measure.is_some() {
                Ok(())
            } else {
                emit(index, payload)
            }
        })
    };
    // No bytes reach the caller before every tile has been coded.
    if retry_ht && matches!(&result, Err(CodecError::HtBlockCapacity(_))) {
        // Explicit rectangular dimensions cannot be reduced. Find the
        // smallest positive shift separating every background magnitude
        // across the frame while preserving preview thresholds.
        let rectangular = |c: usize| {
            needs_retry_source(c)
                && styles[c].cod.code_block_width() != styles[c].cod.code_block_height()
        };
        let mut overflow = vec![false; styles.len()];
        let mut floors: Vec<_> = (0..styles.len())
            .map(|c| u8::from(needs_retry_source(c)))
            .collect();
        if styles.len() > 1 || rectangular(0) {
            for (index, &tile) in grid.iter().enumerate() {
                encode_tile(
                    index,
                    crop(&components, tile),
                    None,
                    Some(ShiftMeasure::Background {
                        floors: &mut floors,
                        overflow: &mut overflow,
                    }),
                    &mut [],
                )?;
            }
        } else {
            overflow[0] = true;
        }
        let mut smaller = options.clone();
        let mut reduced: Vec<_> = styles.iter().map(|s| s.roi).collect();
        // A precinct or decomposition override may still use the
        // default block size. Retry all failed styles in one pass.
        for (c, &failed) in overflow.iter().enumerate() {
            if !failed {
                continue;
            }
            if rectangular(c) {
                floors[c] = floors[c].max(shift_floor);
                if floors[c] >= reduced[c] {
                    return result;
                }
                reduced[c] = floors[c];
                continue;
            }
            if let Some(style) = smaller.component_style_mut(c) {
                style.cb_width_exp = 5;
                style.cb_height_exp = 5;
            } else {
                smaller.cb_width_exp = 5;
                smaller.cb_height_exp = 5;
            }
        }
        if !overflow.contains(&true) {
            return result;
        }
        return encode_with_shifts(
            components,
            siz.components,
            img_width,
            img_height,
            &smaller,
            component_header,
            threads,
            w,
            Some(&reduced),
            counts,
        );
    }
    result?;
    if let Some(measured) = measure {
        return encode_with_shifts(
            components,
            siz.components,
            img_width,
            img_height,
            options,
            component_header,
            threads,
            w,
            Some(&measured),
            counts,
        );
    }
    if let Some((&(tile, part), _)) = tile_comments.first_key_value() {
        return Err(CodecError::InvalidData(format!(
            "missing JPEG 2000 comment destination tile {tile}, part {part}"
        )));
    }
    cw.write_eoc();

    if let Some(mut main) = main {
        main.write_tlm(&lengths)?;
        if let Some(plm) = plm {
            main.write_bytes(&plm.finish());
        }
        let packed = ppm.map(PackedWriter::finish).transpose()?;
        w.write_all(&main.into_bytes())?;
        if let Some(bytes) = packed {
            w.write_all(&bytes)?;
        }
    }
    let bytes = cw.into_bytes();
    w.write_all(&bytes).map_err(CodecError::Io)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Decode options / legacy policy
// ---------------------------------------------------------------------------

/// How [`decode_with_options`] treats the non-conformant v1.0.0 / Go "legacy"
/// raw-DWT format.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LegacyPolicy {
    /// Decode conformant streams; transparently fall back to the legacy format
    /// when its fingerprint is present. The default for [`decode`].
    #[default]
    Auto,
    /// Only decode conformant T.800 streams; reject legacy input.
    StandardOnly,
    /// Only decode legacy streams; reject conformant input.
    LegacyOnly,
}

/// Options controlling [`decode_with_options`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeOptions {
    /// Maximum tile workers including the caller. None uses one thread.
    /// WebAssembly runs serially. Explicit parallel APIs override this field.
    pub threads: Option<std::num::NonZeroUsize>,
    /// Require a Part 15 HT codestream instead of Part 1.
    pub high_throughput: bool,
    /// HLG display peak in cd/m² for HDR JPH rendering. Defaults to 1000.
    /// Ignored for PQ, which encodes absolute luminance.
    #[cfg(feature = "htj2k")]
    pub hlg_peak_nits: Option<std::num::NonZeroU16>,
    /// Require RPCL progression, a TLM marker and a base dimension at most 64.
    pub require_rpcl: bool,
    /// Require a component transform. True selects reversible, false irreversible.
    pub require_color_transform: Option<bool>,
    /// Omit this many finest wavelet resolutions. Each step halves both grid
    /// coordinates, rounding endpoints up. Layout and limits apply before
    /// reduction. Every tile component must have at least this many levels.
    pub reduce: u8,
    /// Skip entropy decoding of this many finest resolutions. Defaults to
    /// [Self::reduce]. A larger value reconstructs missing detail bands as
    /// zero on the requested output grid. Complete streams still undergo
    /// packet framing checks. Every tile component must have enough levels.
    pub skip_read_resolutions: Option<u8>,
    /// Replace a code-block with zero wavelet coefficients if the HT
    /// entropy decoder fails or an MQ segmentation symbol is invalid.
    /// Off by default. Use only for best-effort previews. A successful
    /// decode may contain concealed data, even with `require_reversible`.
    /// Header, length and coefficient-range errors remain fatal.
    pub conceal_block_errors: bool,
    /// For previews of complete streams, skip damaged precincts with valid PLM or PLT
    /// lengths (packed headers also require intact EPH markers),
    /// otherwise abandon the tile after a packet framing error. Completed precincts
    /// survive. Tile boundaries must still be valid. Disabled for indexing,
    /// partial streams and JPIP. See [DecodeReport::incomplete_tiles].
    pub conceal_packet_errors: bool,
    /// Reconstruct at most this many quality layers per tile. The complete
    /// codestream is required except for [decode_partial_planar64] and JPP or JPT responses.
    /// None decodes all available layers.
    pub max_layers: Option<std::num::NonZeroU16>,
    /// Legacy-format handling policy.
    pub legacy: LegacyPolicy,
    /// Reject irreversible transforms for lossless-only transfer syntaxes.
    pub require_reversible: bool,
    /// Accept mismatched Part 1 transform and quantization markers as OpenJPEG
    /// does. Integer 5/3 ignores scalar mantissas and floating 9/7 uses a zero
    /// mantissa for exponent-only steps. Disabled by `require_reversible`.
    pub openjpeg_quantization: bool,
    /// Reject a component transform when the container specifies independent
    /// color samples that the caller will convert after decoding.
    pub require_independent_components: bool,
    /// Reject Part 1 RCT/ICT while allowing Annex J transforms across frames.
    pub forbid_part1_color_transform: bool,
    /// Limit on native samples and, separately, on rendered RGB or RGBA samples.
    pub max_samples: Option<usize>,
    /// Require this native (width, height, component count) before reconstruction.
    /// Every plane must have the specified dimensions unless
    /// [`Self::allow_subsampled_chroma`] is set.
    pub expected_layout: Option<(u32, u32, usize)>,
    /// Also accept a full-grid first plane with two equally sampled chroma
    /// planes in `expected_layout`. Planar decoding still returns native samples.
    pub allow_subsampled_chroma: bool,
}

impl DecodeOptions {
    fn read_skip(&self) -> u8 {
        self.skip_read_resolutions.unwrap_or(self.reduce)
    }
}

/// Whether the `legacy-decode` feature (and therefore the legacy decode path) is
/// compiled in.
const LEGACY_AVAILABLE: bool = cfg!(feature = "legacy-decode");

// ---------------------------------------------------------------------------
// Structured main-header + tile-part parse (no marker rescans)
// ---------------------------------------------------------------------------

/// Everything the decoder needs, recovered from a single bounds-checked walk.
struct Parsed<'a> {
    concealed_blocks: std::sync::atomic::AtomicUsize,
    incomplete_tiles: std::sync::atomic::AtomicUsize,
    registration: Option<&'a [u8]>,
    coded_infos: Option<Vec<ComponentInfo>>,
    pre_nlt: Option<Vec<ComponentInfo>>,
    high_throughput: bool,
    tlm: bool,
    infos: Vec<ComponentInfo>,
    cod: CodMarker,
    qcd: QcdMarker,
    components: Overrides,
    changes: Vec<ProgressionChange>,
    img_w: u32,
    img_h: u32,
    tiles: Vec<Tile<'a>>,
}

#[derive(Default)]
struct Overrides {
    kernels: BTreeMap<u8, Arc<atk::Kernel>>,
    nlt: BTreeMap<usize, nlt::Nlt>,
    roi: BTreeMap<usize, u8>,
    coding: BTreeMap<usize, CodMarker>,
    quantization: BTreeMap<usize, QcdMarker>,
}

struct Tile<'a> {
    plt: Option<Box<crate::plt::Lengths>>,
    jpt_prefix: bool,
    pipeline: Option<Arc<mct::Pipeline>>,
    cod: Option<CodMarker>,
    qcd: Option<QcdMarker>,
    components: Overrides,
    changes: Vec<ProgressionChange>,
    bounds: Rect,
    bytes: Cow<'a, [u8]>,
    precincts: Option<BTreeMap<u64, crate::tile::PrecinctBin>>,
    headers: Option<Headers<'a>>,
    parts: u16,
    declared: u8,
}

impl Tile<'_> {
    fn coding<'a>(&'a self, main: &'a Parsed, c: usize) -> &'a CodMarker {
        // T.800 A.6: tile component > tile default > main component > main default.
        self.components
            .coding
            .get(&c)
            .or(self.cod.as_ref())
            .or(main.components.coding.get(&c))
            .unwrap_or(&main.cod)
    }

    fn quantization<'a>(&'a self, main: &'a Parsed, c: usize) -> &'a QcdMarker {
        self.components
            .quantization
            .get(&c)
            .or(self.qcd.as_ref())
            .or(main.components.quantization.get(&c))
            .unwrap_or(&main.qcd)
    }
}

trait Sample: Copy + Default + From<u16> + Send {
    type Coeff: Coefficient + Sync;
    const BITS: u8;
    const MAX_SAMPLES: u64 = MAX_IMAGE_AREA * 16 / Self::BITS as u64;
    fn value(self, signed: bool) -> i64;
    fn word(v: i64) -> Self;
    fn check(precision: u8) -> Result<(), CodecError> {
        if precision > Self::BITS {
            return Err(CodecError::Unsupported(format!(
                "{}-bit output cannot hold {precision}-bit samples",
                Self::BITS
            )));
        }
        Ok(())
    }
}

impl Sample for u16 {
    type Coeff = i32;
    const BITS: u8 = 16;
    fn value(self, signed: bool) -> i64 {
        if signed {
            i64::from(self as i16)
        } else {
            i64::from(self)
        }
    }
    fn word(v: i64) -> Self {
        v as Self
    }
}

impl Sample for u32 {
    type Coeff = i64;
    const BITS: u8 = 32;
    fn value(self, signed: bool) -> i64 {
        if signed {
            i64::from(self as i32)
        } else {
            i64::from(self)
        }
    }
    fn word(v: i64) -> Self {
        v as Self
    }
}

impl Sample for u64 {
    type Coeff = i64;
    const BITS: u8 = 64;
    fn value(self, signed: bool) -> i64 {
        if signed {
            self as i64
        } else {
            // Unsigned inputs above i64::MAX must fail the precision check.
            i64::try_from(self).unwrap_or(i64::MAX)
        }
    }
    fn word(v: i64) -> Self {
        v as Self
    }
}

impl ComponentInfo {
    fn center<S: Sample>(&self, word: S) -> Result<S::Coeff, CodecError> {
        let half = 1i64 << (self.precision - 1);
        let sample = word.value(self.signed) - if self.signed { 0 } else { half };
        if !(-half..half).contains(&sample) {
            return Err(CodecError::InvalidData(format!(
                "sample outside {}-bit range",
                self.precision
            )));
        }
        Ok(S::Coeff::from_i64(sample))
    }
    fn step(&self) -> (u8, u8) {
        (self.x_rsiz, self.y_rsiz)
    }
    fn validate(&self) -> Result<(), CodecError> {
        if !(1..=38).contains(&self.precision) {
            return Err(CodecError::Unsupported(
                "only 1 to 38-bit samples supported".into(),
            ));
        }
        if self.x_rsiz == 0 || self.y_rsiz == 0 {
            return Err(CodecError::InvalidData(
                "zero component sampling factor".into(),
            ));
        }
        Ok(())
    }
}

fn validate_planes(siz: &SizMarker) -> Result<(), CodecError> {
    let frame = Rect {
        x0: siz.x_osiz,
        y0: siz.y_osiz,
        x1: siz.x_siz,
        y1: siz.y_siz,
    };
    let mut total = 0;
    for info in &siz.components {
        info.validate()?;
        let bounds = frame.sampled(info.step());
        if bounds.is_empty() {
            return Err(CodecError::InvalidData("empty image component".into()));
        }
        total += bounds.area();
        if total > MAX_IMAGE_AREA {
            return Err(CodecError::InvalidData("too many component samples".into()));
        }
    }
    Ok(())
}

fn tile_count(siz: &SizMarker) -> Result<u32, CodecError> {
    if siz.x_tosiz > siz.x_osiz
        || siz.y_tosiz > siz.y_osiz
        || siz.x_osiz - siz.x_tosiz >= siz.x_tsiz
        || siz.y_osiz - siz.y_tosiz >= siz.y_tsiz
    {
        return Err(CodecError::InvalidData(
            "first tile must contain image origin".into(),
        ));
    }
    let nx = siz.num_x_tiles();
    let count = nx
        .checked_mul(siz.num_y_tiles())
        .filter(|&v| v <= 65535)
        .ok_or_else(|| CodecError::InvalidData("too many JPEG 2000 tiles".into()))?;
    Ok(count)
}

fn tile_grid(siz: &SizMarker) -> Result<Vec<Rect>, CodecError> {
    let count = tile_count(siz)?;
    let nx = siz.num_x_tiles();
    Ok((0..count)
        .map(|i| {
            let x0 = siz.x_tosiz + (i % nx) * siz.x_tsiz;
            let y0 = siz.y_tosiz + (i / nx) * siz.y_tsiz;
            Rect {
                x0: x0.max(siz.x_osiz),
                y0: y0.max(siz.y_osiz),
                x1: x0.saturating_add(siz.x_tsiz).min(siz.x_siz),
                y1: y0.saturating_add(siz.y_tsiz).min(siz.y_siz),
            }
        })
        .collect())
}

/// Read one marker segment's length and return the absolute index one past its
/// content, validating the length is at least 2 (it counts its own field).
fn seg_content_end(br: &ByteReader, length: u16) -> Result<usize, CodecError> {
    let content = (length as usize)
        .checked_sub(2)
        .ok_or_else(|| CodecError::InvalidData("marker segment length < 2".into()))?;
    br.position()
        .checked_add(content)
        .ok_or_else(|| CodecError::InvalidData("marker segment length overflow".into()))
}

/// Advance `br` to `end`, erroring if the fields already overran it.
fn seek_to(br: &mut ByteReader, end: usize) -> Result<(), CodecError> {
    if br.position() > end {
        return Err(CodecError::InvalidData(
            "marker segment fields exceed its declared length".into(),
        ));
    }
    br.skip(end - br.position()).map_err(io_err)
}

fn read_siz(br: &mut ByteReader, channels: usize) -> Result<(SizMarker, u32, u32), CodecError> {
    let length = br.read_u16().map_err(io_err)?;
    let end = seg_content_end(br, length)?;
    let rsiz = br.read_u16().map_err(io_err)?;
    let x_siz = br.read_u32().map_err(io_err)?;
    let y_siz = br.read_u32().map_err(io_err)?;
    let x_osiz = br.read_u32().map_err(io_err)?;
    let y_osiz = br.read_u32().map_err(io_err)?;
    let x_tsiz = br.read_u32().map_err(io_err)?;
    let y_tsiz = br.read_u32().map_err(io_err)?;
    let x_tosiz = br.read_u32().map_err(io_err)?;
    let y_tosiz = br.read_u32().map_err(io_err)?;
    let num_comps = br.read_u16().map_err(io_err)?;

    if rsiz & 0x8100 != 0x8100 && channels != 0 && usize::from(num_comps) != channels {
        return Err(CodecError::Unsupported(format!(
            "expected {channels} components (Csiz = {num_comps})"
        )));
    }
    if !(1..=16384).contains(&num_comps) || length != 38 + 3 * num_comps {
        return Err(CodecError::InvalidData(
            "invalid SIZ component table".into(),
        ));
    }
    let mut components = Vec::with_capacity(usize::from(num_comps));
    for _ in 0..num_comps {
        let ssiz = br.read_u8()?;
        let info = ComponentInfo {
            precision: (ssiz & 127) + 1,
            signed: ssiz & 128 != 0,
            x_rsiz: br.read_u8()?,
            y_rsiz: br.read_u8()?,
        };
        info.validate()?;
        components.push(info);
    }
    if x_tsiz == 0 || y_tsiz == 0 {
        return Err(CodecError::InvalidData(
            "SIZ tile size has a zero dimension".into(),
        ));
    }
    if x_siz <= x_osiz || y_siz <= y_osiz {
        return Err(CodecError::InvalidData(
            "SIZ image has a zero dimension".into(),
        ));
    }
    // Allocation cap.
    let area = u64::from(x_siz - x_osiz)
        .checked_mul(u64::from(y_siz - y_osiz))
        .ok_or_else(|| CodecError::InvalidData("image area overflow".into()))?;
    if area > MAX_IMAGE_AREA {
        return Err(CodecError::InvalidData(format!(
            "image area {area} exceeds the {MAX_IMAGE_AREA} sample cap"
        )));
    }

    let siz = SizMarker {
        rsiz,
        x_siz,
        y_siz,
        x_osiz,
        y_osiz,
        x_tsiz,
        y_tsiz,
        x_tosiz,
        y_tosiz,
        components,
    };
    validate_planes(&siz)?;
    seek_to(br, end)?;
    Ok((siz, x_siz - x_osiz, y_siz - y_osiz))
}

fn read_poc(
    br: &mut ByteReader,
    channels: usize,
    changes: &mut Vec<ProgressionChange>,
) -> Result<(), CodecError> {
    let length = usize::from(br.read_u16()?);
    let size = if channels > 256 { 9 } else { 7 };
    if length < 2 + size || (length - 2) % size != 0 {
        return Err(CodecError::InvalidData("invalid POC segment length".into()));
    }
    for _ in 0..(length - 2) / size {
        let r = br.read_u8()?;
        let c = if channels > 256 {
            br.read_u16()?
        } else {
            u16::from(br.read_u8()?)
        };
        let layer_end = br.read_u16()?;
        let r_end = br.read_u8()?;
        let c_end = if channels > 256 {
            br.read_u16()?
        } else {
            match br.read_u8()? {
                0 => 256,
                v => u16::from(v),
            }
        };
        let order = ProgressionOrder::from_byte(br.read_u8()?)
            .ok_or_else(|| CodecError::InvalidData("invalid POC progression".into()))?;
        let change = ProgressionChange {
            resolutions: r..r_end,
            components: c..c_end,
            layer_end,
            order,
        };
        change.validate()?;
        changes.push(change);
    }
    Ok(())
}

fn read_cod(br: &mut ByteReader) -> Result<CodMarker, CodecError> {
    let length = br.read_u16().map_err(io_err)?;
    let end = seg_content_end(br, length)?;
    let scod = br.read_u8().map_err(io_err)?;
    let prog_byte = br.read_u8().map_err(io_err)?;
    let num_layers = br.read_u16().map_err(io_err)?;
    let mct = br.read_u8().map_err(io_err)?;
    // Support matrix (each with a specific message).
    if scod & !(CODING_STYLE_PRECINCTS_USER | CODING_STYLE_SOP | CODING_STYLE_EPH) != 0 {
        return Err(CodecError::Unsupported(
            "COD Scod reserved flags not supported".into(),
        ));
    }
    let progression = ProgressionOrder::from_byte(prog_byte)
        .ok_or_else(|| CodecError::InvalidData(format!("unknown progression order {prog_byte}")))?;
    if num_layers == 0 {
        return Err(CodecError::Unsupported(format!(
            "invalid layer count {num_layers}"
        )));
    }
    if !matches!(mct, 0 | 1 | 2 | 4 | 6) {
        return Err(CodecError::Unsupported(
            "unknown multiple-component transform".into(),
        ));
    }
    read_coding_style(br, end, scod, progression, num_layers, mct)
}

fn read_coding_style(
    br: &mut ByteReader,
    end: usize,
    scod: u8,
    progression: ProgressionOrder,
    num_layers: u16,
    mct: u8,
) -> Result<CodMarker, CodecError> {
    let decomp_levels = br.read_u8().map_err(io_err)?;
    let cb_width_exp = br.read_u8().map_err(io_err)?;
    let cb_height_exp = br.read_u8().map_err(io_err)?;
    let cb_style = br.read_u8().map_err(io_err)?;
    let transform_byte = br.read_u8().map_err(io_err)?;

    let transform = TransformType::from_byte(transform_byte);
    let block_coding = match cb_style & 0xc0 {
        0 => BlockCoding::Part1,
        0x40 if cfg!(feature = "htj2k") && cb_style & !0x48 == 0 => BlockCoding::Ht,
        0xc0 if cfg!(feature = "htj2k") && cb_style & 0x05 == 0 => BlockCoding::Mixed,
        _ => {
            return Err(CodecError::Unsupported(format!(
                "code-block style flags not supported (cb_style = 0x{cb_style:02X})"
            )))
        }
    };
    if decomp_levels > 32 {
        return Err(CodecError::InvalidData(format!(
            "decomposition levels {decomp_levels} exceed 32"
        )));
    }
    // Code-block exponent legality (stored value is exp − 2; exp in 2..=10).
    if cb_width_exp > 8 || cb_height_exp > 8 || cb_width_exp + cb_height_exp > 8 {
        return Err(CodecError::InvalidData(format!(
            "illegal code-block exponents (stored {cb_width_exp},{cb_height_exp})"
        )));
    }

    let explicit = scod & CODING_STYLE_PRECINCTS_USER != 0;
    let count = if explicit {
        usize::from(decomp_levels) + 1
    } else {
        0
    };
    if br.position() + count != end {
        return Err(CodecError::InvalidData(
            "wrong COD precinct table length".into(),
        ));
    }
    let mut precinct_sizes = Vec::with_capacity(count);
    for r in 0..count {
        let byte = br.read_u8().map_err(io_err)?;
        if r > 0 && (byte & 15 == 0 || byte >> 4 == 0) {
            return Err(CodecError::InvalidData(
                "zero detail precinct exponent".into(),
            ));
        }
        precinct_sizes.push(byte);
    }
    let cod = CodMarker {
        scod,
        progression,
        num_layers,
        mct,
        decomp_levels,
        cb_width_exp,
        cb_height_exp,
        block_coding,
        cb_style: crate::CodeBlockStyle::from_bits(cb_style),
        transform,
        precinct_sizes,
    };
    seek_to(br, end)?;
    Ok(cod)
}

fn read_qcd(br: &mut ByteReader) -> Result<QcdMarker, CodecError> {
    let length = br.read_u16().map_err(io_err)?;
    let end = seg_content_end(br, length)?;
    read_quantization(br, end)
}

mod nlt;

impl Overrides {
    fn is_empty(&self) -> bool {
        self.kernels.is_empty()
            && self.nlt.is_empty()
            && self.roi.is_empty()
            && self.coding.is_empty()
            && self.quantization.is_empty()
    }

    fn read(
        &mut self,
        br: &mut ByteReader,
        marker: u16,
        channels: usize,
    ) -> Result<(), CodecError> {
        let length = br.read_u16().map_err(io_err)?;
        let end = seg_content_end(br, length)?;
        let c = if channels > 256 {
            usize::from(br.read_u16()?)
        } else {
            usize::from(br.read_u8()?)
        };
        if c >= channels {
            return Err(CodecError::InvalidData(
                "invalid component override index".into(),
            ));
        }
        if marker == MARKER_RGN {
            if length != 5 + u16::from(channels > 256) || self.roi.contains_key(&c) {
                return Err(CodecError::InvalidData("invalid or duplicate RGN".into()));
            }
            if br.read_u8()? != 0 {
                return Err(CodecError::Unsupported("unknown RGN style".into()));
            }
            self.roi.insert(c, br.read_u8()?);
        } else if marker == MARKER_COC {
            let flags = br.read_u8().map_err(io_err)?;
            if flags & !CODING_STYLE_PRECINCTS_USER != 0 || self.coding.contains_key(&c) {
                return Err(CodecError::InvalidData("invalid or duplicate COC".into()));
            }
            // COC carries only component fields. Progression, layers, SOP/EPH
            // and the color transform are taken from the effective COD.
            let style = read_coding_style(br, end, flags, ProgressionOrder::Lrcp, 1, 0)?;
            self.coding.insert(c, style);
        } else {
            if self.quantization.contains_key(&c) {
                return Err(CodecError::InvalidData("duplicate QCC".into()));
            }
            self.quantization.insert(c, read_quantization(br, end)?);
        }
        Ok(())
    }
}

fn read_quantization(br: &mut ByteReader, end: usize) -> Result<QcdMarker, CodecError> {
    let sqcd_byte = br.read_u8().map_err(io_err)?;
    let guard_bits = (sqcd_byte >> 5) & 0x07;
    let q_style = sqcd_byte & 0x1F;
    let remaining = end
        .checked_sub(br.position())
        .ok_or_else(|| CodecError::InvalidData("short QCD".into()))?;
    let bands = match q_style {
        0 => remaining,
        1 if remaining == 2 => 1,
        1 => {
            return Err(CodecError::InvalidData(
                "scalar derived QCD requires exactly one step".into(),
            ))
        }
        2 if remaining % 2 == 0 => remaining / 2,
        2 => return Err(CodecError::InvalidData("incomplete QCD step".into())),
        _ => {
            return Err(CodecError::Unsupported(format!(
                "unsupported QCD style {q_style}"
            )))
        }
    };
    if !(1..=97).contains(&bands) {
        return Err(CodecError::InvalidData(
            "invalid quantization band count".into(),
        ));
    }
    let mut step_sizes = Vec::with_capacity(bands);
    let mut mantissas = Vec::new();
    for _ in 0..bands {
        if q_style == 0 {
            step_sizes.push((br.read_u8().map_err(io_err)? >> 3) as i16);
        } else {
            let step = br.read_u16().map_err(io_err)?;
            step_sizes.push((step >> 11) as i16);
            mantissas.push(step & 0x7ff);
        }
    }
    let qcd = QcdMarker {
        sqcd: q_style,
        guard_bits,
        step_sizes,
        mantissas,
    };
    seek_to(br, end)?;
    Ok(qcd)
}

/// Skip a length-delimited marker segment.
fn read_comment(
    br: &mut ByteReader,
    comment_bytes: &mut usize,
    count: usize,
) -> Result<crate::Comment, CodecError> {
    let len = usize::from(br.read_u16()?)
        .checked_sub(4)
        .ok_or_else(|| CodecError::InvalidData("short COM marker".into()))?;
    let registration = br.read_u16()?;
    let payload = br.read_bytes(len)?;
    *comment_bytes += len;
    if *comment_bytes > 32 * 1024 * 1024 || count >= 65536 {
        return Err(CodecError::Unsupported(
            "JPEG 2000 comment budget exceeded".into(),
        ));
    }
    Ok(match registration {
        0 => crate::Comment::Binary(payload.to_vec()),
        1 => crate::Comment::Text(payload.iter().copied().map(char::from).collect()),
        _ => {
            return Err(CodecError::Unsupported(format!(
                "COM registration {registration}"
            )))
        }
    })
}

fn skip_segment(br: &mut ByteReader) -> Result<(), CodecError> {
    let length = br.read_u16().map_err(io_err)?;
    let content = (length as usize)
        .checked_sub(2)
        .ok_or_else(|| CodecError::InvalidData("marker segment length < 2".into()))?;
    br.skip(content).map_err(io_err)
}

/// Read the encoder's single-tile TLM without parsing the packet payload.
#[cfg(any(feature = "encode", test))]
pub(crate) fn single_tile_lengths(data: &[u8]) -> Result<Vec<usize>, CodecError> {
    let mut br = ByteReader::new(data);
    br.skip(2)?; // SOC
    let mut table = TileLengths::default();
    loop {
        match br.read_u16()? {
            MARKER_SOT => break,
            MARKER_TLM => table.read(&mut br)?,
            _ => skip_segment(&mut br)?,
        }
    }
    if !table.valid() {
        return Err(CodecError::InvalidData(
            "missing or invalid profile TLM".into(),
        ));
    }
    table
        .entries()
        .map(|(tile, length)| {
            if tile != 0 || length < 14 {
                return Err(CodecError::InvalidData(
                    "unexpected profile tile-part".into(),
                ));
            }
            Ok(length)
        })
        .collect()
}

pub(crate) mod atk;
mod jp2;
// T.800 A.7.1. Retain borrowed entries until the marker indices and
// field widths are known to describe a complete, ordered table.
#[derive(Default)]
struct TileLengths<'a> {
    segments: BTreeMap<u8, (usize, std::slice::ChunksExact<'a, u8>)>,
    malformed: bool,
}

impl<'a> TileLengths<'a> {
    fn read(&mut self, br: &mut ByteReader<'a>) -> Result<(), CodecError> {
        let n = br.read_u16()?;
        if n < 4 {
            return Err(CodecError::InvalidData("short TLM".into()));
        }
        let index = br.read_u8()?;
        let flags = br.read_u8()?;
        let entries = br.read_bytes(usize::from(n - 4))?;
        let width = usize::from(flags >> 4 & 3);
        let stride = width + if flags & 0x40 == 0 { 2 } else { 4 };
        self.malformed |= flags & 0x8f != 0
            || width == 3
            || entries.is_empty()
            || entries.len() % stride != 0
            || self
                .segments
                .insert(index, (width, entries.chunks_exact(stride)))
                .is_some();
        Ok(())
    }

    fn valid(&self) -> bool {
        !self.malformed
            && !self.segments.is_empty()
            && self
                .segments
                .keys()
                .enumerate()
                .all(|(i, &k)| i == usize::from(k))
    }

    fn entries(self) -> impl Iterator<Item = (usize, usize)> + 'a {
        self.segments
            .into_values()
            .flat_map(|(width, entries)| entries.map(move |entry| entry.split_at(width)))
            .enumerate()
            .map(|(i, (index, length))| {
                let value =
                    |bytes: &[u8]| bytes.iter().fold(0usize, |n, &v| (n << 8) | usize::from(v));
                (
                    if index.is_empty() { i } else { value(index) },
                    value(length),
                )
            })
    }
}

mod jpip;
mod packet_index;
mod parallel;
mod partial;
pub use packet_index::{packet_index, PacketInfo};
pub use parallel::decode_planar64_parallel;
pub use partial::{
    decode_partial_components64, decode_partial_planar64, decode_partial_tile64,
    decode_partial_tile_components64, decode_partial_window64, decode_partial_window_components64,
};
mod samples;
pub use samples::Precision;
pub mod strided;
pub use jpip::{
    decode_jpp_components64, decode_jpp_planar64, decode_jpp_planar64_with_order,
    decode_jpp_window64, decode_jpp_window_components64, decode_jpt_components64,
    decode_jpt_planar64, decode_jpt_window64, decode_jpt_window_components64, decode_window64,
    reassemble_jpt, reassemble_jpt_with_order, JpipEnd, JpipStream,
};
mod mct;
#[cfg(feature = "htj2k")]
pub use jp2::{decode_jph_hdr, HdrImage};
#[cfg(any(feature = "encode", test))]
pub use jp2::{
    encode_jp2_planar, encode_jp2_planar32, encode_jp2_planar64, encode_jp2_with_layout,
    encode_jp2_with_layout32, encode_jp2_with_layout64, encode_jpx, encode_jpx_legacy_timing,
    encode_tpix, externalize_jpx, externalize_jpx_selected, JpxFragment, JpxFragmentStorage,
    JpxLab, JpxLayer, JpxSource,
};
pub use jp2::{
    index_jp2, jp2_icc_profile, read_jp2_index, tpix_tile_order, visit_jp2_metadata, GridDensity,
    Jp2Association, Jp2Channel, Jp2ColorSpace, Jp2Index, Jp2Layout, Jp2Metadata, Jp2PaletteColumn,
    Jp2Resolution, JpxAnimation, JpxFile, JpxFrame, JpxFrameInfo, JpxInstructionInfo, JpxLayerInfo,
    JpxOrientation, JpxSourceInfo,
};
#[cfg(any(feature = "encode", test))]
pub use mct::{encode_component_planes, encode_component_wavelet};

fn parse_codestream(data: &[u8], channels: usize) -> Result<Parsed<'_>, CodecError> {
    parse_with_metadata(data, channels, None, None)
}

struct MainHeader<'a> {
    data: &'a [u8],
    br: ByteReader<'a>,
    boxed: bool,
    jph: bool,
    siz: SizMarker,
    img_w: u32,
    img_h: u32,
    cod: CodMarker,
    qcd: QcdMarker,
    components: Overrides,
    transform: mct::Header,
    changes: Vec<ProgressionChange>,
    registration: Option<&'a [u8]>,
    cap: Option<u16>,
    table: TileLengths<'a>,
    plm: Option<crate::plt::Main>,
    ppm: Segments<'a>,
    sot_marker_off: usize,
}

fn parse_main<'a>(
    data: &'a [u8],
    channels: usize,
    mut comments: Option<&mut Vec<crate::Comment>>,
    collect_lengths: bool,
) -> Result<MainHeader<'a>, CodecError> {
    let mut comment_bytes = 0usize;
    let boxed = data.starts_with(jp2::SIGNATURE);
    let file = jp2::split(data)?;
    let data = file.stream;
    let mut br = ByteReader::new(data);

    if br.read_u16().map_err(io_err)? != MARKER_SOC {
        return Err(CodecError::InvalidData("missing SOC marker".into()));
    }

    if br.read_u16()? != MARKER_SIZ {
        return Err(CodecError::InvalidData("missing SIZ marker".into()));
    }
    let (siz, img_w, img_h) = read_siz(&mut br, channels)?;
    if file.jph {
        jp2::Header::validate_jph(
            file.header.unwrap_or_default(),
            img_w,
            img_h,
            &siz.components,
        )?;
    }
    let extended = siz.rsiz & 0x8100 == 0x8100;
    let mut transform = mct::Header::default();
    let channels = siz.components.len();
    let mut cod: Option<CodMarker> = None;
    let mut qcd: Option<QcdMarker> = None;
    let mut components = Overrides::default();
    let mut changes = Vec::new();
    let mut ppm = Segments::default();
    let mut cap = None;
    let mut cpf = false;
    let mut registration = None;
    let mut table = TileLengths::default();
    let mut plm = None;

    // Main header up to (but not consuming past) the first SOT.
    let sot_marker_off = loop {
        let marker_off = br.position();
        let marker = br.read_u16().map_err(io_err)?;
        match marker {
            MARKER_CAP if cap.is_none() && cfg!(feature = "htj2k") => {
                if br.read_u16()? != 8 || br.read_u32()? != 0x0002_0000 {
                    return Err(CodecError::Unsupported("HTJ2K capabilities".into()));
                }
                let flags = br.read_u16()?;
                if flags >> 14 == 1 {
                    return Err(CodecError::Unsupported(
                        "reserved HTJ2K capabilities".into(),
                    ));
                }
                cap = Some(flags);
            }
            // T.814 A.6. CPF describes the corresponding Part 1
            // profile for transcoding and does not change reconstruction.
            MARKER_CPF if cap.is_some() && !cpf && cod.is_none() && qcd.is_none() => {
                let length = br.read_u16()?;
                if length < 4
                    || length % 2 != 0
                    || br.read_bytes(usize::from(length - 2))?.ends_with(&[0, 0])
                {
                    return Err(CodecError::InvalidData("invalid CPF marker".into()));
                }
                cpf = true;
            }
            MARKER_COD if cod.is_none() => cod = Some(read_cod(&mut br)?),
            MARKER_QCD if qcd.is_none() => qcd = Some(read_qcd(&mut br)?),
            0xff74 | 0xff75 | 0xff77 | 0xff78 if extended => transform.read(marker, &mut br)?,
            0xff79 => components.read_atk(&mut br, siz.rsiz)?,
            MARKER_NLT => components.read_nlt(&mut br, &siz)?,
            MARKER_COC | MARKER_QCC | MARKER_RGN => components.read(&mut br, marker, channels)?,
            MARKER_SOT => break marker_off,
            MARKER_POC if changes.is_empty() => read_poc(&mut br, channels, &mut changes)?,
            MARKER_PPM => ppm.read(&mut br, marker)?,
            // Reserved delimiter markers carry no length or payload.
            0xff30..=0xff3f => continue,
            MARKER_PLM => {
                let start = br.position();
                skip_segment(&mut br)?;
                if collect_lengths {
                    plm.get_or_insert_with(crate::plt::Main::default)
                        .push_segment(&data[start + 2..br.position()]);
                }
            }
            // Informational: skip silently.
            MARKER_TLM => table.read(&mut br)?,
            MARKER_CRG if registration.is_none() => {
                if usize::from(br.read_u16()?) != 2 + 4 * channels {
                    return Err(CodecError::InvalidData(
                        "invalid JPEG 2000 CRG length".into(),
                    ));
                }
                registration = Some(br.read_bytes(4 * channels)?);
            }
            MARKER_COM => {
                let Some(entries) = comments.as_deref_mut() else {
                    skip_segment(&mut br)?;
                    continue;
                };
                entries.push(read_comment(&mut br, &mut comment_bytes, entries.len())?);
            }
            other => {
                return Err(CodecError::InvalidData(format!(
                    "unexpected marker 0x{other:04X} in main header"
                )))
            }
        }
    };

    let cod = cod.ok_or_else(|| CodecError::InvalidData("missing COD marker".into()))?;
    if cap.is_some() != (siz.rsiz & 0x4000 != 0) || (boxed && cap.is_some() != file.jph) {
        return Err(CodecError::Unsupported(
            "inconsistent HTJ2K signaling".into(),
        ));
    }
    if channels < 3 && cod.mct == 1 {
        return Err(CodecError::Unsupported(
            "MCT requires three components".into(),
        ));
    }
    let qcd = qcd.ok_or_else(|| CodecError::InvalidData("missing QCD marker".into()))?;

    Ok(MainHeader {
        data,
        br,
        boxed,
        jph: file.jph,
        siz,
        img_w,
        img_h,
        cod,
        qcd,
        components,
        transform,
        changes,
        registration,
        cap,
        table,
        plm,
        ppm,
        sot_marker_off,
    })
}

fn parse_with_metadata<'a>(
    input: &'a [u8],
    requested: usize,
    comments: Option<&mut Vec<crate::Comment>>,
    index: Option<&mut Vec<TilePartInfo>>,
) -> Result<Parsed<'a>, CodecError> {
    parse_parts(input, requested, comments, index, None, None, false)
}

fn parse_parts<'a>(
    input: &'a [u8],
    requested: usize,
    comments: Option<&mut Vec<crate::Comment>>,
    mut index: Option<&mut Vec<TilePartInfo>>,
    mut tile_comments: Option<&mut Vec<TilePartComment>>,
    prefix: Option<(Rect, u8)>,
    collect_lengths: bool,
) -> Result<Parsed<'a>, CodecError> {
    let MainHeader {
        data,
        mut br,
        boxed,
        jph,
        siz,
        img_w,
        img_h,
        cod,
        qcd,
        components,
        mut transform,
        changes,
        registration,
        cap,
        table,
        plm,
        ppm,
        sot_marker_off,
    } = parse_main(input, requested, comments, collect_lengths)?;
    // parse_main borrows the first contiguous codestream from the input.
    let base = data.as_ptr() as usize - input.as_ptr() as usize;
    let channels = siz.components.len();
    let extended = siz.rsiz & 0x8100 == 0x8100;
    // T.800 A.7.1. Keep informational tables optional, but only count
    // one towards the RPCL requirement if it describes every tile-part.
    let mut plm_parts = Vec::new();
    let mut has_plt = false;
    let mut tlm = table.valid();
    let mut lengths = table.entries();
    let mut ppm = MainHeaders::new(ppm.ordered()?);
    let mut tiles: Vec<_> = tile_grid(&siz)?
        .into_iter()
        .map(|bounds| Tile {
            plt: collect_lengths.then(Box::default),
            jpt_prefix: false,
            pipeline: None,
            cod: None,
            qcd: None,
            components: Overrides::default(),
            changes: Vec::new(),
            bounds,
            bytes: Cow::Borrowed(&[]),
            precincts: None,
            headers: None,
            parts: 0,
            declared: 0,
        })
        .collect();
    let main_transform = if extended {
        transform.kernels = components.kernels.clone();
        Some((transform.outputs(&siz.components)?, Arc::new(transform)))
    } else {
        None
    };
    let mut inherited = BTreeMap::new();
    let mut tile_comment_bytes = 0;
    let mut sot_marker_off = sot_marker_off;
    loop {
        // SOT segment (marker already consumed).
        let lsot = br.read_u16().map_err(io_err)?;
        if lsot != 10 {
            return Err(CodecError::InvalidData(format!("unexpected Lsot {lsot}")));
        }
        let isot = br.read_u16().map_err(io_err)?;
        let tile = tiles
            .get_mut(usize::from(isot))
            .ok_or_else(|| CodecError::InvalidData("tile index outside SIZ grid".into()))?;
        let psot = br.read_u32().map_err(io_err)?;
        let tpsot = br.read_u8().map_err(io_err)?;
        let tnsot = br.read_u8().map_err(io_err)?;
        if u16::from(tpsot) != tile.parts
            || (tnsot != 0 && tile.declared != 0 && tile.declared != tnsot)
        {
            return Err(CodecError::InvalidData(
                "inconsistent tile-part sequence".into(),
            ));
        }
        if tnsot != 0 {
            tile.declared = tnsot;
        }
        // Require SOD, walking any informational markers between SOT and SOD.
        // Accept the legacy (0xFFD3) SOD code as well as the conformant 0xFF93.
        let mut ppt = Segments::default();
        let mut local_transform = None;
        let mut allow_poc = tpsot == 0 || !tile.changes.is_empty();
        let payload_start = loop {
            let marker = br.read_u16().map_err(io_err)?;
            match marker {
                MARKER_SOD | MARKER_SOD_LEGACY => break br.position(),
                0xff30..=0xff3f => continue,
                MARKER_COM => {
                    if let Some(entries) = tile_comments.as_deref_mut() {
                        entries.push(TilePartComment {
                            tile: isot,
                            part: tpsot,
                            comment: read_comment(&mut br, &mut tile_comment_bytes, entries.len())?,
                        });
                    } else {
                        skip_segment(&mut br)?;
                    }
                }
                0xff74 | 0xff75 | 0xff77 if extended && tpsot == 0 => {
                    local_transform
                        .get_or_insert_with(mct::Header::default)
                        .read(marker, &mut br)?;
                }
                MARKER_COD if tpsot == 0 && tile.cod.is_none() => {
                    tile.cod = Some(read_cod(&mut br)?)
                }
                MARKER_QCD if tpsot == 0 && tile.qcd.is_none() => {
                    tile.qcd = Some(read_qcd(&mut br)?)
                }
                0xff79 if tpsot == 0 => tile.components.read_atk(&mut br, siz.rsiz)?,
                MARKER_NLT if tpsot == 0 => tile.components.read_nlt(&mut br, &siz)?,
                MARKER_COC | MARKER_QCC | MARKER_RGN if tpsot == 0 => {
                    tile.components.read(&mut br, marker, channels)?
                }
                MARKER_POC if allow_poc => {
                    read_poc(&mut br, channels, &mut tile.changes)?;
                    allow_poc = false;
                }
                MARKER_PPT if ppm.is_none() => ppt.read(&mut br, marker)?,
                MARKER_PPT => {
                    return Err(CodecError::InvalidData("PPM and PPT cannot coexist".into()))
                }
                MARKER_PLT => {
                    has_plt = true;
                    let start = br.position();
                    skip_segment(&mut br)?;
                    if let Some(plt) = &mut tile.plt {
                        plt.push_segment(&data[start + 2..br.position()]);
                    }
                }
                other => {
                    return Err(CodecError::InvalidData(format!(
                        "expected SOD after SOT, got 0x{other:04X}"
                    )))
                }
            }
        };

        if let (Some((outputs, main)), 0) = (&main_transform, tpsot) {
            let flags = tile.cod.as_ref().unwrap_or(&cod).mct;
            if !tile.components.kernels.is_empty() {
                local_transform
                    .get_or_insert_with(mct::Header::default)
                    .kernels = tile.components.kernels.clone();
            }
            let compile = |header: mct::Header| header.finish(main, channels, outputs.len(), flags);
            tile.pipeline = if let Some(header) = local_transform {
                compile(header)?
            } else {
                // Most tiles share exactly the same main-header definitions.
                let shared = match inherited.entry(flags) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(compile(mct::Header::default())?)
                    }
                };
                shared.clone()
            };
        }

        // Tile-part data bounds (T.800 A.4.2). Psot spans from the SOT marker's
        // first byte to the end of the tile-part data.
        let payload_end = if psot == 0 {
            // Psot == 0 ⇒ data extends to EOC. Require the stream to end with EOC.
            data.len()
                .checked_sub(2)
                .filter(|&e| {
                    e >= payload_start
                        && data[e] == (MARKER_EOC >> 8) as u8
                        && data[e + 1] == MARKER_EOC as u8
                })
                .ok_or_else(|| CodecError::InvalidData("Psot = 0 but no trailing EOC".into()))?
        } else {
            let tile_part_end = (sot_marker_off as u64)
                .checked_add(psot as u64)
                .ok_or_else(|| CodecError::InvalidData("Psot overflow".into()))?;
            if tile_part_end > data.len() as u64 {
                return Err(CodecError::InvalidData("Psot exceeds buffer".into()));
            }
            let end = tile_part_end as usize;
            if end < payload_start {
                return Err(CodecError::InvalidData(
                    "Psot shorter than tile-part header".into(),
                ));
            }
            end
        };
        if tlm {
            tlm = lengths.next() == Some((usize::from(isot), payload_end - sot_marker_off));
        }
        if let Some(entries) = &mut index {
            entries.push(TilePartInfo {
                tile: isot,
                part: tpsot,
                range: base + sot_marker_off..base + payload_end,
                header_end: base + payload_start,
            });
        }
        let part = &data[payload_start..payload_end];
        if plm.is_some() {
            plm_parts.push((isot, part.len()));
        } else if let Some(plt) = &mut tile.plt {
            plt.finish_part(part.len());
        }
        if tile.parts == 0 {
            tile.bytes = Cow::Borrowed(part);
        } else {
            tile.bytes.to_mut().extend_from_slice(part);
        }
        let start = tile.bytes.len() - part.len();
        if let Some(main) = &mut ppm {
            main.take_part(
                tile.headers.get_or_insert_with(Headers::default),
                start..tile.bytes.len(),
            )?;
        } else {
            for bytes in ppt.ordered()? {
                tile.headers.get_or_insert_with(Headers::default).push_ppt(
                    bytes,
                    start,
                    usize::from(tpsot),
                );
            }
        }
        tile.parts += 1;
        seek_to(&mut br, payload_end)?;
        sot_marker_off = br.position();
        match br.read_u16().map_err(io_err)? {
            MARKER_SOT => continue,
            MARKER_EOC if br.remaining() == 0 => break,
            _ => {
                return Err(CodecError::InvalidData(
                    "expected next tile-part or final EOC".into(),
                ))
            }
        }
    }
    // PLM records follow wire order, which can interleave tiles. Never
    // combine conflicting tables or guess which part a missing record describes.
    if let Some(main) = plm {
        let records = main.parts(plm_parts.len()).filter(|_| !has_plt);
        if let Some(records) = records {
            for ((tile, size), record) in plm_parts.into_iter().zip(records) {
                if let Some(lengths) = &mut tiles[usize::from(tile)].plt {
                    lengths.push_main(record);
                    lengths.finish_part(size);
                }
            }
        } else {
            for tile in &mut tiles {
                tile.plt = None;
            }
        }
    }
    if let Some(mut main) = ppm {
        // A prefix may omit trailing tile-parts whose packed headers are
        // already present. Check their record framing before discarding.
        if prefix.is_some() {
            while main.has_record() {
                main.take_part(&mut Headers::default(), 0..0)?;
            }
        }
        main.finish()?;
    }
    for tile in &tiles {
        // Older raw and boxed GDCM RLCP streams store the last zero-based part
        // number in TNsot when splitting one part per resolution.
        let last_index = (boxed || siz.rsiz == 0)
            && cod.progression == ProgressionOrder::Rlcp
            && tile.declared == cod.decomp_levels
            && tile.parts == u16::from(tile.declared) + 1;
        // At a clipped image edge the reference tile can contain no
        // component samples. Such a tile has no packets to transmit.
        if (tile.parts == 0
            && !prefix.is_some_and(|(area, reduce)| {
                tile.bounds
                    .reduced(reduce.into())
                    .intersect(area)
                    .is_empty()
            })
            && siz
                .components
                .iter()
                .any(|info| !tile.bounds.sampled(info.step()).is_empty()))
            || (tile.declared != 0 && tile.parts != u16::from(tile.declared) && !last_index)
        {
            return Err(CodecError::InvalidData(
                "missing or extra tile-parts".into(),
            ));
        }
    }
    // The main COD need not itself select HT. A COC or tile COD can
    // switch coders in a stream with HTDECLARED or MIXED capabilities.
    let declarations = std::iter::once(&cod)
        .chain(components.coding.values())
        .chain(
            tiles
                .iter()
                .flat_map(|tile| tile.cod.iter().chain(tile.components.coding.values())),
        );
    for style in declarations {
        let allowed = match cap.map(|v| v >> 14) {
            None => style.block_coding == BlockCoding::Part1,
            Some(0) => style.block_coding == BlockCoding::Ht,
            Some(2) => style.block_coding != BlockCoding::Mixed,
            Some(3) => true,
            _ => false,
        };
        if !allowed {
            return Err(CodecError::Unsupported(
                "block coding conflicts with CAP".into(),
            ));
        }
    }
    if (extended && cod.mct == 1)
        || (!extended
            && (cod.mct > 1
                || tiles
                    .iter()
                    .any(|t| t.cod.as_ref().is_some_and(|c| c.mct > 1))))
    {
        return Err(CodecError::InvalidData(
            "inconsistent Part 2 MCT signaling".into(),
        ));
    }
    let (infos, coded_infos) = if let Some((outputs, _)) = main_transform {
        if jph {
            return Err(CodecError::Unsupported(
                "combined Part 2 MCT and JPH".into(),
            ));
        }
        (outputs, Some(siz.components))
    } else {
        (siz.components, None)
    };
    if requested != 0 && infos.len() != requested {
        return Err(CodecError::Unsupported(
            "unexpected reconstructed channel count".into(),
        ));
    }
    let (infos, pre_nlt) = match nlt::outputs(&infos, &components, &tiles)? {
        Some(outputs) => (outputs, Some(infos)),
        None => (infos, None),
    };
    Ok(Parsed {
        concealed_blocks: Default::default(),
        incomplete_tiles: Default::default(),
        registration,
        coded_infos,
        pre_nlt,
        high_throughput: cap.is_some(),
        tlm: tlm && lengths.next().is_none(),
        infos,
        cod,
        qcd,
        components,
        changes,
        img_w,
        img_h,
        tiles,
    })
}

// ---------------------------------------------------------------------------
// Public API: decode
// ---------------------------------------------------------------------------

/// Decode a JPEG 2000 codestream into a 16-bit grayscale pixel buffer, using
/// [`LegacyPolicy::Auto`]. See [`decode_with_options`].
pub fn decode(data: &[u8], width: u32, height: u32) -> Result<(Vec<u16>, u32, u32), CodecError> {
    decode_with_options(data, width, height, DecodeOptions::default())
}

/// Decode a JPEG 2000 codestream into a 16-bit grayscale pixel buffer.
///
/// Dimensions are native sample counts derived from SIZ after subsampling. If `width` or
/// `height` is non-zero it is validated against SIZ and a mismatch yields
/// [`CodecError::DimensionMismatch`]; passing `0` for either means "trust SIZ".
///
/// Returns `(pixels, width, height)` where `pixels` is a row-major `Vec<u16>`.
/// Signed components are sign-extended to 16-bit two’s-complement words.
/// Cast each sample to `i16` to recover its signed value.
///
/// ## Legacy detection ([`LegacyPolicy::Auto`])
///
/// v1.0.0 / Go "legacy" streams carry the same SOC/SIZ/COD/QCD/SOT markers but
/// their tile payload is `[Xsiz_u16be, Ysiz_u16be, then Xsiz·Ysiz i32be
/// coefficients]`. Their QCD, however, was written with **all-zero SPqcd
/// exponents** — impossible for any conformant 16-bit stream, whose exponents
/// are always `≥ RI = 16`. That anomaly is used as the primary discriminator
/// (checked *before* attempting a packet decode, which is cleaner than
/// failure-then-retry): a stream whose exponents are all zero *and* whose
/// payload matches the legacy layout is decoded via the frozen legacy path.
pub fn decode_with_options(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    decode_gray(data, width, height, opts)
}

/// Decode grayscale to u32. Signed words are sign-extended to 32 bits.
pub fn decode_gray32(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<(Vec<u32>, u32, u32), CodecError> {
    decode_gray(data, width, height, opts)
}

/// Decode grayscale with up to 38 stored bits. Cast signed words to i64.
pub fn decode_gray64(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<(Vec<u64>, u32, u32), CodecError> {
    decode_gray(data, width, height, opts)
}

fn decode_gray<S: Sample>(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<(Vec<S>, u32, u32), CodecError> {
    let parsed = validated_header::<S>(data, width, height, opts, 1)?;
    let plane = decode_image(&parsed, opts)?.components.remove(0);
    Ok((plane.samples, plane.width, plane.height))
}

fn decode_image<S: Sample>(
    parsed: &Parsed,
    opts: DecodeOptions,
) -> Result<PlanarImage<S>, CodecError> {
    let legacy = opts.legacy;
    if legacy == LegacyPolicy::StandardOnly {
        return decode_standard(parsed, opts);
    }
    let (img_w, img_h) = (parsed.img_w, parsed.img_h);
    let payload = parsed.tiles[0].bytes.as_ref();
    let qcd = parsed.tiles[0].quantization(parsed, 0);
    let all_zero_exps = qcd.step_sizes.iter().all(|&e| e == 0);
    let is_legacy_fp = parsed.coded_infos.is_none()
        && !parsed.high_throughput
        && parsed.infos.len() == 1
        && parsed.tiles.len() == 1
        && parsed.tiles[0].parts == 1
        && parsed.tiles[0].headers.is_none()
        && parsed.tiles[0].cod.is_none()
        && parsed.tiles[0].qcd.is_none()
        && parsed.changes.is_empty()
        && parsed.tiles[0].changes.is_empty()
        && parsed.components.is_empty()
        && parsed.tiles[0].components.is_empty()
        && parsed.cod.transform == TransformType::Reversible53
        && parsed.cod.num_layers == 1
        && parsed.infos[0].step() == (1, 1)
        && parsed.infos[0].precision == 16
        && qcd.sqcd == 0
        && !parsed.infos[0].signed
        && all_zero_exps
        && legacy_payload_matches(payload, img_w, img_h);

    if legacy == LegacyPolicy::LegacyOnly {
        if !LEGACY_AVAILABLE {
            return Err(CodecError::Unsupported(
                "legacy-decode feature disabled".into(),
            ));
        }
        if !is_legacy_fp {
            return Err(CodecError::InvalidData(
                "LegacyOnly: input is not a legacy raw-DWT stream".into(),
            ));
        }
    }
    if LEGACY_AVAILABLE && is_legacy_fp {
        let bounds = parsed.bounds().reduced(opts.reduce.into());
        let (w, h) = (bounds.width(), bounds.height());
        let mut reduced;
        let tile = if opts.read_skip() == 0 {
            payload
        } else {
            // The old transform stops as soon as either axis reaches one.
            // Its remaining coefficients occupy the top-left rectangle.
            let scale = 1u64 << opts.read_skip();
            if parsed.bounds().x0 != 0
                || parsed.bounds().y0 != 0
                || u64::from(img_w.min(img_h)) <= scale / 2
            {
                return Err(CodecError::Unsupported(
                    "unavailable legacy resolution".into(),
                ));
            }
            reduced = Vec::with_capacity(4 + w as usize * h as usize * 4);
            reduced.extend_from_slice(&(w as u16).to_be_bytes());
            reduced.extend_from_slice(&(h as u16).to_be_bytes());
            let kept = parsed.bounds().reduced(opts.read_skip().into());
            // Retain the low-pass rectangle at the requested read depth.
            // The frozen inverse transform expects a full output-sized grid.
            reduced.resize(4 + w as usize * h as usize * 4, 0);
            let row_bytes = kept.width() as usize * 4;
            for (src, dst) in payload[4..]
                .chunks_exact(img_w as usize * 4)
                .zip(reduced[4..].chunks_exact_mut(w as usize * 4))
                .take(kept.height() as usize)
            {
                dst[..row_bytes].copy_from_slice(&src[..row_bytes]);
            }
            &reduced
        };
        let samples = decode_legacy(tile, w, h, parsed.cod.decomp_levels - opts.reduce)?;
        return Ok(parsed.image(bounds, vec![samples.into_iter().map(S::from).collect()]));
    }
    decode_standard(parsed, opts)
}

fn validated_header<S: Sample>(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
    channels: usize,
) -> Result<Parsed<'_>, CodecError> {
    validate_parsed::<S>(
        parse_parts(
            data,
            channels,
            None,
            None,
            None,
            None,
            opts.conceal_packet_errors,
        )?,
        width,
        height,
        opts,
        channels,
    )
}

fn validate_parsed<S: Sample>(
    parsed: Parsed<'_>,
    width: u32,
    height: u32,
    opts: DecodeOptions,
    channels: usize,
) -> Result<Parsed<'_>, CodecError> {
    if opts.high_throughput != parsed.high_throughput {
        return Err(CodecError::Unsupported(
            "unexpected JPEG 2000 block coding".into(),
        ));
    }
    if let Some((w, h, count)) = opts.expected_layout {
        let sampled = opts.allow_subsampled_chroma
            && matches!(parsed.infos.as_slice(), [y, cb, cr]
                if y.step() == (1, 1) && cb.step() == cr.step());
        if parsed.infos.len() != count
            || parsed.infos.iter().enumerate().any(|(c, info)| {
                let plane = parsed.bounds().sampled(info.step());
                (c == 0 || !sampled) && (plane.width(), plane.height()) != (w, h)
            })
        {
            return Err(CodecError::InvalidData(
                "unexpected JPEG 2000 component layout".into(),
            ));
        }
    }
    for info in &parsed.infos {
        S::check(info.precision)?;
    }
    let limit = opts
        .max_samples
        .unwrap_or(usize::MAX)
        .min(S::MAX_SAMPLES as usize);
    let count: u64 = parsed
        .infos
        .iter()
        .map(|info| parsed.bounds().sampled(info.step()).area())
        .sum();
    if let Some(coded_infos) = &parsed.coded_infos {
        if (opts.require_reversible
            && parsed
                .tiles
                .iter()
                .any(|t| t.pipeline.as_ref().is_some_and(|p| !p.reversible)))
            || opts.require_color_transform.is_some()
        {
            return Err(CodecError::Unsupported(
                "Part 2 transform incompatible with requested profile".into(),
            ));
        }
        let coded =
            parsed.bounds().sampled(coded_infos[0].step()).area() * coded_infos.len() as u64;
        // Wider coefficient buffers use the same budget as 32-bit output.
        let coded_limit = if coded_infos.iter().any(|info| info.precision > 17) {
            u32::MAX_SAMPLES.min(limit as u64)
        } else {
            limit as u64
        };
        if coded > coded_limit {
            return Err(CodecError::InvalidData(
                "coded sample count exceeds decode limit".into(),
            ));
        }
    }
    if count > limit as u64 {
        return Err(CodecError::InvalidData(
            "native sample count exceeds decode limit".into(),
        ));
    }
    if opts.read_skip() > 32 || opts.read_skip() < opts.reduce {
        return Err(CodecError::Unsupported(
            "unavailable JPEG 2000 resolution".into(),
        ));
    }
    if opts.read_skip() != 0 {
        let output = parsed.bounds().reduced(opts.reduce.into());
        if parsed.coded().iter().enumerate().any(|(c, info)| {
            output.sampled(info.step()).is_empty()
                || parsed
                    .tiles
                    .iter()
                    .any(|tile| tile.coding(&parsed, c).decomp_levels < opts.read_skip())
        }) {
            return Err(CodecError::Unsupported(
                "unavailable JPEG 2000 resolution".into(),
            ));
        }
    }
    if (opts.require_independent_components || opts.forbid_part1_color_transform)
        && parsed.tiles.iter().any(|tile| {
            (opts.require_independent_components && tile.pipeline.is_some())
                || tile.cod.as_ref().unwrap_or(&parsed.cod).mct == 1
        })
    {
        return Err(CodecError::InvalidData(
            "expected independent JPEG 2000 components".into(),
        ));
    }
    if opts.require_reversible {
        for tile in &parsed.tiles {
            for c in 0..parsed.coded().len() {
                if !tile.reversible(&parsed, c)? {
                    return Err(CodecError::Unsupported(
                        "irreversible wavelet in lossless transfer syntax".into(),
                    ));
                }
            }
            if parsed.pre_nlt.is_some()
                && (0..parsed.infos.len()).any(|c| {
                    tile.point(&parsed.components, c)
                        .is_some_and(|n| !n.reversible())
                })
            {
                return Err(CodecError::Unsupported(
                    "irreversible point transform in lossless transfer syntax".into(),
                ));
            }
        }
    }
    let first = &parsed.infos[0];
    if channels == 3 && parsed.infos.iter().any(|i| i.signed || i != first) {
        return Err(CodecError::Unsupported(
            "RGB requires matching unsigned components; use decode_planar for native components"
                .into(),
        ));
    }
    let bounds = parsed.bounds().sampled(first.step());
    let (img_w, img_h) = (bounds.width(), bounds.height());

    // Validate caller dimensions against the authoritative SIZ (0 = wildcard).
    if (width != 0 && width != img_w) || (height != 0 && height != img_h) {
        return Err(CodecError::DimensionMismatch {
            expected: (width as usize) * (height as usize),
            actual: (img_w as usize) * (img_h as usize),
        });
    }

    Ok(parsed)
}

/// Decode unsigned RGB triplets. Raw streams require three matching planes.
/// JP2 headers select sRGB, grayscale or sYCC presentation, including palette
/// lookup and channel ordering. Integer CIELab supports implicit D50 or
/// explicit ranges, offsets and illuminant. Extended e-YCC and CMYK enumerations use
/// OpenJPEG-compatible conversion. CMYK always renders at 8 bits per channel.
/// Other mixed-depth channels are scaled to the
/// widest color channel's precision. Restricted ICC v2/v4 gray and RGB matrix
/// input and display profiles are converted to sRGB. Enable `icc` for lookup tables and method 3
/// RGB or grayscale profiles. Use [`decode_planar`] for native samples.
pub fn decode_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u16; 3]>, CodecError> {
    decode_triplets(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Like [`decode_rgb`], returning 32-bit words.
pub fn decode_rgb32(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u32; 3]>, CodecError> {
    decode_triplets(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Like [`decode_rgb`], returning up to 38 significant bits per channel.
pub fn decode_rgb64(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u64; 3]>, CodecError> {
    decode_triplets(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Decode straight RGBA at the reference-grid dimensions. JP2 channel
/// definitions select opacity and premultiplication. Without definitions,
/// two and four channels imply gray-alpha and RGBA respectively, except
/// that CMYK has four color channels and optional fifth opacity. Inputs
/// without alpha become opaque. Alpha is scaled to the color precision.
/// Use [`decode_planar`] to preserve native samples and channel order.
pub fn decode_rgba(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u16; 4]>, CodecError> {
    decode_quads(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Encode straight, unsigned sRGB and opacity as JP2 (JPH with `high_throughput`) with explicit
/// channel definitions. All four channels use the configured precision and
/// quantization. Use reversible coding for exact opacity.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_rgba(
    pixels: &[[u16; 4]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    jp2::encode_rgba(pixels.iter().copied(), width, height, options, w)
}

/// Like [`decode_rgba`], returning 32-bit words.
pub fn decode_rgba32(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u32; 4]>, CodecError> {
    decode_quads(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Like [`encode_jp2_rgba`], accepting 32-bit words.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_rgba32(
    pixels: &[[u32; 4]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    jp2::encode_rgba(pixels.iter().copied(), width, height, options, w)
}

/// Like [`decode_rgba`], returning 64-bit words.
pub fn decode_rgba64(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Vec<[u64; 4]>, CodecError> {
    decode_quads(data, width, height, opts).map(|(pixels, _, _)| pixels)
}

/// Like [`encode_jp2_rgba`], accepting 64-bit words.
#[cfg(any(feature = "encode", test))]
pub fn encode_jp2_rgba64(
    pixels: &[[u64; 4]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    jp2::encode_rgba(pixels.iter().copied(), width, height, options, w)
}

type Packed<P> = (Vec<P>, u32, u32);

fn decode_quads<S: Sample>(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Packed<[S; 4]>, CodecError> {
    if opts.legacy == LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy RGBA".into()));
    }
    let header = jp2::split(data)?.header;
    jp2::render(data, header, width, height, opts)
}

fn decode_triplets<S: Sample>(
    data: &[u8],
    width: u32,
    height: u32,
    opts: DecodeOptions,
) -> Result<Packed<[S; 3]>, CodecError> {
    if opts.legacy == LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy RGB".into()));
    }
    let header = jp2::split(data)?.header;
    if header.is_some() {
        return jp2::render(data, header, width, height, opts);
    }
    let parsed = validated_header::<S>(data, width, height, opts, 3)?;
    let image = decode_standard(&parsed, opts)?;
    let planes = &image.components;
    let pixels = (0..planes[0].samples.len())
        .map(|i| std::array::from_fn(|c| planes[c].samples[i]))
        .collect();
    Ok((pixels, image.width, image.height))
}

/// Native component samples, in raster order. Signed values use sign-extended
/// two's-complement words. Sampling intervals are measured on the reference grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentPlane<S = u16> {
    pub width: u32,
    pub height: u32,
    pub precision: u8,
    pub signed: bool,
    pub sampling: (u8, u8),
    pub samples: Vec<S>,
}

impl<S> ComponentPlane<S> {
    /// Sample at a zero-based pixel in the reference image, replicating
    /// subsampled values. Pass the decoded [`PlanarImage::origin`].
    /// Returns None before the first grid sample or outside the plane.
    pub fn sample_at(&self, origin: (u32, u32), x: u32, y: u32) -> Option<&S> {
        let axis = |start: u32, offset: u32, step: u8| {
            let step = u32::from(step);
            start
                .checked_add(offset)?
                .checked_div(step)?
                .checked_sub(start.div_ceil(step))
        };
        let sx = axis(origin.0, x, self.sampling.0)?;
        let sy = axis(origin.1, y, self.sampling.1)?;
        if sx >= self.width || sy >= self.height {
            return None;
        }
        let index = (sy as usize)
            .checked_mul(self.width as usize)?
            .checked_add(sx as usize)?;
        self.samples.get(index)
    }
}

/// Image extent in reference-grid units and native planes in SIZ order
/// unless an explicit component selection defines their order.
/// A plane starts at ceil(origin / sampling) on each axis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanarImage<S = u16> {
    pub width: u32,
    pub height: u32,
    pub origin: (u32, u32),
    pub components: Vec<ComponentPlane<S>>,
}

impl<S> PlanarImage<S> {
    fn frame(&self) -> Result<Rect, CodecError> {
        let count = self.components.len();
        if !(1..=16384).contains(&count)
            || self.width == 0
            || self.height == 0
            || u64::from(self.width) * u64::from(self.height) > MAX_IMAGE_AREA
        {
            return Err(CodecError::InvalidData(
                "invalid planar image dimensions or component count".into(),
            ));
        }
        let overflow = || CodecError::InvalidData("invalid reference grid".into());
        Ok(Rect {
            x0: self.origin.0,
            y0: self.origin.1,
            x1: self.origin.0.checked_add(self.width).ok_or_else(overflow)?,
            y1: self
                .origin
                .1
                .checked_add(self.height)
                .ok_or_else(overflow)?,
        })
    }
}

/// Coded image geometry and main-header defaults, before tile overrides,
/// inverse component transforms, or container channel mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImageHeader {
    pub width: u32,
    pub height: u32,
    pub origin: (u32, u32),
    pub tile_origin: (u32, u32),
    /// Nominal tile size before clipping to the image.
    pub tile_width: u32,
    pub tile_height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub components: Vec<ComponentInfo>,
    pub layers: u16,
    pub progression: ProgressionOrder,
    pub high_throughput: bool,
    /// SIZ capability and profile flags (Rsiz).
    pub capabilities: u16,
    /// Default decomposition depth before component or tile overrides.
    pub num_decomp_levels: u8,
    /// Default code-block dimensions in samples.
    pub code_block_size: (usize, usize),
    /// Main-header QCD guard bits, before component or tile overrides.
    pub guard_bits: u8,
}

/// Inspect JPEG 2000 main markers without reading tile headers or packet data.
/// Raw input may end immediately after the first SOT marker (FF90). JP2 and
/// JPH inputs require complete box framing. Success does not imply that the
/// tile data is present or decodable.
pub fn read_header(data: &[u8]) -> Result<ImageHeader, CodecError> {
    let main = parse_main(data, 0, None, false)?;
    let siz = main.siz;
    tile_count(&siz)?;
    Ok(ImageHeader {
        width: main.img_w,
        height: main.img_h,
        origin: (siz.x_osiz, siz.y_osiz),
        tile_origin: (siz.x_tosiz, siz.y_tosiz),
        tile_width: siz.x_tsiz,
        tile_height: siz.y_tsiz,
        tiles_x: siz.num_x_tiles(),
        tiles_y: siz.num_y_tiles(),
        components: siz.components,
        layers: main.cod.num_layers,
        progression: main.cod.progression,
        high_throughput: main.cap.is_some(),
        capabilities: siz.rsiz,
        guard_bits: main.qcd.guard_bits,
        num_decomp_levels: main.cod.decomp_levels,
        code_block_size: (main.cod.code_block_width(), main.cod.code_block_height()),
    })
}

/// Read main-header COM markers in order from a raw codestream, JP2 or JPH.
/// Binary and ISO 8859-1 registrations are supported. Tile comments are
/// excluded. Returns an empty vector when no main-header comments exist.
/// This inspects headers without decoding packets and accepts up to 65,536
/// comments totaling at most 32 MiB of encoded payload.
pub fn comments(data: &[u8]) -> Result<Vec<crate::Comment>, CodecError> {
    let mut result = Vec::new();
    parse_with_metadata(data, 0, Some(&mut result), None)?;
    Ok(result)
}

/// A COM marker from the header of one tile-part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TilePartComment {
    /// Zero-based tile number in the SIZ grid.
    pub tile: u16,
    /// Zero-based part number within the tile.
    pub part: u8,
    /// Binary or Latin-1 content.
    pub comment: crate::Comment,
}

/// Read tile-part COM markers in wire order from raw codestreams, JP2 or JPH.
/// Excludes the main header (see [comments]). Across all tile-parts the
/// limit is 65,536 comments totaling 32 MiB of encoded payload.
/// Packet data is not decoded.
pub fn tile_part_comments(data: &[u8]) -> Result<Vec<TilePartComment>, CodecError> {
    let mut entries = Vec::new();
    parse_parts(data, 0, None, None, Some(&mut entries), None, false)?;
    Ok(entries)
}

/// Read T.800 A.9.1 component registration from a raw codestream, JP2 or JPH.
/// Returns an empty vector when CRG is absent. Each (x, y) offset is in
/// 1/65536 units of that coded component's sampling interval, in SIZ order.
/// Offsets are rendering metadata. Decoding and sample lookup use the
/// original integer grid. This inspects headers without decoding packets.
pub fn component_registration(data: &[u8]) -> Result<Vec<(u16, u16)>, CodecError> {
    let parsed = parse_codestream(data, 0)?;
    Ok(parsed
        .registration
        .unwrap_or_default()
        .chunks_exact(4)
        .map(|v| {
            (
                u16::from_be_bytes([v[0], v[1]]),
                u16::from_be_bytes([v[2], v[3]]),
            )
        })
        .collect())
}

/// Inspect a raw Part 2 Annex J codestream and return its reconstructed
/// component count without decoding packets. Reject other Part 2 extensions.
pub fn part2_component_count(data: &[u8]) -> Result<usize, CodecError> {
    if !data.starts_with(&[0xff, 0x4f, 0xff, 0x51]) || data.get(6..8) != Some(&[0x81, 0]) {
        return Err(CodecError::Unsupported(
            "expected raw JPEG 2000 Annex J codestream".into(),
        ));
    }
    let parsed = parse_codestream(data, 0)?;
    Ok(parsed.infos.len())
}

/// Decode native JPEG 2000 components after inverse wavelet and component
/// transforms. No upsampling, JP2 palette expansion or color management is applied.
pub fn decode_planar(data: &[u8], opts: DecodeOptions) -> Result<PlanarImage, CodecError> {
    let parsed = validated_header::<u16>(data, 0, 0, opts, 0)?;
    decode_image(&parsed, opts)
}

/// Decode one unsigned, full-grid palette index plane without averaging labels.
/// With nonzero [`DecodeOptions::reduce`], reconstruct at full resolution and
/// keep the samples on the requested resolution grid. This still requires the
/// corresponding decomposition levels and full-resolution working memory.
pub fn decode_indices(data: &[u8], mut opts: DecodeOptions) -> Result<PlanarImage, CodecError> {
    let parsed = validated_header::<u16>(data, 0, 0, opts, 1)?;
    if !matches!(parsed.infos.as_slice(), [info] if !info.signed && info.step() == (1, 1)) {
        return Err(CodecError::InvalidData(
            "expected one unsigned palette plane".into(),
        ));
    }
    if opts.read_skip() != opts.reduce {
        return Err(CodecError::Unsupported(
            "palette indices require all detail bands".into(),
        ));
    }
    opts.skip_read_resolutions = None;
    if opts.reduce == 0 {
        return decode_image(&parsed, opts);
    }
    let shift = u32::from(opts.reduce);
    let full = parsed.bounds();
    let reduced = full.reduced(shift);
    opts.reduce = 0;
    let mut samples = decode_image::<u16>(&parsed, opts)?
        .components
        .remove(0)
        .samples;
    // Both endpoints are rounded up in absolute coordinates. Each retained
    // sample is at or after its destination, so compact in place.
    let mut dst = 0;
    for y in reduced.y0..reduced.y1 {
        let row = ((u64::from(y) << shift) - u64::from(full.y0)) * u64::from(full.width());
        for x in reduced.x0..reduced.x1 {
            let col = (u64::from(x) << shift) - u64::from(full.x0);
            samples[dst] = samples[(row + col) as usize];
            dst += 1;
        }
    }
    samples.truncate(dst);
    Ok(parsed.image(reduced, vec![samples]))
}

/// Decode native component planes into sign-extended or unsigned 32-bit words.
pub fn decode_planar32(data: &[u8], opts: DecodeOptions) -> Result<PlanarImage<u32>, CodecError> {
    let parsed = validated_header::<u32>(data, 0, 0, opts, 0)?;
    decode_image(&parsed, opts)
}

/// Decode up to 38 significant bits per native component into 64-bit words.
pub fn decode_planar64(data: &[u8], opts: DecodeOptions) -> Result<PlanarImage<u64>, CodecError> {
    let parsed = validated_header::<u64>(data, 0, 0, opts, 0)?;
    decode_image(&parsed, opts)
}

/// Diagnostics for a single decoding operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodeReport {
    /// Number of entropy-coded blocks replaced by zero coefficients.
    /// Zero does not certify that all encoded samples were intact.
    pub concealed_blocks: usize,
    /// Tiles whose packet decoding stopped early. Unfinished precincts
    /// contribute zero coefficients and are not counted as concealed blocks.
    pub incomplete_tiles: usize,
}

/// Like [decode_planar64], reporting recovery across all tile workers.
/// Enable [DecodeOptions::conceal_block_errors] or [DecodeOptions::conceal_packet_errors]
/// to request the corresponding recovery behavior.
pub fn decode_planar64_with_report(
    data: &[u8],
    opts: DecodeOptions,
) -> Result<(PlanarImage<u64>, DecodeReport), CodecError> {
    let parsed = validated_header::<u64>(data, 0, 0, opts, 0)?;
    let image = decode_image(&parsed, opts)?;
    Ok((
        image,
        DecodeReport {
            concealed_blocks: parsed.concealed_blocks.into_inner(),
            incomplete_tiles: parsed.incomplete_tiles.into_inner(),
        },
    ))
}

/// A tile-part's byte positions in the original input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilePartInfo {
    /// Zero-based tile number in the SIZ grid.
    pub tile: u16,
    /// Zero-based part number within this tile.
    pub part: u8,
    /// Absolute byte range from SOT through the end of the tile-part, excluding EOC.
    pub range: std::ops::Range<usize>,
    /// Absolute offset immediately after SOD. The payload may be empty.
    pub header_end: usize,
}

/// Index tile-parts in wire order in a raw codestream or the first contiguous
/// codestream of a JP2 or JPH file. Offsets include any container prefix.
/// Applies the same header and sample limits as [TileDecoder64::new] without
/// decoding packets. Packed headers in PPM or PPT are outside the payload.
pub fn tile_part_index(data: &[u8], opts: DecodeOptions) -> Result<Vec<TilePartInfo>, CodecError> {
    if opts.legacy == LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy tile indexing".into()));
    }
    let mut index = Vec::new();
    let parsed = parse_with_metadata(data, 0, None, Some(&mut index))?;
    validate_parsed::<u64>(parsed, 0, 0, opts, 0)?;
    Ok(index)
}

/// Parse a complete codestream once and reconstruct individual tiles on demand.
/// Tiles are numbered from zero, left to right then top to bottom, regardless
/// of tile-part order. Source layout and sample limits apply to the full image.
pub struct TileDecoder64<'a> {
    parsed: Parsed<'a>,
    opts: DecodeOptions,
}

impl<'a> TileDecoder64<'a> {
    /// Validate the headers without decoding packet payloads.
    pub fn new(data: &'a [u8], opts: DecodeOptions) -> Result<Self, CodecError> {
        if opts.legacy == LegacyPolicy::LegacyOnly {
            return Err(CodecError::Unsupported("legacy tile decoding".into()));
        }
        Ok(Self {
            parsed: validated_header::<u64>(data, 0, 0, opts, 0)?,
            opts,
        })
    }

    /// Number of tiles in the original SIZ grid.
    pub fn tile_count(&self) -> usize {
        self.parsed.tiles.len()
    }

    /// Guard bits for a coded component after QCD and QCC overrides.
    pub fn guard_bits(&self, index: usize, component: usize) -> Option<u8> {
        self.parsed.coded().get(component)?;
        let tile = self.parsed.tiles.get(index)?;
        Some(tile.quantization(&self.parsed, component).guard_bits)
    }

    /// Effective wavelet depth, block and precinct geometry for a coded
    /// SIZ component, after main and tile COD/COC overrides. Both indices
    /// start at zero. Returns None for either index outside the source grid.
    pub fn component_coding(
        &self,
        index: usize,
        component: usize,
    ) -> Option<crate::ComponentCoding> {
        self.parsed.coded().get(component)?;
        let cod = self
            .parsed
            .tiles
            .get(index)?
            .coding(&self.parsed, component);
        Some(crate::ComponentCoding {
            cb_width_exp: cod.cb_width_exp + 2,
            cb_height_exp: cod.cb_height_exp + 2,
            num_decomp_levels: cod.decomp_levels,
            precinct_exponents: cod
                .precinct_sizes
                .iter()
                .map(|&p| (p & 15, p >> 4))
                .collect(),
        })
    }

    /// Absolute horizontal and vertical ranges clipped to the reduced image.
    /// A thin edge tile may have an empty range after reduction.
    pub fn tile_bounds(
        &self,
        index: usize,
    ) -> Option<(std::ops::Range<u32>, std::ops::Range<u32>)> {
        let bounds = self
            .parsed
            .tiles
            .get(index)?
            .bounds
            .reduced(self.opts.reduce.into());
        Some((bounds.x0..bounds.x1, bounds.y0..bounds.y1))
    }

    /// Reconstruct native planes for one tile, without decoding other tiles.
    /// An index outside the grid or a tile empty after reduction is an error.
    pub fn decode(&self, index: usize) -> Result<PlanarImage<u64>, CodecError> {
        let (tile, bounds) = self.tile(index)?;
        let planes = decode_tile_samples(&self.parsed, tile, self.opts, None, None)?;
        Ok(self.parsed.image(bounds, planes))
    }

    /// Decode selected coded components of one tile in caller order.
    /// As in [decode_components64], no inverse component transform is applied.
    pub fn decode_components(
        &self,
        index: usize,
        components: &[usize],
    ) -> Result<PlanarImage<u64>, CodecError> {
        let (tile, bounds) = self.tile(index)?;
        selected_image(self.parsed.coded(), components, bounds, |selected| {
            decode_tile_samples(&self.parsed, tile, self.opts, None, Some(selected))
        })
    }

    fn tile(&self, index: usize) -> Result<(&Tile<'a>, Rect), CodecError> {
        let tile = self
            .parsed
            .tiles
            .get(index)
            .ok_or_else(|| CodecError::InvalidData("tile index outside SIZ grid".into()))?;
        let bounds = tile.bounds.reduced(self.opts.reduce.into());
        if bounds.is_empty() {
            return Err(CodecError::Unsupported(
                "empty reduced JPEG 2000 tile".into(),
            ));
        }
        Ok((tile, bounds))
    }
}

/// Decode one zero-based tile in raster order. For repeated reads use [TileDecoder64].
pub fn decode_tile64(
    data: &[u8],
    opts: DecodeOptions,
    index: usize,
) -> Result<PlanarImage<u64>, CodecError> {
    TileDecoder64::new(data, opts)?.decode(index)
}

/// Decode one tile with the coded component selection of [decode_components64].
/// For repeated reads use [TileDecoder64::decode_components].
pub fn decode_tile_components64(
    data: &[u8],
    opts: DecodeOptions,
    index: usize,
    components: &[usize],
) -> Result<PlanarImage<u64>, CodecError> {
    TileDecoder64::new(data, opts)?.decode_components(index, components)
}

/// Decode selected coded components in caller order, like OpenJPEG's
/// component selection. Indices are zero-based, distinct and nonempty.
/// Skips inverse component and point transforms, palette and color mapping.
/// Each plane is level-shifted and clipped to its SIZ range. For example,
/// selecting all three RCT planes still returns luma and biased differences.
/// Use [decode_planar64] to reconstruct the original channels instead.
///
/// Layout and sample limits apply to the complete stream. Packet headers
/// are still parsed, but unselected code-block payloads are not decoded.
/// Legacy raw-DWT payloads are unsupported.
pub fn decode_components64(
    data: &[u8],
    opts: DecodeOptions,
    components: &[usize],
) -> Result<PlanarImage<u64>, CodecError> {
    decode_selected(data, opts, components, None)
}

/// Extract coded components as in [decode_components64] within a window.
/// Both half-open ranges are relative to the reduced image origin, as
/// in [decode_window64]. Output planes retain their native sampling.
pub fn decode_window_components64(
    data: &[u8],
    opts: DecodeOptions,
    components: &[usize],
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
) -> Result<PlanarImage<u64>, CodecError> {
    decode_selected(data, opts, components, Some((x, y)))
}

fn decode_selected(
    data: &[u8],
    opts: DecodeOptions,
    components: &[usize],
    window: Option<(std::ops::Range<u32>, std::ops::Range<u32>)>,
) -> Result<PlanarImage<u64>, CodecError> {
    if opts.legacy == LegacyPolicy::LegacyOnly {
        return Err(CodecError::Unsupported("legacy component selection".into()));
    }
    let parsed = validated_header::<u64>(data, 0, 0, opts, 0)?;
    let bounds = jpip::window_bounds(parsed.bounds().reduced(opts.reduce.into()), window)?;
    selected_image(parsed.coded(), components, bounds, |selected| {
        decode_region(&parsed, opts, bounds, Some(selected))
    })
}

fn selected_image(
    infos: &[ComponentInfo],
    components: &[usize],
    bounds: Rect,
    decode: impl FnOnce(&[bool]) -> Result<Vec<Vec<u64>>, CodecError>,
) -> Result<PlanarImage<u64>, CodecError> {
    let invalid =
        || CodecError::InvalidData("expected distinct JPEG 2000 component indices in range".into());
    if components.is_empty() || components.len() > infos.len() {
        return Err(invalid());
    }
    let mut selected = vec![false; infos.len()];
    for &c in components {
        let flag = selected.get_mut(c).ok_or_else(invalid)?;
        if *flag {
            return Err(invalid());
        }
        *flag = true;
    }
    let mut planes = decode(&selected)?;
    Ok(image_from_planes(
        bounds,
        components
            .iter()
            .map(|&c| (&infos[c], std::mem::take(&mut planes[c]))),
    ))
}

impl Parsed<'_> {
    fn coded(&self) -> &[ComponentInfo] {
        self.coded_infos
            .as_deref()
            .unwrap_or_else(|| self.reconstructed())
    }
    fn reconstructed(&self) -> &[ComponentInfo] {
        self.pre_nlt.as_deref().unwrap_or(&self.infos)
    }
    fn bounds(&self) -> Rect {
        let first = self.tiles[0].bounds;
        Rect {
            x0: first.x0,
            y0: first.y0,
            x1: first.x0 + self.img_w,
            y1: first.y0 + self.img_h,
        }
    }

    fn image<S>(&self, bounds: Rect, planes: Vec<Vec<S>>) -> PlanarImage<S> {
        image_from_planes(bounds, self.infos.iter().zip(planes))
    }
}

fn image_from_planes<'a, S>(
    bounds: Rect,
    planes: impl Iterator<Item = (&'a ComponentInfo, Vec<S>)>,
) -> PlanarImage<S> {
    let components = planes
        .map(|(info, samples)| {
            let rect = bounds.sampled(info.step());
            ComponentPlane {
                width: rect.width(),
                height: rect.height(),
                precision: info.precision,
                signed: info.signed,
                sampling: info.step(),
                samples,
            }
        })
        .collect();
    PlanarImage {
        width: bounds.width(),
        height: bounds.height(),
        origin: (bounds.x0, bounds.y0),
        components,
    }
}

fn decode_standard<S: Sample>(
    parsed: &Parsed,
    opts: DecodeOptions,
) -> Result<PlanarImage<S>, CodecError> {
    decode_window(parsed, opts, parsed.bounds().reduced(opts.reduce.into()))
}

fn decode_window<S: Sample>(
    parsed: &Parsed,
    opts: DecodeOptions,
    bounds: Rect,
) -> Result<PlanarImage<S>, CodecError> {
    Ok(parsed.image(bounds, decode_region(parsed, opts, bounds, None)?))
}

fn decode_region<S: Sample>(
    parsed: &Parsed,
    opts: DecodeOptions,
    bounds: Rect,
    selected: Option<&[bool]>,
) -> Result<Vec<Vec<S>>, CodecError> {
    let full = bounds == parsed.bounds().reduced(opts.reduce.into());
    if parsed.tiles.len() == 1 && full {
        return decode_tile_samples(parsed, &parsed.tiles[0], opts, None, selected);
    }
    let infos = if selected.is_some() {
        parsed.coded()
    } else {
        &parsed.infos
    };
    let mut planes: Vec<_> = infos
        .iter()
        .enumerate()
        .map(|(c, info)| {
            if selected.is_some_and(|mask| !mask[c]) {
                Vec::new()
            } else {
                vec![S::default(); bounds.sampled(info.step()).area() as usize]
            }
        })
        .collect();
    parallel::ordered(
        parsed.tiles.len(),
        opts.threads.map_or(1, usize::from),
        |index| {
            let tile = &parsed.tiles[index];
            let output = tile.bounds.reduced(opts.reduce.into());
            let overlap = output.intersect(bounds);
            if tile.parts == 0 || (overlap.is_empty() && !full) {
                return Ok(None);
            }
            let decoded = decode_tile_samples(
                parsed,
                tile,
                opts,
                (overlap != output).then_some(overlap),
                selected,
            )?;
            Ok(Some((decoded, output, overlap)))
        },
        |_, result| {
            if let Some((decoded, output, overlap)) = result {
                copy_tile(
                    &mut planes,
                    decoded,
                    infos,
                    selected,
                    bounds,
                    output,
                    overlap,
                );
            }
            Ok(())
        },
    )?;
    Ok(planes)
}

fn copy_tile<S: Sample>(
    planes: &mut [Vec<S>],
    decoded: Vec<Vec<S>>,
    infos: &[ComponentInfo],
    selected: Option<&[bool]>,
    bounds: Rect,
    output: Rect,
    overlap: Rect,
) {
    for (c, ((dst, src), info)) in planes.iter_mut().zip(decoded).zip(infos).enumerate() {
        if selected.is_some_and(|mask| !mask[c]) {
            continue;
        }
        let frame = bounds.sampled(info.step());
        let source = output.sampled(info.step());
        let rect = overlap.sampled(info.step());
        if rect.is_empty() {
            continue;
        }
        let width = rect.width() as usize;
        for y in rect.y0..rect.y1 {
            let from = ((y - source.y0) * source.width() + (rect.x0 - source.x0)) as usize;
            let to = ((y - frame.y0) * frame.width() + (rect.x0 - frame.x0)) as usize;
            dst[to..to + width].copy_from_slice(&src[from..from + width]);
        }
    }
}

// Scalar derived quantization (T.800 E.1) shares the LL mantissa.
// Expand after resolving COC, as the same QCD may serve different depths.
fn quantization_bands(qcd: &QcdMarker, nl: u8) -> Cow<'_, QcdMarker> {
    if qcd.sqcd != 1 {
        return Cow::Borrowed(qcd);
    }
    let mut expanded = qcd.clone();
    for level in 0..nl {
        expanded
            .step_sizes
            .extend([(qcd.step_sizes[0] - i16::from(level)).max(0); 3]);
    }
    expanded
        .mantissas
        .resize(expanded.step_sizes.len(), qcd.mantissas[0]);
    Cow::Owned(expanded)
}

fn scalar_step(q: &QcdMarker, i: usize, precision: u8) -> f32 {
    (1.0 + f32::from(if q.sqcd == 0 { 0 } else { q.mantissas[i] }) / 2048.0)
        * 2.0f32.powi(i32::from(precision) - i32::from(q.step_sizes[i]))
}

fn validate_bands<T: Coefficient>(
    style: &TileStyle,
    qcd: &QcdMarker,
    allow_mismatch: bool,
) -> Result<(), CodecError> {
    let nl = style.cod.decomp_levels;
    let exps = &qcd.step_sizes;
    if !matches!((style.reversible, qcd.sqcd), (true, 0) | (false, 1 | 2))
        && (!allow_mismatch || matches!(style.cod.transform, TransformType::Custom(_)))
    {
        return Err(CodecError::Unsupported(
            "unsupported transform and quantization combination".into(),
        ));
    }
    if qcd.sqcd == 0 && exps.iter().all(|&e| e == 0) {
        return Err(CodecError::InvalidData(
            "all-zero QCD exponents: not a conformant 16-bit stream \
             (a legacy v1.0.0 file needs LegacyPolicy::Auto/LegacyOnly)"
                .into(),
        ));
    }
    // Enough exponents for every band at NL levels (LL + 3·NL detail bands).
    if exps.len() < 3 * nl as usize + 1 {
        return Err(CodecError::InvalidData(format!(
            "QCD has {} exponents, need {} for {nl} levels",
            exps.len(),
            3 * nl as usize + 1
        )));
    }

    let guard = qcd.guard_bits;
    // Scalar coefficients go directly from i64 entropy reconstruction to
    // floating-point samples, even for a narrow output image.
    let limit = if style.reversible {
        T::MAGNITUDE_BITS
    } else {
        i64::MAGNITUDE_BITS
    };

    for &eps in exps.iter().take(3 * nl as usize + 1) {
        let mb = mb_from_epsilon(eps as u8, guard);
        if mb > limit {
            return Err(CodecError::Unsupported(format!(
                "QCD band Mb {mb} exceeds coefficient width"
            )));
        }
    }
    Ok(())
}

fn decode_tile_samples<S: Sample>(
    parsed: &Parsed,
    tile: &Tile,
    opts: DecodeOptions,
    window: Option<Rect>,
    selected: Option<&[bool]>,
) -> Result<Vec<Vec<S>>, CodecError> {
    // Annex J coded components can be wider than the reconstructed words.
    if S::BITS == 16 && parsed.coded().iter().any(|info| info.precision > 17) {
        return decode_tile_coefficients::<S, i64>(parsed, tile, opts, window, selected, None);
    }
    decode_tile_coefficients::<S, S::Coeff>(parsed, tile, opts, window, selected, None)
}

fn decode_tile_coefficients<S: Sample, C: Coefficient>(
    parsed: &Parsed,
    tile: &Tile,
    opts: DecodeOptions,
    window: Option<Rect>,
    selected: Option<&[bool]>,
    mut packets: Option<&mut Vec<PacketInfo>>,
) -> Result<Vec<Vec<S>>, CodecError> {
    let cod = tile.cod.as_ref().unwrap_or(&parsed.cod);
    let styles: Vec<_> = parsed
        .coded()
        .iter()
        .enumerate()
        .map(|(c, info)| {
            Ok(TileStyle {
                cod: tile.coding(parsed, c),
                reversible: tile.reversible(parsed, c)?,
                kernel: match tile.coding(parsed, c).transform {
                    TransformType::Custom(index) => Some(tile.kernel(parsed, index)?),
                    _ => None,
                },
                step: info.step(),
                roi: tile
                    .components
                    .roi
                    .get(&c)
                    .or(parsed.components.roi.get(&c))
                    .copied()
                    .unwrap_or(0),
            })
        })
        .collect::<Result<_, CodecError>>()?;
    if opts.high_throughput && styles.iter().any(|s| s.roi > 37) {
        return Err(CodecError::Unsupported("HT ROI shift above 37".into()));
    }
    let changes = if tile.changes.is_empty() {
        &parsed.changes
    } else {
        &tile.changes
    };
    if opts.require_rpcl
        && (!parsed.tlm
            || cod.progression != ProgressionOrder::Rpcl
            || changes
                .iter()
                .any(|change| change.order != ProgressionOrder::Rpcl)
            || styles
                .iter()
                .any(|s| u64::from(parsed.img_w.min(parsed.img_h)) > 64u64 << s.cod.decomp_levels))
    {
        return Err(CodecError::InvalidData(
            "invalid RPCL thumbnail layout".into(),
        ));
    }
    if opts.require_color_transform.is_some_and(|reversible| {
        cod.mct == 0 || styles.iter().take(3).any(|s| s.reversible != reversible)
    }) {
        return Err(CodecError::InvalidData(
            "component transform mismatch".into(),
        ));
    }
    if cod.mct == 1 && (styles.len() < 3 || styles[..3].iter().any(|s| s.step != styles[0].step)) {
        return Err(CodecError::InvalidData(
            "MCT requires matching sample grids".into(),
        ));
    }
    let bands: Vec<_> = styles
        .iter()
        .enumerate()
        .map(|(c, style)| quantization_bands(tile.quantization(parsed, c), style.cod.decomp_levels))
        .collect();
    for (style, qcd) in styles.iter().zip(&bands) {
        validate_bands::<C>(
            style,
            qcd,
            opts.openjpeg_quantization && !opts.require_reversible,
        )?;
    }
    let index = |c: usize, kind, level| qcd_band_index(kind, level, styles[c].cod.decomp_levels);
    let mut planes = decode_subbands::<C>(
        crate::tile::TilePackets {
            selected,
            jpt_prefix: tile.jpt_prefix,
            reduce: opts.reduce,
            read_skip: opts.read_skip(),
            incomplete_tiles: opts
                .conceal_packet_errors
                .then_some(&parsed.incomplete_tiles),
            concealed_blocks: opts
                .conceal_block_errors
                .then_some(&parsed.concealed_blocks),
            max_layers: opts.max_layers,
            bitstream: tile.bytes.as_ref(),
            precincts: tile.precincts.as_ref(),
            window,
            plt: tile.plt.as_deref(),
            packed: tile.headers.as_ref().map(Headers::cursor),
            changes,
        },
        tile.bounds,
        cod,
        &styles,
        |c, kind, level| {
            let q = &bands[c];
            mb_from_epsilon(q.step_sizes[index(c, kind, level)] as u8, q.guard_bits)
        },
        |c, kind, level| {
            let i = index(c, kind, level);
            let q = &bands[c];
            // The built-in 9/7 lifting routine folds the high-pass gain
            // into synthesis. Annex H uses K and 1/K directly.
            let gain = if matches!(styles[c].cod.transform, TransformType::Custom(_)) {
                gain_log2(kind)
            } else {
                0
            };
            scalar_step(q, i, parsed.coded()[c].precision + gain)
        },
        packets.as_deref_mut(),
    )?;
    if packets.is_some() {
        return Ok(Vec::new());
    }
    for (c, (plane, style)) in planes.iter_mut().zip(styles).enumerate() {
        if selected.is_some_and(|mask| !mask[c]) {
            continue;
        }
        let rect = tile.bounds.reduced(opts.reduce.into()).sampled(style.step);
        if rect.is_empty() {
            continue;
        }
        if let Some(kernel) = style.kernel {
            kernel.spatial(plane, rect, style.cod.decomp_levels - opts.reduce, true)?;
            continue;
        }
        match plane {
            Plane::Integer(buf) => {
                crate::dwt::transform_53(buf, rect, style.cod.decomp_levels - opts.reduce, true)
            }
            Plane::Float(buf) => {
                crate::dwt::inverse_97(buf, rect, style.cod.decomp_levels - opts.reduce)
            }
        }
    }
    if selected.is_none() {
        if let Some(pipeline) = &tile.pipeline {
            return pipeline.inverse::<S, C>(
                &planes,
                parsed.reconstructed(),
                tile,
                &parsed.components,
            );
        }
        if cod.mct == 1 {
            match planes.as_mut_slice() {
                [Plane::Integer(y), Plane::Integer(cb), Plane::Integer(cr), ..] => {
                    crate::rct::inverse_rct_in_place(y, cb, cr)
                }
                [Plane::Float(y), Plane::Float(cb), Plane::Float(cr), ..] => {
                    for i in 0..y.len() {
                        let (l, u, v) = (y[i], cb[i], cr[i]);
                        y[i] = v.mul_add(1.402, l);
                        cb[i] = v.mul_add(-0.714_14, u.mul_add(-0.344_13, l));
                        cr[i] = u.mul_add(1.772, l);
                    }
                }
                _ => {
                    return Err(CodecError::InvalidData(
                        "MCT requires three matching transforms".into(),
                    ))
                }
            }
        }
    }
    let infos = if selected.is_some() {
        parsed.coded()
    } else {
        parsed.reconstructed()
    };
    Ok(planes
        .into_iter()
        .zip(infos)
        .enumerate()
        .map(|(c, (plane, info))| {
            let half = 1i64 << (info.precision - 1);
            let shift = if info.signed { 0 } else { half };
            if let Some(nlt) = tile
                .point(&parsed.components, c)
                .filter(|_| selected.is_none())
            {
                let inverse = |v: f64| S::word(nlt.inverse(v + shift as f64, info));
                return match plane {
                    Plane::Integer(buf) => buf
                        .into_iter()
                        .map(|v| inverse(Into::<i64>::into(v) as f64))
                        .collect(),
                    Plane::Float(buf) => buf.into_iter().map(|v| inverse(f64::from(v))).collect(),
                };
            }
            let sample = |v: i64| S::word(v.clamp(-half, half - 1) + shift);
            match plane {
                Plane::Integer(buf) => buf.into_iter().map(|v| sample(v.into())).collect(),
                Plane::Float(buf) => buf.into_iter().map(|v| sample(round_sample(v))).collect(),
            }
        })
        .collect())
}

fn round_sample(v: f32) -> i64 {
    v.round_ties_even() as i64
}

/// Does `payload` match the legacy tile layout `[w_u16be, h_u16be, w·h i32be]`?
fn legacy_payload_matches(payload: &[u8], w: u32, h: u32) -> bool {
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return false;
    }
    let wh = match (w as usize).checked_mul(h as usize) {
        Some(v) => v,
        None => return false,
    };
    let expected = match wh.checked_mul(4).and_then(|v| v.checked_add(4)) {
        Some(v) => v,
        None => return false,
    };
    payload.len() == expected
        && payload[0] == (w >> 8) as u8
        && payload[1] == w as u8
        && payload[2] == (h >> 8) as u8
        && payload[3] == h as u8
}

#[cfg(feature = "legacy-decode")]
fn decode_legacy(payload: &[u8], w: u32, h: u32, nl: u8) -> Result<Vec<u16>, CodecError> {
    let td = crate::legacy::TileDecoder::new(nl as usize);
    let (dw, dh, coeffs) = td.decode_tile(payload)?;
    if dw != w as usize || dh != h as usize {
        return Err(CodecError::DimensionMismatch {
            expected: (w as usize) * (h as usize),
            actual: dw * dh,
        });
    }
    // Legacy files stored the raw (un-shifted) pixel DWT, so no DC un-shift.
    Ok(coeffs
        .iter()
        .map(|&v| v.clamp(0, u16::MAX as i32) as u16)
        .collect())
}

#[cfg(not(feature = "legacy-decode"))]
fn decode_legacy(_payload: &[u8], _w: u32, _h: u32, _nl: u8) -> Result<Vec<u16>, CodecError> {
    Err(CodecError::Unsupported(
        "legacy-decode feature disabled".into(),
    ))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counted_layers_charge_packed_headers_up_front() {
        use crate::PacketHeaders::*;
        for headers in [Inline, Main, TilePart] {
            for sop in [false, true] {
                let opts = Jpeg2kOptions {
                    tile_width: 8,
                    num_decomp_levels: 0,
                    packet_headers: headers,
                    tile_parts: crate::TileParts::Layer,
                    preview_layers: vec![4, 2],
                    sop,
                    eph: true,
                    plt: true,
                    tlm: true,
                    ..Default::default()
                };
                // Both tiles have a single empty packet in each layer.
                let pixels = [32768; 16 * 8];
                let mut bytes = Vec::new();
                let counts =
                    encode_counted(pixels.iter().map(|&v| [v]), 16, 8, &opts, &mut bytes).unwrap();
                let mut normal = Vec::new();
                encode(&pixels, 16, 8, &opts, &mut normal).unwrap();
                assert_eq!(bytes, normal);
                let per_layer = 2 * (6 * usize::from(sop) + 3 * usize::from(headers == Inline));
                let n = bytes.len();
                assert_eq!(counts, [n - 2 * per_layer, n - per_layer, n]);
            }
        }
    }

    #[test]
    fn tile_length_table_counts_packet_length_markers() {
        use crate::PacketHeaders::*;
        let pixels = make_test_pixels(39, 25, |x, y| (x * 19 + y * 113) as u16);
        for packet_headers in [Inline, Main, TilePart] {
            for tlm in [false, true] {
                let opts = Jpeg2kOptions {
                    tile_width: 16,
                    tile_height: 16,
                    num_decomp_levels: 2,
                    packet_headers,
                    preview_layers: vec![3],
                    plt: true,
                    tlm,
                    ..Default::default()
                };
                let mut bytes = Vec::new();
                encode(&pixels, 39, 25, &opts, &mut bytes).unwrap();
                let parsed = parse_codestream(&bytes, 1).unwrap();
                assert_eq!(parsed.tiles.len(), 6);
                assert_eq!(parsed.tlm, tlm);
                assert_eq!(decode(&bytes, 39, 25).unwrap().0, pixels);
            }
        }
    }

    #[test]
    fn tile_lengths_split_at_marker_limit_with_wide_indices() {
        let entries: Vec<_> = (0..12000u16).map(|i| (i, 70000 + u32::from(i))).collect();
        let mut writer = CodestreamWriter::new();
        writer.write_tlm(&entries).unwrap();
        let bytes = writer.into_bytes();
        let mut reader = ByteReader::new(&bytes);
        let mut table = TileLengths::default();
        for _ in 0..2 {
            assert_eq!(reader.read_u16().unwrap(), MARKER_TLM);
            table.read(&mut reader).unwrap();
        }
        assert_eq!(reader.remaining(), 0);
        assert!(table.valid());
        assert!(table.entries().eq(entries
            .into_iter()
            .map(|(i, n)| (usize::from(i), n as usize))));
    }

    fn make_test_pixels(width: u32, height: u32, pattern: impl Fn(u32, u32) -> u16) -> Vec<u16> {
        let mut data = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                data.push(pattern(x, y));
            }
        }
        data
    }

    fn enc(pixels: &[u16], w: u32, h: u32, opts: &Jpeg2kOptions) -> Vec<u8> {
        let mut buf = Vec::new();
        encode(pixels, w, h, opts, &mut buf).expect("encode");
        buf
    }

    // -- round-trip matrix --------------------------------------------------

    fn pattern_pixels(kind: usize, w: u32, h: u32) -> Vec<u16> {
        let n = (w * h) as usize;
        match kind {
            0 => vec![40000u16; n], // constant (exercises high half of the range)
            1 => (0..n as u32)
                .map(|i| (((i % w) * 250 + (i / w) * 70) % 65536) as u16)
                .collect(),
            2 => {
                let mut s = 0x9E37_79B9_7F4A_7C15u64 ^ ((w as u64) << 20) ^ (h as u64);
                (0..n)
                    .map(|_| {
                        s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                        (s >> 40) as u16
                    })
                    .collect()
            }
            _ => {
                let mut v = vec![0u16; n];
                if n > 0 {
                    v[0] = 65535;
                    v[n / 2] = 32768;
                    v[n - 1] = 1;
                }
                v
            }
        }
    }

    #[test]
    fn offset_component_lookup_is_bounded() {
        let mut plane = ComponentPlane {
            width: 2,
            height: 2,
            sampling: (3, 2),
            precision: 8,
            signed: false,
            samples: vec![10u16, 20, 30, 40],
        };
        let origin = (1, 3);
        assert_eq!(plane.sample_at(origin, 1, 1), None);
        assert_eq!(plane.sample_at(origin, 2, 0), None);
        assert_eq!(plane.sample_at(origin, 2, 1), Some(&10));
        assert_eq!(plane.sample_at(origin, 4, 2), Some(&10));
        assert_eq!(plane.sample_at(origin, 5, 3), Some(&40));
        assert_eq!(plane.sample_at(origin, 8, 1), None);
        assert_eq!(plane.sample_at(origin, u32::MAX, 1), None);
        plane.samples.pop();
        assert_eq!(plane.sample_at(origin, 5, 3), None);
        plane.sampling.0 = 0;
        assert_eq!(plane.sample_at(origin, 2, 1), None);
    }

    #[test]
    fn planar_layout_checks_shape_and_component_count() {
        let stream = enc(&[1; 24], 6, 4, &Jpeg2kOptions::default());
        for layout in [(4, 6, 1), (6, 4, 3), (6, 4, 1)] {
            let opts = DecodeOptions {
                expected_layout: Some(layout),
                ..Default::default()
            };
            assert_eq!(decode_planar(&stream, opts).is_ok(), layout == (6, 4, 1));
        }
    }

    #[test]
    fn roundtrip_matrix_auto_and_standard_only() {
        let dims = [1u32, 2, 5, 13, 64, 130, 200];
        let levels = [0u8, 1, 5];
        let cbs = [(2u8, 2u8), (6, 6)];
        for &w in &dims {
            for &h in &dims {
                for &nl in &levels {
                    for &(cbw, cbh) in &cbs {
                        for kind in 0..4 {
                            let pixels = pattern_pixels(kind, w, h);
                            let opts = Jpeg2kOptions {
                                num_decomp_levels: nl,
                                cb_width_exp: cbw,
                                cb_height_exp: cbh,
                                ..Jpeg2kOptions::default()
                            };
                            let buf = enc(&pixels, w, h, &opts);
                            // Auto.
                            let (d, dw, dh) = decode(&buf, w, h).unwrap_or_else(|e| {
                                panic!("Auto decode {w}x{h} nl={nl} cb=({cbw},{cbh}) k{kind}: {e}")
                            });
                            assert_eq!((dw, dh), (w, h));
                            assert_eq!(d, pixels, "Auto {w}x{h} nl={nl} cb=({cbw},{cbh}) k{kind}");
                            // StandardOnly must also decode a conformant stream.
                            let (d2, _, _) = decode_with_options(
                                &buf,
                                w,
                                h,
                                DecodeOptions {
                                    legacy: LegacyPolicy::StandardOnly,
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                            assert_eq!(d2, pixels, "StandardOnly {w}x{h} nl={nl}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn decode_trusts_siz_when_dims_zero() {
        let pixels = make_test_pixels(20, 12, |x, y| (x * 300 + y) as u16);
        let buf = enc(&pixels, 20, 12, &Jpeg2kOptions::default());
        let (d, w, h) = decode(&buf, 0, 0).unwrap();
        assert_eq!((w, h), (20, 12));
        assert_eq!(d, pixels);
    }

    #[test]
    fn codestream_starts_with_soc_and_ends_with_eoc() {
        let pixels = make_test_pixels(8, 8, |_, _| 42);
        let buf = enc(&pixels, 8, 8, &Jpeg2kOptions::default());
        assert_eq!(&buf[..2], &[0xFF, 0x4F]);
        let n = buf.len();
        assert_eq!(&buf[n - 2..], &[0xFF, 0xD9]);
    }

    #[test]
    fn conformant_sod_marker_is_ff93() {
        let pixels = make_test_pixels(8, 8, |_, _| 7);
        let buf = enc(&pixels, 8, 8, &Jpeg2kOptions::default());
        // SOD (0xFF93) must appear (conformant code, not the legacy 0xFFD3).
        assert!(buf.windows(2).any(|w| w == [0xFF, 0x93]));
        assert!(!buf.windows(2).any(|w| w == [0xFF, 0xD3]));
    }

    #[test]
    fn qcd_exponents_are_conformant_nonzero() {
        // εb = 16/17/17/18 for LL/HL/LH/HH → SPqcd bytes 0x80/0x88/0x88/0x90.
        let pixels = make_test_pixels(4, 4, |_, _| 100);
        let opts = Jpeg2kOptions {
            num_decomp_levels: 1,
            ..Jpeg2kOptions::default()
        };
        let buf = enc(&pixels, 4, 4, &opts);
        // Find the QCD marker and inspect its SPqcd bytes.
        let qcd_off = buf.windows(2).position(|w| w == [0xFF, 0x5C]).unwrap();
        // FF5C, Lqcd(2)=0x0007, Sqcd(1)=0x40, then 4 exponents.
        assert_eq!(&buf[qcd_off + 2..qcd_off + 4], &[0x00, 0x07]);
        assert_eq!(buf[qcd_off + 4], 0x40); // guard bits 2, style 0
        assert_eq!(
            &buf[qcd_off + 5..qcd_off + 9],
            &[16 << 3, 17 << 3, 17 << 3, 18 << 3]
        );
    }

    // -- dimension / basic errors ------------------------------------------

    #[test]
    fn decode_dimension_mismatch() {
        let pixels = make_test_pixels(8, 8, |_, _| 100);
        let buf = enc(&pixels, 8, 8, &Jpeg2kOptions::default());
        assert!(matches!(
            decode(&buf, 16, 16),
            Err(CodecError::DimensionMismatch { .. })
        ));
    }

    #[test]
    fn decode_invalid_data() {
        assert!(decode(&[], 8, 8).is_err());
        assert!(decode(&[0x00, 0x00], 8, 8).is_err());
        assert!(decode(&[0xFF, 0x4F], 8, 8).is_err());
    }

    #[test]
    fn encode_multi_tile_options() {
        let pixels = make_test_pixels(8, 8, |_, _| 100);
        let opts = Jpeg2kOptions {
            tile_width: 4,
            tile_height: 4,
            ..Jpeg2kOptions::default()
        };
        let mut buf = Vec::new();
        encode(&pixels, 8, 8, &opts, &mut buf).unwrap();
        assert_eq!(decode(&buf, 8, 8).unwrap().0, pixels);
    }

    #[test]
    fn tiles_are_placed_by_index_and_duplicates_fail() {
        let pixels = make_test_pixels(71, 33, |x, y| (x * 91 + y * 7) as u16);
        let opts = Jpeg2kOptions {
            tile_width: 37,
            ..Default::default()
        };
        let mut buf = Vec::new();
        encode(&pixels, 71, 33, &opts, &mut buf).unwrap();
        let first = buf.windows(2).position(|m| m == [0xff, 0x90]).unwrap();
        let len = u32::from_be_bytes(buf[first + 6..first + 10].try_into().unwrap()) as usize;
        let end = buf.len() - 2;
        buf[first..end].rotate_left(len);
        assert_eq!(decode(&buf, 71, 33).unwrap().0, pixels);
        let decoder = TileDecoder64::new(&buf, DecodeOptions::default()).unwrap();
        assert_eq!(decoder.decode(1).unwrap().origin, (37, 0));
        let left = decoder.decode(0).unwrap();
        assert_eq!(left.origin, (0, 0));
        // Tile 1 now comes first. Corrupt its packet data without changing
        // the tile-part length or any header. Tile 0 must remain readable.
        let mut damaged = buf.clone();
        let body = marker_off(&damaged, 0xff93) + 2;
        damaged[body..end - len].fill(0);
        let decoder = TileDecoder64::new(&damaged, DecodeOptions::default()).unwrap();
        assert!(decoder.decode(1).is_err());
        assert_eq!(decoder.decode(0).unwrap(), left);
        for index in [0u16, 2] {
            buf[first + 4..first + 6].copy_from_slice(&index.to_be_bytes());
            assert!(decode(&buf, 71, 33).is_err());
            assert!(TileDecoder64::new(&buf, DecodeOptions::default()).is_err());
        }
    }

    #[test]
    fn encode_rejects_bad_cb_exp() {
        let pixels = make_test_pixels(8, 8, |_, _| 100);
        for opts in [
            Jpeg2kOptions {
                cb_width_exp: 11,
                ..Jpeg2kOptions::default()
            },
            Jpeg2kOptions {
                cb_width_exp: 8,
                cb_height_exp: 8,
                ..Jpeg2kOptions::default()
            },
        ] {
            let mut buf = Vec::new();
            assert!(encode(&pixels, 8, 8, &opts, &mut buf).is_err());
        }
    }

    // -- support matrix rejection ------------------------------------------

    /// Byte offset of the first occurrence of a 2-byte marker.
    fn marker_off(buf: &[u8], marker: u16) -> usize {
        let hi = (marker >> 8) as u8;
        let lo = marker as u8;
        buf.windows(2)
            .position(|w| w[0] == hi && w[1] == lo)
            .unwrap()
    }

    #[test]
    fn main_header_requires_unique_coding_and_quantization_defaults() {
        let stream = valid_stream();
        for marker in [MARKER_COD, MARKER_QCD] {
            let start = marker_off(&stream, marker);
            let length = u16::from_be_bytes([stream[start + 2], stream[start + 3]]);
            let end = start + 2 + usize::from(length);
            let mut duplicate = stream.clone();
            duplicate.splice(end..end, stream[start..end].iter().copied());
            assert!(decode(&duplicate, 16, 16).is_err(), "marker {marker:04x}");
        }
    }

    #[test]
    fn validate_maxshift_markers() {
        let stream = valid_stream();
        let sot = marker_off(&stream, MARKER_SOT);
        let insert = |marker: &[u8]| {
            let mut data = stream.clone();
            data.splice(sot..sot, marker.iter().copied());
            data
        };
        let rgn = [0xff, 0x5e, 0, 5, 0, 0, 0];
        assert_eq!(
            decode(&insert(&rgn), 16, 16).unwrap(),
            decode(&stream, 16, 16).unwrap()
        );
        assert!(decode(&insert(&rgn.repeat(2)), 16, 16).is_err());
        for (i, v) in [(3, 4), (4, 1), (5, 1), (6, 255)] {
            let mut bad = rgn;
            bad[i] = v;
            assert!(decode(&insert(&bad), 16, 16).is_err());
        }
    }

    #[test]
    fn precision_boundaries_roundtrip() {
        for precision in 1..=16 {
            for signed in [false, true] {
                let opts = Jpeg2kOptions {
                    precision,
                    signed,
                    num_decomp_levels: 2,
                    ..Default::default()
                };
                let half = 1i32 << (precision - 1);
                let min = if signed { -half } else { 0 };
                let max = min + 2 * half - 1;
                let pixels = [min as u16, 0, max as u16, max.min(1) as u16].repeat(64);
                let stream = enc(&pixels, 16, 16, &opts);
                assert_eq!(decode(&stream, 16, 16).unwrap().0, pixels);
                if precision < 16 {
                    assert!(
                        encode(&[(max + 1) as u16; 256], 16, 16, &opts, &mut Vec::new()).is_err()
                    );
                }
            }
        }
    }

    #[test]
    fn rounds_halfway_samples_to_even() {
        assert_eq!(
            [-2.5, -1.5, -0.5, 0.5, 1.5, 2.5].map(round_sample),
            [-2, -2, 0, 0, 2, 2]
        );
    }

    #[test]
    fn scalar_guard_bits_can_exceed_narrow_integer_headroom() {
        let step = crate::QuantizationStep {
            exponent: 31,
            mantissa: 0,
        };
        for quantization in [
            Quantization::ScalarDerived(step),
            Quantization::ScalarExpounded(vec![step]),
        ] {
            let options = Jpeg2kOptions {
                num_decomp_levels: 0,
                guard_bits: Some(7),
                quantization,
                ..Default::default()
            };
            let pixels = [0, 1, 32768, 65535];
            let mut bytes = Vec::new();
            encode(&pixels, 4, 1, &options, &mut bytes).unwrap();
            assert_eq!(read_header(&bytes).unwrap().guard_bits, 7);
            assert_eq!(decode(&bytes, 4, 1).unwrap().0, pixels);
        }
    }

    #[test]
    fn scalar_derived_quantization_expands_one_step_per_band() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        buf[cod + 13] = 0;
        let qcd = marker_off(&buf, MARKER_QCD);
        buf[qcd + 4] = 0x41;
        assert!(parse_codestream(&buf, 1).is_err());
        let len = u16::from_be_bytes([buf[qcd + 2], buf[qcd + 3]]);
        buf.splice(
            qcd + 2..qcd + 2 + usize::from(len),
            [0, 5, 0x41, 0x68, 0x15],
        );
        let parsed = parse_codestream(&buf, 1).unwrap();
        let bands = quantization_bands(&parsed.qcd, parsed.cod.decomp_levels);
        assert_eq!(bands.step_sizes, [13, 13, 13, 13, 12, 12, 12]);
        assert_eq!(bands.mantissas, [21; 7]);
    }

    #[test]
    fn rejects_missing_layer_and_incomplete_quantization_step() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        buf[cod + 7] = 2;
        assert!(decode(&buf, 16, 16).is_err());
        buf[cod + 7] = 1;
        buf[cod + 13] = 0;
        let qcd = marker_off(&buf, MARKER_QCD);
        buf[qcd + 4] |= 2;
        assert!(matches!(
            decode(&buf, 16, 16),
            Err(CodecError::InvalidData(_))
        ));
    }

    fn valid_stream() -> Vec<u8> {
        let pixels = make_test_pixels(16, 16, |x, y| (x * 400 + y * 40) as u16);
        let opts = Jpeg2kOptions {
            num_decomp_levels: 2,
            ..Jpeg2kOptions::default()
        };
        enc(&pixels, 16, 16, &opts)
    }

    fn assert_unsupported(buf: &[u8], ctx: &str) {
        match decode(buf, 16, 16) {
            Err(CodecError::Unsupported(_)) => {}
            other => panic!("{ctx}: expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn reject_17bit_ssiz() {
        let mut buf = valid_stream();
        let siz = marker_off(&buf, MARKER_SIZ);
        // Ssiz is the byte after the 36-byte fixed SIZ body: FF51 + Lsiz(2) +
        // Rsiz(2) + 8×4 dims + Csiz(2) = 2+2+2+32+2 = 40 → Ssiz at siz+40.
        buf[siz + 40] = 16; // precision 17, unsigned
        assert_unsupported(&buf, "17-bit Ssiz");
    }

    #[test]
    fn signed_encode_roundtrips_every_i16_bit_pattern() {
        let pixels: Vec<u16> = (i16::MIN..=i16::MAX).map(|v| v as u16).collect();
        let opts = Jpeg2kOptions {
            signed: true,
            ..Default::default()
        };
        let buf = enc(&pixels, 256, 256, &opts);
        assert_eq!(buf[marker_off(&buf, MARKER_SIZ) + 40], 0x8f);
        assert_eq!(decode(&buf, 256, 256).unwrap().0, pixels);
    }

    #[test]
    fn signed_samples_have_no_level_shift() {
        let pixels = [0, 32767, 32768, 32769, 65535].repeat(64);
        let mut buf = enc(&pixels, 20, 16, &Jpeg2kOptions::default());
        let siz = marker_off(&buf, MARKER_SIZ);
        buf[siz + 40] = 0x8F;
        let (decoded, _, _) = decode(&buf, 20, 16).unwrap();
        assert_eq!(decoded, [0x8000, 0xffff, 0, 1, 0x7fff].repeat(64));
    }

    #[test]
    fn reject_multi_component() {
        let mut buf = valid_stream();
        let siz = marker_off(&buf, MARKER_SIZ);
        // Csiz is the 2-byte field right before Ssiz (siz+38, siz+39).
        buf[siz + 38] = 0x00;
        buf[siz + 39] = 0x03; // Csiz = 3
        assert_unsupported(&buf, "Csiz=3");
    }

    #[test]
    fn reject_missing_tile() {
        let mut buf = valid_stream();
        let siz = marker_off(&buf, MARKER_SIZ);
        // XTsiz is at siz + 2(marker) + 2(Lsiz) + 2(Rsiz) + 16 = siz+22.
        buf[siz + 22] = 0x00;
        buf[siz + 23] = 0x00;
        buf[siz + 24] = 0x00;
        buf[siz + 25] = 0x08; // XTsiz = 8 < Xsiz(16)
        assert!(decode(&buf, 16, 16).is_err());
    }

    #[test]
    fn reject_unknown_progression() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        // SPcod: scod(1) then progression(1). COD = FF52 + Lcod(2) + scod + prog…
        buf[cod + 5] = 5;
        assert!(decode(&buf, 0, 0).is_err());
    }

    #[test]
    fn all_style_previews_reconstruct_the_exact_magnitude_prefix() {
        // Without a wavelet transform, every reconstructed pixel has a
        // known sign and a midpoint determined by the omitted low planes.
        let pixels: Vec<_> = (0..19 * 13u32)
            .map(|i| match i % 19 {
                0..=3 => 0,
                4..=7 => (i % 13) as u16,
                _ => i.wrapping_mul(27183) as u16,
            })
            .collect();
        for bits in 0..64 {
            let opts = Jpeg2kOptions {
                signed: true,
                num_decomp_levels: 0,
                cb_width_exp: 2,
                cb_height_exp: 2,
                preview_layers: (1..=16).rev().collect(),
                code_block_style: crate::CodeBlockStyle::from_bits(bits),
                ..Default::default()
            };
            let stream = enc(&pixels, 19, 13, &opts);
            for count in 1..=17 {
                let decode = DecodeOptions {
                    max_layers: std::num::NonZeroU16::new(count),
                    ..Default::default()
                };
                let (actual, _, _) = decode_with_options(&stream, 19, 13, decode).unwrap();
                let skip = 17 - count;
                for (&word, &out) in pixels.iter().zip(&actual) {
                    let v = i32::from(word as i16);
                    let mag = (v.abs() >> skip) << skip;
                    let midpoint = if mag != 0 && skip != 0 {
                        1 << (skip - 1)
                    } else {
                        0
                    };
                    let expected = (mag + midpoint) * v.signum();
                    assert_eq!(
                        i32::from(out as i16),
                        expected.clamp(-32768, 32767),
                        "bits={bits} skip={skip} input={v}"
                    );
                }
            }
        }
    }

    #[test]
    fn reject_zero_layers() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        // num_layers is the u16 after scod+prog: cod + 4 + 1 + 1 = cod+6.
        buf[cod + 6] = 0x00;
        buf[cod + 7] = 0x00; // layers = 0
        assert_unsupported(&buf, "layers=0");
    }

    #[test]
    fn reject_mct() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        // mct byte: cod + 8 (after scod, prog, layers u16).
        buf[cod + 8] = 1;
        assert_unsupported(&buf, "MCT=1");
    }

    #[test]
    fn reserved_delimiters_have_no_length() {
        let mut buf = valid_stream();
        let expected = decode(&buf, 16, 16).unwrap();
        let sot = marker_off(&buf, MARKER_SOT);
        buf.splice(sot..sot, [0xff, 0x30, 0xff, 0x3f]);
        assert_eq!(decode(&buf, 16, 16).unwrap(), expected);
    }

    #[test]
    fn reject_cb_style() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        // cb_style byte: scod,prog,layers(2),mct,levels,cbw,cbh,cb_style →
        // cod+4 + 1+1+2+1+1+1+1 = cod+12.
        buf[cod + 12] = 0x40;
        assert_unsupported(&buf, "reserved cb_style bit");
    }

    #[test]
    fn reject_transform_97_with_reversible_quantization() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        // transform byte: cod+13.
        buf[cod + 13] = 0; // 9/7 irreversible
        assert_unsupported(&buf, "9/7 transform");
    }

    #[test]
    fn reject_missing_precinct_table() {
        let mut buf = valid_stream();
        let cod = marker_off(&buf, MARKER_COD);
        buf[cod + 4] = 0x01; // scod precinct flag
        assert!(decode(&buf, 0, 0).is_err());
    }

    #[test]
    fn tile_defaults_and_component_overrides_take_precedence() {
        let original = valid_stream();
        let expected = decode(&original, 0, 0).unwrap();
        let cod = marker_off(&original, MARKER_COD);
        let sot = marker_off(&original, MARKER_SOT);
        let defaults = &original[cod..sot];
        let mut components = vec![0xff, 0x53, 0, 9, 0, 0, 0, 4, 4, 0, 1];
        components.extend([0xff, 0x5d, 0, 5, 0, 0x40, 0x80]);
        let assemble = |main: &[u8], tile: &[u8]| {
            let mut out = original[..sot].to_vec();
            out.extend(main);
            out.extend(&original[sot..sot + 12]);
            let offset = out.len() - 6;
            let psot = (original.len() - sot - 2 + tile.len()) as u32;
            out[offset..offset + 4].copy_from_slice(&psot.to_be_bytes());
            out.extend(tile);
            out.extend(&original[sot + 12..]);
            out
        };
        // The main COC/QCC describe zero decompositions. The original
        // packets require two, restored by tile COD/QCD.
        assert!(decode(&assemble(&components, &[]), 0, 0).is_err());
        assert_eq!(
            decode(&assemble(&components, defaults), 0, 0).unwrap(),
            expected
        );
        let mut tile = defaults.to_vec();
        tile.extend(&components);
        assert!(decode(&assemble(&[], &tile), 0, 0).is_err());
        let stream = assemble(&[], &tile);
        assert_eq!(read_header(&stream).unwrap().num_decomp_levels, 2);
        let decoder = TileDecoder64::new(&stream, DecodeOptions::default()).unwrap();
        let coding = decoder.component_coding(0, 0).unwrap();
        assert_eq!(coding.num_decomp_levels, 0);
        assert_eq!((coding.cb_width_exp, coding.cb_height_exp), (6, 6));
        assert!(decoder.component_coding(0, 1).is_none());
        assert!(decoder.component_coding(1, 0).is_none());
        let parsed = parse_codestream(&stream, 1).unwrap();
        assert_eq!(parsed.tiles[0].coding(&parsed, 0).decomp_levels, 0);
        assert_eq!(parsed.tiles[0].quantization(&parsed, 0).step_sizes, [16]);
        for part in [&components[..11], &components[11..]] {
            assert!(parse_codestream(&assemble(&part.repeat(2), &[]), 1).is_err());
            let mut bad = part.to_vec();
            bad[4] = 1;
            assert!(parse_codestream(&assemble(&[], &bad), 1).is_err());
        }
    }

    #[test]
    fn invalid_component_coding_writes_nothing() {
        let mut options = Jpeg2kOptions::default();
        let mut out = Vec::new();
        options.component_coding[1] = Some(options.default_coding());
        assert!(encode(&[0], 1, 1, &options, &mut out).is_err());
        options.component_coding[1].as_mut().unwrap().cb_width_exp = 11;
        assert!(encode_rgb(&[[0; 3]], 1, 1, &options, &mut out).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn reject_truncated_coc_marker() {
        // Inject a COC segment before SOT.
        let buf = valid_stream();
        let sot = marker_off(&buf, MARKER_SOT);
        let mut out = buf[..sot].to_vec();
        out.extend_from_slice(&[0xFF, 0x53, 0x00, 0x03, 0x00]); // COC, Lcoc=3, 1 byte
        out.extend_from_slice(&buf[sot..]);
        assert!(decode(&out, 0, 0).is_err());
    }

    #[test]
    fn reject_qcd_mb_overflow_shift() {
        // Adversarial QCD: εb = 31 (SPqcd byte 0xF8) and guard bits = 7 (Sqcd
        // byte 0xE0) drive a band's Mb to ~37. Unguarded, the tier-1 decoder
        // would shift `1 << p` for p up to 36 — a debug panic / release
        // corruption, and magnitudes past the i32 range. Must be a clean Err
        // (this test runs in debug, where the bad shift would panic).
        let mut buf = valid_stream();
        let qcd = marker_off(&buf, MARKER_QCD);
        buf[qcd + 4] = 0xE0; // Sqcd: guard bits 7, no-quantization style 0
        buf[qcd + 5] = 0xF8; // first SPqcd (LL): εb = 31
        match decode(&buf, 16, 16) {
            Err(CodecError::Unsupported(_)) | Err(CodecError::InvalidData(_)) => {}
            other => panic!("expected clean Err for over-range QCD Mb, got {other:?}"),
        }
    }

    #[test]
    fn default_precinct_boundary() {
        let pixels: Vec<u16> = (0..32769).collect();
        let mut bytes = Vec::new();
        encode(&pixels, 32769, 1, &Default::default(), &mut bytes).unwrap();
        assert!(decode(&bytes, 32769, 1).unwrap().0 == pixels);
    }

    #[test]
    fn reject_missing_tile_parts() {
        let mut buf = valid_stream();
        let sot = marker_off(&buf, MARKER_SOT);
        // TNsot is the last byte of the 12-byte SOT segment: sot+11.
        buf[sot + 11] = 2;
        assert!(matches!(
            decode(&buf, 16, 16),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn reject_trailing_garbage() {
        let mut buf = valid_stream();
        buf.push(0x00);
        assert!(matches!(
            decode(&buf, 16, 16),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn truncation_never_panics() {
        let buf = valid_stream();
        for cut in 0..buf.len() {
            // Must be Ok or Err, never panic.
            let _ = decode(&buf[..cut], 16, 16);
        }
        assert!(decode(&buf, 16, 16).is_ok());
    }
}
