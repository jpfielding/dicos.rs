//! JPEG-LS encoder.
//!
//! Handles SOF55 baseline and SOF57 extended scans over one or more
//! component planes. [`Profile::LegacyGo`] preserves the grayscale
//! bitstream used by the original Go implementation.

use std::io::Write;

use crate::bitstream::BitWriter;
use crate::context::ContextModel;
use crate::error::CodecError;
use crate::scan::Scan;
use crate::{
    EncodeOptions, EntropyCoding, InterleaveMode, Plane, Profile, ScanParameters, ScanSpec,
};

use crate::legacy;

#[path = "incremental.rs"]
mod incremental;
#[path = "planar.rs"]
mod planar;
pub use planar::PlanarEncoder;

// ---------------------------------------------------------------------------
// JPEG-LS markers
// ---------------------------------------------------------------------------

const MARKER_SOI: u16 = 0xFFD8;
const MARKER_EOI: u16 = 0xFFD9;
const MARKER_SOS: u16 = 0xFFDA;
const MARKER_SOF55: u16 = 0xFFF7;
const MARKER_DNL: u16 = 0xffdc;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Encode a 16-bit grayscale image into JPEG-LS lossless format.
///
/// `pixels` is a row-major pixel buffer of length `width * height`.
/// The output is written to `w`. Uses [`EncodeOptions::default`]
/// ([`Profile::T87`], lossless).
pub fn encode(
    pixels: &[u16],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_with_options(pixels, width, height, &EncodeOptions::default(), w)
}

/// Encode a 16-bit grayscale image with explicit [`EncodeOptions`].
pub fn encode_with_options(
    pixels: &[u16],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    if opts.profile == Profile::T87 {
        return encode_image(pixels, width, height, 1, opts, w);
    }
    if opts.uses_extensions() {
        return Err(CodecError::Unsupported("legacy JPEG-LS extensions".into()));
    }
    if opts.point_transform != 0 {
        return Err(CodecError::Unsupported(
            "legacy JPEG-LS point transform".into(),
        ));
    }
    if !opts.scans.is_empty()
        || !opts.scan_parameters.is_empty()
        || !opts.scan_coding.is_empty()
        || !opts.scan_extensions.is_empty()
    {
        return Err(CodecError::Unsupported(
            "legacy JPEG-LS scan configuration".into(),
        ));
    }
    if opts.mapping_tables_at_scan
        || !opts.mapping_tables.is_empty()
        || !opts.external_mapping_selectors.is_empty()
        || !opts.extra_mapping_tables.is_empty()
        || opts.external_mapping_tables
        || !opts.external_mapping_table_ids.is_empty()
    {
        return Err(CodecError::Unsupported(
            "legacy JPEG-LS mapping tables".into(),
        ));
    }
    if opts.defer_height || opts.defer_height_lse {
        return Err(CodecError::Unsupported(
            "legacy JPEG-LS deferred height".into(),
        ));
    }
    if opts.even_destination_size
        || opts.include_version
        || opts.jai_presets
        || opts.spiff.is_some()
        || !opts.metadata.is_empty()
        || !opts.scan_metadata.is_empty()
    {
        return Err(CodecError::Unsupported(
            "legacy JPEG-LS encoding options".into(),
        ));
    }
    if opts.presets.is_some() {
        return Err(CodecError::Unsupported("legacy JPEG-LS presets".into()));
    }
    if opts.color_transform != crate::ColorTransform::None {
        return Err(CodecError::Unsupported("legacy color transform".into()));
    }
    if opts.restart_interval_rows != 0 {
        return Err(CodecError::Unsupported("legacy JPEG-LS restarts".into()));
    }
    if opts.interleave_mode != crate::InterleaveMode::Planar {
        return Err(CodecError::InvalidData(
            "interleave requires multiple components".into(),
        ));
    }
    // Dimensions: JPEG-LS SOF55 stores X/Y as 16-bit, and 0 is illegal.
    if width == 0 || width > 65535 {
        return Err(CodecError::InvalidParameter {
            name: "width",
            value: i64::from(width),
            allowed: "1..=65535",
        });
    }
    if height == 0 || height > 65535 {
        return Err(CodecError::InvalidParameter {
            name: "height",
            value: i64::from(height),
            allowed: "1..=65535",
        });
    }

    let width_usize = width as usize;
    let height_usize = height as usize;
    let expected = width_usize * height_usize;
    if pixels.len() != expected {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: pixels.len(),
        });
    }

    // Precision: explicit override (validated 2..=16) or derived from data.
    let max_pixel = pixels.iter().copied().max().unwrap_or(0);
    let precision = match opts.precision {
        Some(p) => {
            if !(2..=16).contains(&p) {
                return Err(CodecError::InvalidParameter {
                    name: "precision",
                    value: i64::from(p),
                    allowed: "2..=16",
                });
            }
            u32::from(p)
        }
        None => effective_precision(max_pixel),
    };
    let max_val: i32 = (1i32 << precision) - 1;

    if i32::from(max_pixel) > max_val {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(precision as u16),
            allowed: "large enough to hold every sample",
        });
    }

    // NEAR: bounded by min(255, MAXVAL/2) (T.87 C.2.4.1.1).
    let near = i32::from(opts.near);
    let near_max = (max_val / 2).min(255);
    if near > near_max {
        return Err(CodecError::InvalidParameter {
            name: "near",
            value: i64::from(opts.near),
            allowed: "0..=min(255, MAXVAL/2)",
        });
    }

    if near != 0 {
        return Err(CodecError::InvalidParameter {
            name: "near",
            value: i64::from(opts.near),
            allowed: "0 (LegacyGo profile is lossless only)",
        });
    }
    let ids = component_ids(opts, 1)?;
    write_headers(w, precision, height as u16, width as u16, 0, &ids)?;
    legacy::encode_scan(w, pixels, width_usize, height_usize, max_val, 0)?;
    write_marker(w, MARKER_EOI)?;
    w.flush()?;
    Ok(())
}

