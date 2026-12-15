//! Expand implicit tile order (PS3.3 C.7.6.17.3) before dropping frames or
//! concatenation membership. Only the selected tiles need functional groups.
use crate::{
    attributes::decimal,
    dimensions::{sequence, take_items},
    geometry::numbers,
    modality::{invalid, single},
    tag::{
        COLUMN_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX as COL,
        PLANE_POSITION_SLIDE_SEQUENCE as POSITION, ROW_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX as ROW,
        X_OFFSET_IN_SLIDE_COORDINATE_SYSTEM as X, Y_OFFSET_IN_SLIDE_COORDINATE_SYSTEM as Y,
        Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM as Z, *,
    },
    uid::required_uid,
    Dataset, DicosError, Element, FrameGeometry, Value, Vr,
};

fn one(items: Option<&[Dataset]>, key: Tag) -> Result<&Dataset, DicosError> {
    match items {
        Some([item]) => Ok(item),
        _ => Err(invalid(key, "expected one item")),
    }
}

fn ul(ds: &Dataset, key: Tag) -> Result<u32, DicosError> {
    match ds
        .get(key)
        .filter(|e| e.vr == Vr::UL)
        .and_then(|e| e.value.as_u32s())
    {
        Some(&[n]) if n > 0 || key == CONCATENATION_FRAME_OFFSET_NUMBER => Ok(n),
        _ => Err(invalid(key, "invalid tile count or offset")),
    }
}

