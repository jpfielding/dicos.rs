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
    if !opts.mapping_tables.is_empty()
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
    if samples.len() != expected {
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
    let extensions = |index: usize| match opts.scan_extensions.get(index) {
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
    let max_pixel = samples.iter().copied().max().unwrap_or(0);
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
    if !opts.mapping_tables.is_empty() && opts.mapping_tables.len() != components {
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
    let mut tables = std::collections::BTreeMap::new();
    let mut seen = vec![false; components];
    let mut orders = Vec::with_capacity(scans.len());
    let mut check_reconstruction = false;
    for (index, scan) in scans.iter().enumerate() {
        let (fourth_threshold, fixed_length_rows, near_changes) = extensions(index);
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
                    .any(|c| lifting_max(*c).is_some() || selected(c).is_some()))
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
            let Some(table) = selected(&c) else { continue };
            let restored_max = if hp {
                (1 << precision) - 1
            } else {
                lifting_max(c).unwrap_or(largest_max)
            };
            if restored_max > max_val {
                let plane = planes[c];
                check_reconstruction |= opts.max_near() != 0;
                if samples[plane.offset..plane.end()]
                    .iter()
                    .any(|&index| table.entry(index).is_none())
                {
                    return Err(CodecError::InvalidData(
                        "mapping table cannot cover restored JPEG-LS indices".into(),
                    ));
                }
            }
        }
        orders.push((order, max_val, largest_max, rows));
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
    let mut transformed;
    let samples = if let Some(lifting) = &opts.lifting_transform {
        if opts.color_transform != crate::ColorTransform::None {
            return Err(CodecError::InvalidData(
                "conflicting JPEG-LS transforms".into(),
            ));
        }
        let mut maxima = vec![0; components];
        for (scan, (_, _, max, _)) in scans.iter().zip(&orders) {
            for &c in &scan.components {
                maxima[c] = *max;
            }
        }
        transformed = samples.to_vec();
        lifting.apply(&mut transformed, &planes, &ids, &maxima, precision, false)?;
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
    let max_pixel = if opts.lifting_transform.is_some() || hp {
        samples.iter().copied().max().unwrap_or(0)
    } else {
        max_pixel
    };
    for (index, (scan, (order, max_val, _, rows))) in scans.iter().zip(&orders).enumerate() {
        let (_, _, near_changes) = extensions(index);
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
        let mut maximum = *max_val;
        for change in near_changes {
            if let Some((preset, _)) = change.presets {
                validate_strip(start, change.row as usize, maximum)?;
                start = change.row as usize;
                maximum = preset.validate(precision, i32::from(change.near))?;
            }
        }
        validate_strip(start, *rows, maximum)?;
    }
    // A short table can cover every input index yet miss a reconstructed
    // index after near-lossless coding or modular inverse lifting.
    let mut staged = Vec::new();
    let w: &mut dyn Write = if check_reconstruction {
        &mut staged
    } else {
        output
    };
    write_marker(w, MARKER_SOI)?;
    let extended = opts.uses_extensions();
    let frame_height = if opts.defer_height || opts.defer_height_lse {
        0
    } else {
        height
    };
    if opts.defer_height_lse || width > u32::from(u16::MAX) || frame_height > u32::from(u16::MAX) {
        write_sof(w, precision as u8, 0, 0, sampling, &ids, extended)?;
        write_dimensions(w, width, frame_height)?;
    } else {
        write_sof(
            w,
            precision as u8,
            frame_height as u16,
            width as u16,
            sampling,
            &ids,
            extended,
        )?;
    }
    if let Some(lifting) = &opts.lifting_transform {
        lifting.write(w)?;
    }
    let mut method = coding(0);
    if method != EntropyCoding::Golomb {
        w.write_all(&[0xff, 0xf8, 0, 4, 5, method as u8])?;
    }
    let mut visual = opts.scan_visual_threshold(0);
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
    for (&id, table) in &tables {
        if !external(id) {
            table.write(w)?;
        }
    }
    if opts.color_transform != crate::ColorTransform::None {
        w.write_all(b"\xff\xe8\x00\x07mrfx")?;
        w.write_all(&[opts.color_transform as u8])?;
    }
    let mut previous = ScanParameters::default();
    let mut previous_t4 = 0;
    for (index, (scan, (order, max_val, _, _))) in scans.iter().zip(orders).enumerate() {
        if coding(index) != method {
            method = coding(index);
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
        let current = parameters(index);
        let presets = current.presets;
        let (fourth_threshold, fixed_length_rows, near_changes) = extensions(index);
        let run = initial_run(index);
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
            &opts.mapping_tables,
            &ids,
        )?;
        let mut ctx = presets.context(max_val, i32::from(scan.near));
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
            &order,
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
    }
    write_marker(w, MARKER_EOI)?;

    if check_reconstruction {
        let external_tables: Vec<_> = tables
            .into_iter()
            .filter(|(id, _)| external(*id))
            .map(|(_, table)| table.clone())
            .collect();
        let limits = crate::DecodeImageOptions {
            max_decoded_bytes: std::mem::size_of_val(samples),
        };
        crate::decode_mapped_image_with_options(&staged, &limits, &external_tables)?;
        output.write_all(&staged)?;
    }
    output.flush()?;
    Ok(())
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
    write_sos(w, &[0], near, 0, 0, &[], ids)?;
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

fn write_sos(
    w: &mut dyn Write,
    order: &[usize],
    near: u8,
    ilv: u8,
    point_transform: u8,
    tables: &[Option<crate::MappingTable>],
    ids: &[u8],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_SOS)?;
    w.write_all(&(6 + 2 * order.len() as u16).to_be_bytes())?;
    w.write_all(&[order.len() as u8])?;
    for &index in order {
        let selector = tables
            .get(index)
            .and_then(Option::as_ref)
            .map_or(0, crate::MappingTable::id);
        w.write_all(&[ids[index], selector])?;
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