/// Encode full-resolution components using the selected scan layout.
/// `samples` is component-planar — all of component 0, then
/// component 1, … — of length `width * height * components`. `components == 1`
/// is the grayscale case and produces the same stream as [`encode`]. T.87
/// profile only (the legacy profile is grayscale-only via [`encode`]).
/// A frame has 1 to 255 components. Interleaved scans group 2 to 4
/// components at a time, preserving frame order unless explicit scans are supplied.
pub fn encode_image(
    samples: &[u16],
    width: u32,
    height: u32,
    components: u8,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_sampled_image(
        samples,
        width,
        height,
        &[(1, 1); 255][..usize::from(components)],
        opts,
        w,
    )
}

/// Encode full-resolution strided samples in frame component order.
///
/// The layout and stride follow [`crate::decode_into`]. Padding is ignored,
/// including optional trailing padding. The encoded scan layout is selected
/// independently by `opts`. Packed planar samples are borrowed directly;
/// other layouts are gathered once before encoding.
#[allow(clippy::too_many_arguments)]
pub fn encode_from(
    samples: &[u16],
    width: u32,
    height: u32,
    components: u8,
    stride: usize,
    layout: InterleaveMode,
    opts: &EncodeOptions,
    output: &mut dyn Write,
) -> Result<(), CodecError> {
    let (w, h, n) = (width as usize, height as usize, usize::from(components));
    let area = crate::image_area(w, h)?;
    layout.validate_stride(w, h, n, stride, samples.len())?;
    // The checked strided span contains at least area * n samples.
    let len = area * n;
    if (layout == InterleaveMode::Planar || n == 1) && (stride == w || h * n == 1) {
        return encode_image(&samples[..len], width, height, components, opts, output);
    }
    let packed = gather(samples, (w, h, n), stride, layout, len)?;
    encode_image(&packed, width, height, components, opts, output)
}

/// Like [encode_from] for 2–8 bit samples. Stride counts bytes.
/// The default precision is eight bits. Padding is ignored.
#[allow(clippy::too_many_arguments)]
pub fn encode_from_u8(
    samples: &[u8],
    width: u32,
    height: u32,
    components: u8,
    stride: usize,
    layout: InterleaveMode,
    opts: &EncodeOptions,
    output: &mut dyn Write,
) -> Result<(), CodecError> {
    let bits = opts.precision.unwrap_or(8);
    if !(2..=8).contains(&bits) {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(bits),
            allowed: "2..=8 for byte buffers",
        });
    }
    let (w, h, n) = (width as usize, height as usize, usize::from(components));
    let area = crate::image_area(w, h)?;
    layout.validate_stride(w, h, n, stride, samples.len())?;
    let packed = gather(samples, (w, h, n), stride, layout, area * n)?;
    let explicit;
    let opts = if opts.precision.is_none() {
        explicit = EncodeOptions {
            precision: Some(8),
            ..opts.clone()
        };
        &explicit
    } else {
        opts
    };
    encode_image(&packed, width, height, components, opts, output)
}

fn gather<T: Copy + Into<u16>>(
    samples: &[T],
    (w, h, n): (usize, usize, usize),
    stride: usize,
    layout: InterleaveMode,
    len: usize,
) -> Result<Vec<u16>, CodecError> {
    let mut packed = Vec::new();
    packed
        .try_reserve_exact(len)
        .map_err(|_| CodecError::InvalidData("JPEG-LS input allocation failed".into()))?;
    for c in 0..n {
        for y in 0..h {
            let (start, step) = layout.row(w, h, n, stride, c, y);
            packed.extend((0..w).map(|x| samples[start + x * step].into()));
        }
    }
    Ok(packed)
}

fn component_ids(opts: &EncodeOptions, count: usize) -> Result<Vec<u8>, CodecError> {
    if opts.component_ids.is_empty() {
        return Ok((1..=count as u8).collect());
    }
    let mut seen = [false; 256];
    if opts.component_ids.len() != count
        || opts
            .component_ids
            .iter()
            .any(|&id| std::mem::replace(&mut seen[id as usize], true))
    {
        return Err(CodecError::InvalidData(
            "expected one unique JPEG-LS ID per component".into(),
        ));
    }
    Ok(opts.component_ids.clone())
}

fn default_scans(components: usize, opts: &EncodeOptions) -> Vec<ScanSpec> {
    let mut scans = Vec::new();
    let mut first = 0;
    while first < components {
        // Split five as 3 + 2 to avoid a final single-component scan.
        let n = match (opts.interleave_mode, components - first) {
            (InterleaveMode::Planar, _) => 1,
            (_, 5) => 3,
            (_, remaining) => remaining.min(4),
        };
        scans.push(ScanSpec {
            components: (first..first + n).collect(),
            interleave_mode: opts.interleave_mode,
            near: opts.near,
            point_transform: opts.point_transform,
        });
        first += n;
    }
    scans
}

/// Encode concatenated native planes in frame order. Each pair gives the
/// horizontal and vertical sampling factors (1 through 4) of one component.
/// Plane sizes are rounded up after scaling by each axis's maximum factor.
/// Use planar or line interleave for components with different sampling.
pub fn encode_sampled_image(
    samples: &[u16],
    width: u32,
    height: u32,
    sampling: &[(u8, u8)],
    opts: &EncodeOptions,
    output: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_sampled(samples, width, height, sampling, opts, output, &[])
}