pub(super) fn make_sparse(
    ds: &Dataset,
    out: &mut Dataset,
    indices: &[usize],
    count: u32,
) -> Result<(), DicosError> {
    let width = u32::from(
        ds.columns()
            .filter(|&n| n > 0)
            .ok_or_else(|| invalid(COLUMNS, "missing tile width"))?,
    );
    let height = u32::from(
        ds.rows()
            .filter(|&n| n > 0)
            .ok_or_else(|| invalid(ROWS, "missing tile height"))?,
    );
    let across = ul(ds, TOTAL_PIXEL_MATRIX_COLUMNS)?.div_ceil(width);
    let down = ul(ds, TOTAL_PIXEL_MATRIX_ROWS)?.div_ceil(height);
    let planes = ul(ds, TOTAL_PIXEL_MATRIX_FOCAL_PLANES)?;
    let paths = sequence(ds, OPTICAL_PATH_SEQUENCE)?.unwrap_or_default();
    if ds.contains(NUMBER_OF_OPTICAL_PATHS)
        && ul(ds, NUMBER_OF_OPTICAL_PATHS)? as usize != paths.len()
    {
        return Err(invalid(
            NUMBER_OF_OPTICAL_PATHS,
            "optical path count mismatch",
        ));
    }
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in paths {
        let id = single(item, OPTICAL_PATH_IDENTIFIER, Vr::SH)?;
        if id.is_empty() || !seen.insert(id) {
            return Err(invalid(
                OPTICAL_PATH_IDENTIFIER,
                "expected unique optical paths",
            ));
        }
        ids.push(id);
    }
    let mut segments = Vec::new();
    if ds.get_string(SEGMENTATION_TYPE) != Some("LABELMAP") {
        if let Some(items) = sequence(ds, SEGMENT_SEQUENCE)? {
            for item in items {
                segments.push(
                    item.get_u16(SEGMENT_NUMBER)
                        .filter(|&n| n > 0)
                        .ok_or_else(|| invalid(SEGMENT_NUMBER, "missing segment number"))?,
                );
            }
            segments.sort_unstable();
            if segments.is_empty() || segments.windows(2).any(|w| w[0] == w[1]) {
                return Err(invalid(SEGMENT_SEQUENCE, "expected unique segments"));
            }
        } else if ids.is_empty() {
            return Err(invalid(OPTICAL_PATH_SEQUENCE, "missing optical paths"));
        }
    }
    let channels = ids.len().max(1) as u64;
    let total = [
        down.into(),
        planes.into(),
        channels,
        segments.len().max(1) as u64,
    ]
    .into_iter()
    .try_fold(u64::from(across), u64::checked_mul)
    .ok_or_else(|| invalid(NUMBER_OF_FRAMES, "tile count overflow"))?;
    let offset = if ds.contains(CONCATENATION_UID) {
        u64::from(ul(ds, CONCATENATION_FRAME_OFFSET_NUMBER)?)
    } else {
        if ds.contains(CONCATENATION_FRAME_OFFSET_NUMBER) || total != u64::from(count) {
            return Err(invalid(NUMBER_OF_FRAMES, "incomplete tile grid"));
        }
        0
    };
    if offset + u64::from(count) > total
        || (ds.contains(TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION)
            && u64::from(ul(ds, TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION)?) != total)
    {
        return Err(invalid(
            CONCATENATION_FRAME_OFFSET_NUMBER,
            "inconsistent tile grid",
        ));
    }

    let origin = one(
        sequence(ds, TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE)?,
        TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE,
    )?;
    let [a, b, c, d, e, f] = numbers(ds, IMAGE_ORIENTATION_SLIDE)?;
    let shared = one(
        sequence(ds, SHARED_FUNCTIONAL_GROUPS_SEQUENCE)?,
        SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
    )?;
    let measures = one(
        sequence(shared, PIXEL_MEASURES_SEQUENCE)?,
        PIXEL_MEASURES_SEQUENCE,
    )?;
    // Slide X/Y and pixel spacing use mm. Slide Z uses micrometers.
    let z = if origin.contains(Z) {
        numbers::<1>(origin, Z)?[0]
    } else {
        0.0
    };
    let grid = FrameGeometry {
        position: [
            numbers::<1>(origin, X)?[0],
            numbers::<1>(origin, Y)?[0],
            z / 1000.0,
        ],
        row_direction: [a, b, c],
        column_direction: [d, e, f],
        pixel_spacing: numbers(measures, PIXEL_SPACING)?,
    };
    grid.validate_axes(
        ds,
        TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE,
        IMAGE_ORIENTATION_SLIDE,
    )?;
    let dz = if planes > 1 {
        let [delta] = numbers(measures, SPACING_BETWEEN_SLICES)?;
        if !delta.is_finite() || delta <= 0.0 {
            return Err(invalid(
                SPACING_BETWEEN_SLICES,
                "expected positive focal spacing",
            ));
        }
        delta
    } else {
        0.0
    };

    let mut frames = take_items(out, PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    frames.resize_with(indices.len(), Dataset::new);
    for (&i, frame) in indices.iter().zip(&mut frames) {
        let mut n = offset + i as u64;
        let mut next = |size: u64| {
            let index = n % size;
            n /= size;
            index
        };
        let col = next(across.into()) as u32 * width;
        let row = next(down.into()) as u32 * height;
        let plane = next(planes.into()) as u32;
        let path = next(channels) as usize;
        let mut position = Dataset::new();
        for (key, value) in [(COL, col), (ROW, row)] {
            let index =
                i32::try_from(value + 1).map_err(|_| invalid(key, "tile position exceeds SL"))?;
            position.insert(Element::new(key, Vr::SL, Value::I32(index)));
        }
        let [x, y, z] = grid.pixel_center(col.into(), row.into());
        for (key, value) in [(X, x), (Y, y), (Z, (z + dz * f64::from(plane)) * 1000.0)] {
            position.put_string(key, Vr::DS, decimal(key, value)?);
        }
        frame.put_sequence(POSITION, vec![position]);
        if let Some(id) = ids.get(path) {
            let mut item = Dataset::new();
            item.put_string(OPTICAL_PATH_IDENTIFIER, Vr::SH, *id);
            frame.put_sequence(OPTICAL_PATH_IDENTIFICATION_SEQUENCE, vec![item]);
        }
        if let Some(&segment) = segments.get(n as usize) {
            let mut item = Dataset::new();
            item.put_u16(REFERENCED_SEGMENT_NUMBER, Vr::US, segment);
            frame.put_sequence(SEGMENT_IDENTIFICATION_SEQUENCE, vec![item]);
        }
    }
    // These macros can also appear in the shared item in the source.
    let mut shared = take_items(out, SHARED_FUNCTIONAL_GROUPS_SEQUENCE).remove(0);
    for key in [
        POSITION,
        OPTICAL_PATH_IDENTIFICATION_SEQUENCE,
        SEGMENT_IDENTIFICATION_SEQUENCE,
    ] {
        shared.remove(key);
    }
    out.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    out.put_sequence(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames);
    out.put_string(DIMENSION_ORGANIZATION_TYPE, Vr::CS, "TILED_SPARSE");
    dimensions(out, indices.len())
}

// Preserve explicit indices and definitions. A full grid may omit both.
// New logical indices are local to the selected frames, so they need a
// distinct Dimension Organization UID (PS3.3 C.7.6.17.2).
fn dimensions(ds: &mut Dataset, count: usize) -> Result<(), DicosError> {
    if matches!(ds.functional_group(0, FRAME_CONTENT_SEQUENCE)?, Some([item]) if item.contains(DIMENSION_INDEX_VALUES))
    {
        for i in 0..count {
            ds.frame_dimensions(i)?;
        }
        return Ok(());
    }
    let instance = required_uid(ds, SOP_INSTANCE_UID)?;
    let name = format!("urn:oid:{instance}#tile-dimensions");
    let uuid = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, name.as_bytes());
    let uid = format!("2.25.{}", uuid.as_u128());
    let mut items = match sequence(ds, DIMENSION_INDEX_SEQUENCE)? {
        Some([]) => return Err(invalid(DIMENSION_INDEX_SEQUENCE, "missing tile dimensions")),
        Some(_) => take_items(ds, DIMENSION_INDEX_SEQUENCE),
        None => Vec::new(),
    };
    if items.is_empty() {
        for (key, group) in [
            (REFERENCED_SEGMENT_NUMBER, SEGMENT_IDENTIFICATION_SEQUENCE),
            (
                OPTICAL_PATH_IDENTIFIER,
                OPTICAL_PATH_IDENTIFICATION_SEQUENCE,
            ),
            (Z, POSITION),
            (ROW, POSITION),
            (COL, POSITION),
        ] {
            if ds.functional_group(0, group)?.is_some() {
                let mut item = Dataset::new();
                item.put_tag(DIMENSION_INDEX_POINTER, key);
                item.put_tag(FUNCTIONAL_GROUP_POINTER, group);
                items.push(item);
            }
        }
    }
    let mut axes = Vec::new();
    for axis in &mut items {
        axis.put_string(DIMENSION_ORGANIZATION_UID, Vr::UI, &uid);
        let key = axis
            .get_tag(DIMENSION_INDEX_POINTER)
            .ok_or_else(|| invalid(DIMENSION_INDEX_POINTER, "missing tile dimension"))?;
        let group = axis
            .get_tag(FUNCTIONAL_GROUP_POINTER)
            .ok_or_else(|| invalid(FUNCTIONAL_GROUP_POINTER, "missing tile dimension group"))?;
        axes.push((key, group, std::collections::HashMap::new()));
    }
    let mut organization = Dataset::new();
    organization.put_string(DIMENSION_ORGANIZATION_UID, Vr::UI, uid);
    ds.put_sequence(DIMENSION_ORGANIZATION_SEQUENCE, vec![organization]);
    ds.put_sequence(DIMENSION_INDEX_SEQUENCE, items);
    let mut frames = take_items(ds, PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    for frame in &mut frames {
        match sequence(frame, FRAME_CONTENT_SEQUENCE)? {
            None => (),
            Some([item]) if !item.contains(DIMENSION_INDEX_VALUES) => (),
            _ => return Err(invalid(FRAME_CONTENT_SEQUENCE, "inconsistent tile indices")),
        }
        let mut values = Vec::with_capacity(axes.len());
        for &mut (key, group, ref mut map) in &mut axes {
            let item = one(sequence(frame, group)?, group)?;
            let value = match key {
                ROW | COL => item.get_i32(key).map(|v| v.to_string()),
                REFERENCED_SEGMENT_NUMBER => item.get_u16(key).map(|v| v.to_string()),
                X | Y | Z | OPTICAL_PATH_IDENTIFIER => item.get_string(key).map(String::from),
                _ => None,
            }
            .ok_or_else(|| invalid(key, "cannot infer tile dimension"))?;
            let next = map.len() as u32 + 1;
            values.push(*map.entry(value).or_insert(next));
        }
        let mut item = take_items(frame, FRAME_CONTENT_SEQUENCE)
            .pop()
            .unwrap_or_default();
        item.insert(Element::new(
            DIMENSION_INDEX_VALUES,
            Vr::UL,
            Value::U32s(values),
        ));
        frame.put_sequence(FRAME_CONTENT_SEQUENCE, vec![item]);
    }
    ds.put_sequence(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames);
    Ok(())
}