fn encode_sampled(
    samples: &[u16],
    width: u32,
    height: u32,
    sampling: &[(u8, u8)],
    opts: &EncodeOptions,
    output: &mut dyn Write,
    pending: &[Vec<u8>],
) -> Result<(), CodecError> {
    let mut frame = prepare(Some(samples), width, height, sampling, opts)?;
    let components = sampling.len();
    let precision = frame.precision;
    let max_pixel = frame.max_pixel;
    let ids = &frame.ids;
    let planes = &frame.planes;
    let check_reconstruction = frame.check_reconstruction;
    let mut transformed;
    let samples = if let Some(lifting) = &opts.lifting_transform {
        if opts.color_transform != crate::ColorTransform::None {
            return Err(CodecError::InvalidData(
                "conflicting JPEG-LS transforms".into(),
            ));
        }
        let mut maxima = vec![0; components];
        for plan in &frame.scans {
            let scan = &plan.spec;
            let max = &plan.largest_max;
            for &c in &scan.components {
                maxima[c] = *max;
            }
        }
        transformed = samples.to_vec();
        lifting.apply(&mut transformed, planes, ids, &maxima, precision, false)?;
        &transformed
    } else if opts.color_transform == crate::ColorTransform::None {
        samples
    } else {
        transformed = samples.to_vec();
        opts.color_transform
            .apply(&mut transformed, precision, false);
        &transformed
    };
    // MAXVAL bounds the coded residuals, which may differ from the input planes.
    let max_pixel = if opts.lifting_transform.is_some()
        || opts.color_transform != crate::ColorTransform::None
    {
        samples.iter().copied().max().unwrap_or(0)
    } else {
        max_pixel
    };

    for (index, plan) in frame.scans.iter().enumerate() {
        plan.validate_samples(samples, max_pixel, precision, opts, index)?;
    }
    // A short table can cover every input index yet miss a reconstructed
    // index after near-lossless coding or modular inverse lifting.
    let mut staged = Vec::new();
    let w: &mut dyn Write = if check_reconstruction {
        &mut staged
    } else {
        output
    };
    let mut writer = FrameWriter {
        inner: w,
        written: 0,
    };
    let w = &mut writer;

    let mut state = write_header(w, &frame, width, height, sampling, opts)?;
    for (index, plan) in frame.scans.iter().enumerate() {
        write_scan_metadata(
            w,
            opts,
            index,
            pending.get(index).map_or(&[], Vec::as_slice),
        )?;
        state.write(w, samples, plan, opts, index, &mut frame.tables)?;
    }
    if opts.even_destination_size && w.written % 2 != 0 {
        w.write_all(&[0xff])?;
    }
    write_marker(w, MARKER_EOI)?;

    if check_reconstruction {
        let limits = crate::DecodeImageOptions {
            max_decoded_bytes: std::mem::size_of_val(samples),
        };
        // Tables were size-checked at scan start. Verify reconstructed
        // indices against that MAXVAL even for selector-only components.
        crate::decode_indices_with_options(&staged, &limits)?;
        output.write_all(&staged)?;
    }
    output.flush()?;
    Ok(())
}

type Tables<'a> = std::collections::BTreeMap<u8, &'a crate::MappingTable>;
struct Prepared<'a> {
    ids: Vec<u8>,
    planes: Vec<Plane>,
    tables: Tables<'a>,
    scans: Vec<PlanarScan>,
    precision: u32,
    max_pixel: u16,
    check_reconstruction: bool,
}
struct PlanarScan {
    spec: ScanSpec,
    order: Vec<Plane>,
    maximum: i32,
    largest_max: i32,
    rows: usize,
    parameters: ScanParameters,
    method: EntropyCoding,
}
fn extensions(
    opts: &EncodeOptions,
    index: usize,
) -> (u16, &Vec<std::ops::Range<u32>>, &Vec<crate::NearChange>) {
    match opts.scan_extensions.get(index) {
        Some(ext) => (
            ext.fourth_threshold,
            &ext.fixed_length_rows,
            &ext.near_changes,
        ),
        None => (
            opts.fourth_threshold,
            &opts.fixed_length_rows,
            &opts.near_changes,
        ),
    }
}

fn prepare<'a>(
    samples: Option<&[u16]>,
    width: u32,
    height: u32,
    sampling: &[(u8, u8)],
    opts: &'a EncodeOptions,
) -> Result<Prepared<'a>, CodecError> {
    #[cfg(not(feature = "part2"))]
    if opts.uses_extensions() {
        return Err(CodecError::Unsupported(
            "JPEG-LS extensions require the part2 feature".into(),
        ));
    }
    let components = sampling.len();
    if !(1..=255).contains(&components) {
        return Err(CodecError::InvalidParameter {
            name: "components",
            value: components as i64,
            allowed: "1..=255",
        });
    }
    if opts.profile != Profile::T87 {
        return Err(CodecError::Unsupported(
            "encode_image supports only the T87 profile".into(),
        ));
    }
    if opts.defer_height && opts.defer_height_lse {
        return Err(CodecError::InvalidData(
            "choose one deferred height marker".into(),
        ));
    }
    let ids = component_ids(opts, components)?;
    let (wu, hu) = (width as usize, height as usize);
    crate::image_area(wu, hu)?;
    let planes = crate::sampling::layout(wu, hu, sampling, opts.color_transform)?;
    let expected = planes[components - 1].end();
    if let Some(samples) = samples.filter(|s| s.len() != expected) {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: samples.len(),
        });
    }

    let defaults;
    let scans = if opts.scans.is_empty() {
        defaults = default_scans(components, opts);
        &defaults
    } else {
        &opts.scans
    };
    if !opts.scan_parameters.is_empty() && opts.scan_parameters.len() != scans.len() {
        return Err(CodecError::InvalidData(
            "expected one parameter set per JPEG-LS scan".into(),
        ));
    }
    if !opts.scan_coding.is_empty()
        && (opts.scan_coding.len() != scans.len() || opts.arithmetic || opts.extended_golomb)
    {
        return Err(CodecError::InvalidData(
            "expected one JPEG-LS coding method per scan and no frame-wide coding flags".into(),
        ));
    }
    let default_coding = match (opts.arithmetic, opts.extended_golomb) {
        (true, true) => {
            return Err(CodecError::Unsupported(
                "conflicting JPEG-LS entropy modes".into(),
            ))
        }
        (true, false) => EntropyCoding::Arithmetic,
        (false, true) => EntropyCoding::ExtendedGolomb,
        _ => EntropyCoding::Golomb,
    };
    let coding = |index: usize| {
        opts.scan_coding
            .get(index)
            .copied()
            .unwrap_or(default_coding)
    };
    if !opts.scan_extensions.is_empty()
        && (opts.scan_extensions.len() != scans.len()
            || opts.fourth_threshold != 0
            || !opts.fixed_length_rows.is_empty()
            || !opts.near_changes.is_empty())
    {
        return Err(CodecError::InvalidData(
            "expected one JPEG-LS extension set per scan and no corresponding frame-wide settings"
                .into(),
        ));
    }
    let initial_run = |index: usize| {
        opts.scan_extensions
            .get(index)
            .and_then(|ext| ext.initial_near_run)
    };
    let parameters = |index: usize| {
        opts.scan_parameters
            .get(index)
            .copied()
            .unwrap_or(ScanParameters {
                presets: opts.presets.unwrap_or_default(),
                restart_interval_rows: opts.restart_interval_rows.into(),
            })
    };
    let max_pixel = samples
        .unwrap_or_default()
        .iter()
        .copied()
        .max()
        .unwrap_or(0);
    let precision = match opts.precision {
        Some(p) => {
            if !(2..=16).contains(&p) {
                return Err(CodecError::InvalidParameter {
                    name: "precision",
                    value: i64::from(p),
                    allowed: "2..=16",
                });
            }
            u32::from(p)
        }
        None => effective_precision(
            (0..scans.len())
                .map(|i| parameters(i).presets.max_value)
                .chain(
                    opts.near_changes
                        .iter()
                        .chain(
                            opts.scan_extensions
                                .iter()
                                .flat_map(|ext| &ext.near_changes),
                        )
                        .filter_map(|c| c.presets.map(|(p, _)| p.max_value)),
                )
                .chain(opts.lifting_transform.iter().map(|t| t.maximum))
                .fold(max_pixel, u16::max),
        ),
    };
    let hp = opts.color_transform != crate::ColorTransform::None;
    let precision = if hp && opts.precision.is_none() && precision > 8 {
        16
    } else {
        precision
    };
    if let Some((header, _)) = &opts.spiff {
        header.validate(width, height, precision as u8, components)?;
    }
    if (!opts.mapping_tables.is_empty() && opts.mapping_tables.len() != components)
        || (!opts.external_mapping_selectors.is_empty()
            && opts.external_mapping_selectors.len() != components)
    {
        return Err(CodecError::InvalidData(
            "expected one mapping selector per component".into(),
        ));
    }
    if opts.external_mapping_tables && !opts.external_mapping_table_ids.is_empty() {
        return Err(CodecError::InvalidData(
            "choose either all or selected external mapping tables".into(),
        ));
    }
    let selected = |&c: &usize| opts.mapping_tables.get(c)?.as_ref();
    let external =
        |id: u8| opts.external_mapping_tables || opts.external_mapping_table_ids.contains(&id);
    for (c, &id) in opts.external_mapping_selectors.iter().enumerate() {
        if id != 0
            && (selected(&c).is_some()
                || opts.mapping_tables.iter().flatten().any(|t| t.id() == id))
        {
            return Err(CodecError::InvalidData(
                "conflicting external JPEG-LS mapping selector".into(),
            ));
        }
    }
    let mut selector_maxima = std::collections::BTreeMap::new();
    let mut tables = std::collections::BTreeMap::new();
    let mut seen = vec![false; components];
    if opts.scan_metadata.len() > scans.len() {
        return Err(CodecError::InvalidData(
            "metadata targets a missing JPEG-LS scan".into(),
        ));
    }
    let mut orders = Vec::with_capacity(scans.len().min(components));
    let mut check_reconstruction = false;
    for (index, scan) in scans.iter().enumerate() {
        let (fourth_threshold, fixed_length_rows, near_changes) = extensions(opts, index);
        let arithmetic = coding(index) == EntropyCoding::Arithmetic;
        if arithmetic && !fixed_length_rows.is_empty() {
            return Err(CodecError::Unsupported(
                "conflicting JPEG-LS entropy modes".into(),
            ));
        }
        let near = i32::from(scan.near);
        let presets = parameters(index).presets;
        let max_val = presets.validate(precision, near)?;
        if !arithmetic && initial_run(index).is_some_and(|run| i32::from(run) > max_val / 2) {
            return Err(CodecError::InvalidData("invalid JPEG-LS NEARRUN".into()));
        }
        if fourth_threshold != 0
            && (!arithmetic || !(near + 1..=max_val).contains(&i32::from(fourth_threshold)))
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS arithmetic threshold".into(),
            ));
        }
        opts.color_transform
            .validate(components, precision, near, scan.interleave_mode as u8)?;
        let order = scan.planes(&planes, &mut seen)?;
        let rows = if scan.interleave_mode == InterleaveMode::Line {
            order[0].height.div_ceil(usize::from(order[0].sampling.1))
        } else {
            order[0].height
        };
        let mut end = None;
        for range in fixed_length_rows {
            if range.is_empty()
                || range.end as usize > rows
                || end.is_some_and(|prev| range.start <= prev)
            {
                return Err(CodecError::InvalidData(
                    "invalid or adjacent fixed-length MCU ranges".into(),
                ));
            }
            end = Some(range.end);
        }
        if scan.point_transform > 15 {
            return Err(CodecError::InvalidParameter {
                name: "point_transform",
                value: i64::from(scan.point_transform),
                allowed: "0..=15",
            });
        }
        let lifting_max = |c: usize| {
            opts.lifting_transform
                .as_ref()
                .filter(|t| t.steps.iter().any(|s| s.component == ids[c]))
                .map(|t| i32::from(t.maximum))
        };
        if scan.point_transform != 0
            && (opts.color_transform != crate::ColorTransform::None
                || scan
                    .components
                    .iter()
                    .any(|c| lifting_max(*c).is_some() || mapping_selector(opts, *c) != 0))
        {
            return Err(CodecError::InvalidData(
                "cannot combine a point transform with mapping or a color transform in one scan"
                    .into(),
            ));
        }
        let mut previous = None;
        let threshold = opts.scan_visual_threshold(index);
        if threshold.is_some_and(|t| t > 13) {
            return Err(CodecError::InvalidData("invalid visual threshold".into()));
        }
        let visual = threshold.is_some_and(|t| t <= 12);
        if visual && near == 255 {
            return Err(CodecError::InvalidData("visual NEAR exceeds 255".into()));
        }
        let mut active_max = max_val;
        let mut largest_max = max_val;
        for change in near_changes {
            if change.row as usize >= rows || previous.is_some_and(|prev| change.row <= prev) {
                return Err(CodecError::InvalidData("invalid JPEG-LS change row".into()));
            }
            if let Some((preset, t4)) = change.presets {
                active_max = preset.validate(precision, i32::from(change.near))?;
                largest_max = largest_max.max(active_max);
                if t4 != 0 && !(i32::from(change.near) + 1..=active_max).contains(&i32::from(t4)) {
                    return Err(CodecError::InvalidData(
                        "invalid JPEG-LS fourth threshold".into(),
                    ));
                }
            }
            if i32::from(if arithmetic {
                change.near
            } else {
                change.near.max(change.near_run)
            }) > active_max / 2
                || (visual && change.near == 255)
            {
                return Err(CodecError::InvalidData(
                    "invalid JPEG-LS NEAR change".into(),
                ));
            }
            previous = Some(change.row);
        }

        // Keep the first definition of each ID in the header. External
        // selectors must resolve against one fixed set for the entire image.
        for (id, table) in crate::mapping::unique(scan.components.iter().filter_map(selected))? {
            table.validate(max_val)?;
            let first = *tables.entry(id).or_insert(table);
            if external(id) && first != table {
                return Err(CodecError::InvalidData(
                    "conflicting external JPEG-LS mapping table IDs".into(),
                ));
            }
        }
        // T.87 C.2.4.1.3 sizes the table when selected. T.870 D.1.2
        // can later raise MAXVAL, and section 7 maps after inverse lifting.
        for &c in &scan.components {
            let id = mapping_selector(opts, c);
            if id == 0 {
                continue;
            }
            // A fixed external definition must have exactly MAXVAL + 1
            // entries at every use, even when its bytes are unavailable.
            if selected(&c).is_none() && *selector_maxima.entry(id).or_insert(max_val) != max_val {
                return Err(CodecError::InvalidData(
                    "conflicting MAXVAL for external JPEG-LS mapping selector".into(),
                ));
            }
            let restored_max = if hp {
                (1 << precision) - 1
            } else {
                lifting_max(c).unwrap_or(largest_max)
            };
            if restored_max > max_val {
                let plane = planes[c];
                check_reconstruction |= opts.max_near() != 0;
                // Coupled incremental input is validated again after the final scan.
                if samples.is_some_and(|samples| {
                    samples[plane.offset..plane.end()]
                        .iter()
                        .any(|&index| i32::from(index) > max_val)
                }) {
                    return Err(CodecError::InvalidData(
                        "mapping table cannot cover restored JPEG-LS indices".into(),
                    ));
                }
            }
        }
        orders.push(PlanarScan {
            spec: scan.clone(),
            order,
            maximum: max_val,
            largest_max,
            rows,
            parameters: parameters(index),
            method: coding(index),
        });
    }
    if opts
        .external_mapping_table_ids
        .iter()
        .any(|id| !tables.contains_key(id))
    {
        return Err(CodecError::InvalidData(
            "external JPEG-LS mapping table ID is unused".into(),
        ));
    }
    for id in crate::mapping::unique(opts.extra_mapping_tables.iter())?.keys() {
        if tables.contains_key(id) || opts.external_mapping_selectors.contains(id) {
            return Err(CodecError::InvalidData(
                "extra JPEG-LS mapping table ID is selected".into(),
            ));
        }
    }
    if seen.contains(&false) {
        return Err(CodecError::InvalidData("missing scan component".into()));
    }
    if u32::from(max_pixel) >= 1 << precision {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(precision),
            allowed: "large enough to hold every sample",
        });
    }

    if opts.color_transform != crate::ColorTransform::None && !opts.is_lossless() {
        return Err(CodecError::InvalidData(
            "HP transform requires lossless samples".into(),
        ));
    }
    if opts.visual_threshold.is_some_and(|v| v > 13) {
        return Err(CodecError::InvalidData("invalid visual threshold".into()));
    }

    // The scan writer emits a definition whenever it differs from the
    // active table. External tables are active from the beginning.
    if opts.mapping_tables_at_scan {
        tables.retain(|&id, _| external(id));
    }
    Ok(Prepared {
        ids,
        planes,
        tables,
        scans: orders,
        precision,
        max_pixel,
        check_reconstruction,
    })
}
impl PlanarScan {
    fn validate_samples(
        &self,
        samples: &[u16],
        max_pixel: u16,
        precision: u32,
        opts: &EncodeOptions,
        index: usize,
    ) -> Result<(), CodecError> {
        let scan = &self.spec;
        let order = &self.order;
        let max_val = self.maximum;
        let rows = self.rows;
        let (_, _, near_changes) = extensions(opts, index);
        let validate_strip = |start: usize, end: usize, maximum: i32| -> Result<(), CodecError> {
            if i32::from(max_pixel) > maximum
                && order.iter().any(|p| {
                    let step = if scan.interleave_mode == InterleaveMode::Line {
                        usize::from(p.sampling.1)
                    } else {
                        1
                    };
                    let offset = |row: usize| p.offset + (row * step).min(p.height) * p.width;
                    samples[offset(start)..offset(end)]
                        .iter()
                        .any(|v| i32::from(v >> scan.point_transform) > maximum)
                })
            {
                return Err(CodecError::InvalidParameter {
                    name: "MAXVAL",
                    value: i64::from(maximum),
                    allowed: "large enough to hold every transformed sample",
                });
            }
            Ok(())
        };
        let mut start = 0;
        let mut maximum = max_val;
        for change in near_changes {
            if let Some((preset, _)) = change.presets {
                validate_strip(start, change.row as usize, maximum)?;
                start = change.row as usize;
                maximum = preset.validate(precision, i32::from(change.near))?;
            }
        }
        validate_strip(start, rows, maximum)?;

        Ok(())
    }
}
struct ScanState {
    width: u32,
    ids: Vec<u8>,
    height: u32,
    precision: u32,
    extended: bool,
    method: EntropyCoding,
    visual: Option<u8>,
    prediction_from: Option<usize>,
    previous: ScanParameters,
    previous_t4: u16,
}
fn write_header(
    w: &mut dyn Write,
    frame: &Prepared<'_>,
    width: u32,
    height: u32,
    sampling: &[(u8, u8)],
    opts: &EncodeOptions,
) -> Result<ScanState, CodecError> {
    let ids = &frame.ids;
    let precision = frame.precision;
    let tables = &frame.tables;
    let extended = write_frame_header(w, precision as u8, width, height, sampling, ids, opts)?;
    if let Some(lifting) = &opts.lifting_transform {
        lifting.write(w)?;
    }
    let method = frame.scans[0].method;
    if method != EntropyCoding::Golomb {
        w.write_all(&[0xff, 0xf8, 0, 4, 5, method as u8])?;
    }
    let visual = opts.scan_visual_threshold(0);
    if let Some(tq) = visual {
        w.write_all(&[0xff, 0xf8, 0, 4, 7, tq])?;
    }
    let prediction_from = if opts.extended_prediction {
        Some(0)
    } else {
        opts.scan_extensions
            .iter()
            .position(|ext| ext.start_extended_prediction)
    };
    if prediction_from == Some(0) {
        w.write_all(&[0xff, 0xf8, 0, 3, 8])?;
    }
    for table in crate::mapping::unique(opts.extra_mapping_tables.iter())?.values() {
        table.write(w)?;
    }
    for (&id, table) in tables.iter() {
        if !(opts.external_mapping_tables || opts.external_mapping_table_ids.contains(&id)) {
            table.write(w)?;
        }
    }
    if opts.color_transform != crate::ColorTransform::None {
        w.write_all(b"\xff\xe8\x00\x07mrfx")?;
        w.write_all(&[opts.color_transform as u8])?;
    }

    Ok(ScanState {
        ids: ids.clone(),
        width,
        height,
        precision,
        extended,
        method,
        visual,
        prediction_from,
        previous: ScanParameters::default(),
        previous_t4: 0,
    })
}
fn write_scan_metadata(
    w: &mut dyn Write,
    opts: &EncodeOptions,
    index: usize,
    pending: &[u8],
) -> Result<(), CodecError> {
    if let Some(markers) = opts.scan_metadata.get(index) {
        w.write_all(markers)?;
    }
    w.write_all(pending)?;
    Ok(())
}

impl ScanState {
    fn write<'a>(
        &mut self,
        w: &mut dyn Write,
        samples: &[u16],
        plan: &PlanarScan,
        opts: &'a EncodeOptions,
        index: usize,
        tables: &mut Tables<'a>,
    ) -> Result<(), CodecError> {
        let Self {
            ref ids,
            width,
            height,
            precision,
            extended,
            mut method,
            mut visual,
            prediction_from,
            mut previous,
            mut previous_t4,
        } = *self;
        let scan = &plan.spec;
        let order = &plan.order;
        let max_val = plan.maximum;
        let selected = |&c: &usize| opts.mapping_tables.get(c)?.as_ref();
        if plan.method != method {
            method = plan.method;
            w.write_all(&[0xff, 0xf8, 0, 4, 5, method as u8])?;
        }
        let threshold = opts.scan_visual_threshold(index);
        // The previous LSE 7 remains active until replaced. The maximum
        // gradient sum is 12, so 13 restores ordinary quantization.
        if threshold.unwrap_or(13) != visual.unwrap_or(13) {
            w.write_all(&[0xff, 0xf8, 0, 4, 7, threshold.unwrap_or(13)])?;
        }
        visual = threshold;
        if index != 0 && prediction_from == Some(index) {
            w.write_all(&[0xff, 0xf8, 0, 3, 8])?;
        }
        let mut current = plan.parameters;
        let mut ctx = current.presets.context(max_val, i32::from(scan.near));
        // JAI needs concrete values above 12 bits. Compare the emitted
        // parameters so a new NEAR can also replace inherited thresholds.
        if opts.jai_presets && precision > 12 {
            current.presets = crate::PresetParameters {
                max_value: ctx.max_val as u16,
                thresholds: [ctx.t1 as u16, ctx.t2 as u16, ctx.t3 as u16],
                reset: ctx.reset as u16,
            };
        }
        let presets = current.presets;
        let (fourth_threshold, fixed_length_rows, near_changes) = extensions(opts, index);
        let run = opts
            .scan_extensions
            .get(index)
            .and_then(|ext| ext.initial_near_run);
        if let Some(run) = run {
            // T.870 G.1.2.2 resets all gradient thresholds before SOS.
            w.write_all(&[0xff, 0xf8, 0, 9, 6, scan.near, run, 0, 0, 0, 0])?;
            previous.presets.thresholds = [0; 3];
            previous_t4 = 0;
        }
        if fourth_threshold != previous_t4
            || presets != previous.presets
            || (index == 0 && opts.scan_parameters.is_empty() && opts.presets.is_some())
        {
            w.write_all(&preset_marker(presets, fourth_threshold))?;
        }
        if current.restart_interval_rows != previous.restart_interval_rows {
            write_variable_marker(w, 0xffdd, current.restart_interval_rows)?;
        }
        // T.87 C.2.4.1: a replacement takes effect at the next scan.
        for table in scan.components.iter().filter_map(selected) {
            if tables.insert(table.id(), table) != Some(table) {
                table.write(w)?;
            }
        }
        previous = current;
        previous_t4 = fourth_threshold;
        let ilv = scan.interleave_mode as u8;
        write_sos(
            w,
            &scan.components,
            scan.near,
            ilv,
            scan.point_transform,
            |c| mapping_selector(opts, c),
            ids,
        )?;
        ctx.precision = precision;
        ctx.t4 = fourth_threshold;
        ctx.extended = extended;
        ctx.visual_threshold = visual;
        ctx.arithmetic = method == EntropyCoding::Arithmetic;
        ctx.extended_golomb = method == EntropyCoding::ExtendedGolomb;
        ctx.start_scan(run, prediction_from.is_some_and(|start| index >= start))?;
        ctx.fixed_length_rows.clone_from(fixed_length_rows);
        ctx.near_changes.clone_from(near_changes);
        encode_scan(
            w,
            samples,
            order,
            ctx,
            ilv,
            scan.point_transform,
            current.restart_interval_rows,
        )?;
        if index == 0 && opts.defer_height {
            write_variable_marker(w, MARKER_DNL, height)?;
        } else if index == 0 && opts.defer_height_lse {
            write_dimensions(w, width, height)?;
        }

        self.method = method;
        self.visual = visual;
        self.previous = previous;
        self.previous_t4 = previous_t4;
        Ok(())
    }
}
fn write_frame_header(
    w: &mut dyn Write,
    precision: u8,
    width: u32,
    height: u32,
    sampling: &[(u8, u8)],
    ids: &[u8],
    opts: &EncodeOptions,
) -> Result<bool, CodecError> {
    if let Some((_, prefix)) = &opts.spiff {
        w.write_all(prefix)?;
    }
    write_marker(w, MARKER_SOI)?;
    w.write_all(&opts.metadata)?;
    if opts.include_version {
        const VERSION: &[u8] = concat!("pure_jpegls ", env!("CARGO_PKG_VERSION")).as_bytes();
        write_marker(w, 0xfffe)?;
        w.write_all(&((VERSION.len() + 2) as u16).to_be_bytes())?;
        w.write_all(VERSION)?;
    }
    let extended = opts.uses_extensions();
    let frame_height = if opts.defer_height || opts.defer_height_lse {
        0
    } else {
        height
    };
    if opts.defer_height_lse || width > u32::from(u16::MAX) || frame_height > u32::from(u16::MAX) {
        write_sof(w, precision, 0, 0, sampling, ids, extended)?;
        write_dimensions(w, width, frame_height)?;
    } else {
        write_sof(
            w,
            precision,
            frame_height as u16,
            width as u16,
            sampling,
            ids,
            extended,
        )?;
    }
    Ok(extended)
}

// T.87 C.2.4.1.4. Wxy=4, then Ye and Xe in network byte order.
fn write_dimensions(w: &mut dyn Write, width: u32, height: u32) -> Result<(), CodecError> {
    write_marker(w, 0xfff8)?;
    w.write_all(&[0, 12, 4, 4])?;
    w.write_all(&height.to_be_bytes())?;
    w.write_all(&width.to_be_bytes())?;
    Ok(())
}

// T.87 C.2.5–6: DRI and DNL use two to four bytes, most significant first.
fn write_variable_marker(w: &mut dyn Write, marker: u16, value: u32) -> Result<(), CodecError> {
    let size = match value {
        0..=0xffff => 2,
        0x10000..=0xffffff => 3,
        _ => 4,
    };
    write_marker(w, marker)?;
    w.write_all(&[0, size as u8 + 2])?;
    w.write_all(&value.to_be_bytes()[4 - size..])?;
    Ok(())
}

/// Write SOI, SOF55, and SOS headers for a single-component image.
fn write_headers(
    w: &mut dyn Write,
    precision: u32,
    height: u16,
    width: u16,
    near: u8,
    ids: &[u8],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_SOI)?;
    write_sof(w, precision as u8, height, width, &[(1, 1)], ids, false)?;
    write_sos(w, &[0], near, 0, 0, |_| 0, ids)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// T.87 conformant scan (regular + run mode)
// ---------------------------------------------------------------------------

pub(crate) fn preset_marker(presets: crate::PresetParameters, t4: u16) -> Vec<u8> {
    let mut marker = vec![0xff, 0xf8, 0];
    marker.extend(if t4 != 0 { [15, 12] } else { [13, 1] });
    let [t1, t2, t3] = presets.thresholds;
    for value in [presets.max_value, t1, t2, t3]
        .into_iter()
        .chain((t4 != 0).then_some(t4))
        .chain([presets.reset])
    {
        marker.extend(value.to_be_bytes());
    }
    marker
}

fn encode_scan(
    out: &mut dyn Write,
    samples: &[u16],
    planes: &[Plane],
    ctx: ContextModel,
    ilv: u8,
    point_transform: u8,
    restart_rows: u32,
) -> Result<(), CodecError> {
    #[cfg(feature = "part2")]
    if ctx.arithmetic {
        out.write_all(&crate::arithmetic_scan::encode(
            samples,
            planes,
            ctx,
            ilv,
            point_transform,
            restart_rows as usize,
        )?)?;
        return Ok(());
    }
    let mut bw = BitWriter::new(out);
    Scan::Encode(&mut bw, samples, point_transform).process(
        planes,
        ctx,
        ilv,
        restart_rows as usize,
        None,
    )?;
    bw.flush()
}

#[cfg(test)]
pub(crate) fn encode_scan_t87(
    out: &mut dyn Write,
    pixels: &[u16],
    width: usize,
    height: usize,
    ctx: ContextModel,
    restart_rows: u32,
) -> Result<(), CodecError> {
    encode_scan(
        out,
        pixels,
        &[Plane::mono(width, height)],
        ctx,
        0,
        0,
        restart_rows,
    )
}

// ---------------------------------------------------------------------------
// Marker writers
// ---------------------------------------------------------------------------

// Count only bytes accepted for this frame, including partial writes.
struct FrameWriter<'a> {
    inner: &'a mut dyn Write,
    written: u64,
}

impl Write for FrameWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn write_marker(w: &mut dyn Write, marker: u16) -> Result<(), CodecError> {
    w.write_all(&marker.to_be_bytes())?;
    Ok(())
}

fn write_sof(
    w: &mut dyn Write,
    precision: u8,
    height: u16,
    width: u16,
    sampling: &[(u8, u8)],
    ids: &[u8],
    extended: bool,
) -> Result<(), CodecError> {
    let components = sampling.len() as u8;
    write_marker(w, if extended { 0xfff9 } else { MARKER_SOF55 })?;

    // Length: 2 + 1(P) + 2(Y) + 2(X) + 1(Nf) + Nf*3
    let length: u16 = 8 + u16::from(components) * 3;
    w.write_all(&length.to_be_bytes())?;

    w.write_all(&[precision])?;
    w.write_all(&height.to_be_bytes())?;
    w.write_all(&width.to_be_bytes())?;
    w.write_all(&[components])?;

    for (&id, &(h, v)) in ids.iter().zip(sampling) {
        w.write_all(&[id])?;
        w.write_all(&[h << 4 | v])?;
        w.write_all(&[0x00])?; // Tq=0
    }
    Ok(())
}

fn mapping_selector(opts: &EncodeOptions, c: usize) -> u8 {
    opts.mapping_tables
        .get(c)
        .and_then(Option::as_ref)
        .map_or_else(
            || opts.external_mapping_selectors.get(c).copied().unwrap_or(0),
            crate::MappingTable::id,
        )
}

fn write_sos(
    w: &mut dyn Write,
    order: &[usize],
    near: u8,
    ilv: u8,
    point_transform: u8,
    selector: impl Fn(usize) -> u8,
    ids: &[u8],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_SOS)?;
    w.write_all(&(6 + 2 * order.len() as u16).to_be_bytes())?;
    w.write_all(&[order.len() as u8])?;
    for &index in order {
        w.write_all(&[ids[index], selector(index)])?;
    }
    w.write_all(&[near, ilv, point_transform])?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Determine the effective bit depth needed for the maximum pixel value.
///
/// JPEG-LS supports 2..=16 bits per sample.  We always use at least 8.
fn effective_precision(max_pixel: u16) -> u32 {
    if max_pixel == 0 {
        return 8;
    }
    let bits_needed = 16 - max_pixel.leading_zeros(); // ceil(log2(max+1))
    bits_needed.clamp(8, 16)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_precision_8bit() {
        assert_eq!(effective_precision(0), 8);
        assert_eq!(effective_precision(1), 8);
        assert_eq!(effective_precision(255), 8);
    }

    #[test]
    fn effective_precision_more_than_8() {
        assert_eq!(effective_precision(256), 9);
        assert_eq!(effective_precision(1023), 10);
        assert_eq!(effective_precision(4095), 12);
        assert_eq!(effective_precision(65535), 16);
    }

    #[test]
    fn encode_rejects_empty_image() {
        let pixels: Vec<u16> = vec![];
        let mut buf = Vec::new();
        assert!(encode(&pixels, 0, 0, &mut buf).is_err());
    }

    #[test]
    fn encode_produces_soi_and_eoi() {
        let pixels = vec![42u16; 4];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        assert_eq!(buf[0], 0xFF);
        assert_eq!(buf[1], 0xD8);
        let n = buf.len();
        assert_eq!(buf[n - 2], 0xFF);
        assert_eq!(buf[n - 1], 0xD9);
    }

    #[test]
    fn encode_uniform_image() {
        let pixels = vec![0u16; 16];
        let mut buf = Vec::new();
        encode(&pixels, 4, 4, &mut buf).unwrap();
        assert!(!buf.is_empty());
    }

    #[test]
    fn legacy_rejects_oversize_dimension() {
        let pixels = vec![0u16; 4];
        let mut buf = Vec::new();
        assert!(matches!(
            encode_with_options(
                &pixels,
                65536,
                1,
                &EncodeOptions {
                    profile: Profile::LegacyGo,
                    ..Default::default()
                },
                &mut buf
            ),
            Err(CodecError::InvalidParameter { name: "width", .. })
        ));
    }

    #[test]
    fn encode_legacy_rejects_near() {
        let pixels = vec![0u16; 4];
        let mut buf = Vec::new();
        let opts = EncodeOptions {
            near: 1,
            profile: Profile::LegacyGo,
            precision: None,
            ..Default::default()
        };
        assert!(matches!(
            encode_with_options(&pixels, 2, 2, &opts, &mut buf),
            Err(CodecError::InvalidParameter { name: "near", .. })
        ));
    }
}
