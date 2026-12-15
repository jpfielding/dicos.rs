//! Frame-level instance creation (PS3.4 Y.3.3).
use super::{source_count, CineTiming, FrameExtraction, FrameSelection};
use crate::{
    modality::invalid,
    tag,
    uid::{check_uid, required_uid},
    CodeValue, CodedEntry, Dataset, DicosError, Element, GrayImage, PixelData, Tag, Value, Vr,
};

fn gather<T: Clone>(data: &[T], count: usize, indices: &[usize]) -> Vec<T> {
    let stride = data.len() / count;
    indices
        .iter()
        .flat_map(|&i| data[i * stride..(i + 1) * stride].iter().cloned())
        .collect()
}

fn copy_pixels(
    source: &Dataset,
    out: &mut Dataset,
    count: usize,
    indices: &[usize],
) -> Result<(), DicosError> {
    let elem = [
        tag::PIXEL_DATA,
        tag::FLOAT_PIXEL_DATA,
        tag::DOUBLE_FLOAT_PIXEL_DATA,
    ]
    .into_iter()
    .find_map(|key| source.get(key))
    .ok_or_else(|| invalid(tag::PIXEL_DATA, "expected inline pixels"))?;
    let value = match &elem.value {
        Value::PixelData(PixelData::Native { frames }) => {
            Value::PixelData(PixelData::native(gather(frames, count, indices)))
        }
        Value::PixelData(PixelData::Encapsulated { frames, .. }) => {
            let selected = if source.transfer_syntax().is_jpeg_2000_mc() {
                let boundaries = source.collection_boundaries()?;
                let mut selected = Vec::new();
                let mut remaining = indices;
                for (frame, span) in frames.iter().zip(boundaries.windows(2)) {
                    let n = remaining.partition_point(|&i| i < span[1]);
                    if n == 0 {
                        continue;
                    }
                    let count = span[1] - span[0];
                    if n == count {
                        selected.push(frame.clone());
                    } else {
                        #[cfg(feature = "jpeg2k")]
                        source.extract_collection(
                            out,
                            frame,
                            count,
                            span[0],
                            [(remaining[..n].iter().copied(), &mut selected)],
                        )?;
                        #[cfg(not(feature = "jpeg2k"))]
                        return Err(invalid(
                            tag::PIXEL_DATA,
                            "partial JPEG 2000 Part 2 extraction requires the jpeg2k feature",
                        ));
                    }
                    remaining = &remaining[n..];
                }
                selected
            } else {
                gather(frames, count, indices)
            };
            Value::PixelData(PixelData::encapsulated(selected, Vec::new()))
        }
        Value::F32s(v) => Value::F32s(gather(v, count, indices)),
        Value::F64s(v) => Value::F64s(gather(v, count, indices)),
        Value::Bytes(v) => Value::Bytes(gather(v, count, indices)),
        _ => return Err(invalid(elem.tag, "unexpected pixel storage")),
    };
    let vr = if source.is_encapsulated() {
        Vr::OB
    } else {
        elem.vr
    };
    out.insert(Element::new(elem.tag, vr, value));
    Ok(())
}

fn select_vectors(
    source: &Dataset,
    out: &mut Dataset,
    indices: &[usize],
) -> Result<(), DicosError> {
    for key in super::SC_VECTORS {
        let Some(elem) = source.get(key) else {
            continue;
        };
        let values: Vec<_> = source.sc_vector(key)?.collect();
        let selected = indices.iter().map(|&i| values[i].to_owned()).collect();
        out.insert(Element::new(key, elem.vr, Value::Strings(selected)));
    }
    Ok(())
}

fn select_grid(source: &Dataset, out: &mut Dataset, indices: &[usize]) -> Result<(), DicosError> {
    use crate::geometry::decimal_values;
    let (plane, offsets) = source.dose_plane(indices[0])?;
    let key = tag::IMAGE_POSITION_PATIENT;
    out.insert(Element::new(
        key,
        Vr::DS,
        decimal_values(key, &plane.position)?,
    ));
    if indices[0] != 0 {
        out.remove(tag::SLICE_LOCATION);
    }
    let key = tag::GRID_FRAME_OFFSET_VECTOR;
    if indices.len() == 1 {
        // VM 2-n. A single dose plane has no Multi-frame Module.
        out.remove(key);
        out.remove(tag::FRAME_INCREMENT_POINTER);
        out.remove(tag::NUMBER_OF_FRAMES);
        out.remove(tag::SPACING_BETWEEN_SLICES);
    } else {
        let selected = indices.iter().map(|&i| offsets[i]).collect::<Vec<_>>();
        out.insert(Element::new(key, Vr::DS, decimal_values(key, &selected)?));
        if out.contains(tag::SPACING_BETWEEN_SLICES) && indices.windows(2).any(|w| w[1] != w[0] + 1)
        {
            out.remove(tag::SPACING_BETWEEN_SLICES);
        }
        // Rounding to the DS wire format must not collapse distinct planes.
        out.dose_plane(0)?;
    }
    Ok(())
}

fn update_timing(source: &Dataset, out: &mut Dataset, indices: &[usize]) -> Result<(), DicosError> {
    select_vectors(source, out, indices)?;
    if source.contains(tag::GRID_FRAME_OFFSET_VECTOR) {
        return select_grid(source, out, indices);
    }
    let key = tag::FRAME_INCREMENT_POINTER;
    if !source.contains(key) {
        if source.contains(tag::FRAME_TIME_VECTOR)
            || source.contains(tag::FRAME_TIME)
            || source.contains(tag::FRAME_DELAY)
        {
            return Err(invalid(key, "cannot infer timing without a frame pointer"));
        }
        return Ok(());
    }
    if super::per_frame_pointer(source) {
        if !out.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) {
            return Err(invalid(key, "missing per-frame functional groups"));
        }
        return Ok(());
    }
    let Some(pointer) = super::cine_pointer(source)? else {
        if source.contains(tag::FRAME_TIME_VECTOR) {
            return Err(invalid(key, "unreferenced frame time vector"));
        }
        return Ok(());
    };
    let timing = CineTiming::read(source, pointer)?;
    let delay = timing.time(indices[0]);
    if let CineTiming::Fixed { step, .. } = timing {
        let stride = indices.get(1).map_or(1, |&i| i - indices[0]);
        if indices.windows(2).all(|w| w[1] - w[0] == stride) {
            return out.set_frame_time_ms(delay, step * stride as f64);
        }
    }
    let mut deltas = vec![0.];
    for w in indices.windows(2) {
        deltas.push(timing.elapsed(w[0], w[1]));
    }
    out.set_frame_time_vector_ms(delay, &deltas)
}

fn overlays(source: &Dataset, out: &mut Dataset, indices: &[usize]) -> Result<(), DicosError> {
    for group in source.overlay_groups() {
        let key = |t: Tag| Tag::new(group, t.element);
        if !source.contains(key(tag::OVERLAY_DATA)) {
            return Err(invalid(
                key(tag::OVERLAY_DATA),
                "separate embedded overlays before extraction",
            ));
        }
        let plane = source.overlay(group)?;
        if plane.first_frame().is_none() {
            continue;
        }
        let (width, height) = plane.dimensions();
        let mut first = None;
        let mut masks = Vec::new();
        for (new, &old) in indices.iter().enumerate() {
            if let Some(mask) = plane.frame(old) {
                first.get_or_insert(new);
                masks.push(
                    GrayImage::from_data(width.into(), height.into(), mask.collect()).ok_or_else(
                        || invalid(key(tag::OVERLAY_DATA), "invalid overlay dimensions"),
                    )?,
                );
            }
        }
        if masks.is_empty() {
            for t in source.tags().filter(|t| t.group == group) {
                out.remove(t);
            }
        } else {
            out.set_overlay(group, plane.kind, plane.origin, first, &masks)?;
        }
    }
    Ok(())
}

// Private elements may depend on the original frame order. Signatures and
// group lengths no longer describe the rewritten dataset.
fn copy_item(ds: &Dataset) -> Dataset {
    let mut result = Dataset::new();
    for e in ds.iter().filter(|e| copy_tag(e.tag)) {
        result.insert(copy_element(e));
    }
    result.inherited_codec = ds.inherited_codec.clone();
    result
}

fn copy_tag(t: Tag) -> bool {
    !t.is_private()
        && t.element != 0
        && t != tag::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE
        && t != Tag::new(0xfffa, 0xfffa)
        && t != Tag::new(0x4ffe, 0x0001)
}

fn copy_element(e: &Element) -> Element {
    if let Value::Sequence(items) = &e.value {
        Element::new(
            e.tag,
            e.vr,
            Value::Sequence(items.iter().map(copy_item).collect()),
        )
    } else {
        e.clone()
    }
}

impl Dataset {
    /// Build a new inline multi-frame instance. Whole codestreams are copied.
    /// With `jpeg2k`, partial Part 2 collections are decoded and the selected
    /// samples are reversibly encoded. YBR_RCT and YBR_ICT become RGB in
    /// this case. Supply a fresh SOP Instance UID and the name
    /// of the extracting equipment's manufacturer. Private attributes and
    /// signatures are omitted. Check IOD-specific relationships before use.
    pub fn extract_frames(
        &self,
        selection: FrameSelection<'_>,
        instance_uid: &str,
        manufacturer: &str,
    ) -> Result<Self, DicosError> {
        check_uid(tag::SOP_INSTANCE_UID, instance_uid)?;
        for key in [
            tag::SOP_INSTANCE_UID,
            tag::SOP_CLASS_UID,
            tag::STUDY_INSTANCE_UID,
            tag::SERIES_INSTANCE_UID,
        ] {
            if required_uid(self, key)? == instance_uid {
                return Err(invalid(key, "expected a new SOP Instance UID"));
            }
        }
        let count = source_count(self)?;
        let ts = crate::transfer::raw_syntax(self.transfer_syntax().uid())?;
        self.validate_pixel_storage()?;
        // Some public JPEG-LS and JPEG 2000 instances use OW for compressed
        // frames. Accept that input only and emit OB without touching the bytes.
        crate::native_frame::validate_frame_layout(self, ts.is_encapsulated())?;
        if !(ts.is_encapsulated() && self.get(tag::PIXEL_DATA).is_some_and(|e| e.vr == Vr::OW)) {
            crate::native_frame::validate_pixel_vr(self)?;
        }
        if ![
            tag::PIXEL_DATA,
            tag::FLOAT_PIXEL_DATA,
            tag::DOUBLE_FLOAT_PIXEL_DATA,
        ]
        .into_iter()
        .any(|k| self.contains(k))
        {
            return Err(invalid(tag::PIXEL_DATA, "expected inline pixels"));
        }
        let groups = self.get_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
        let step = FrameExtraction {
            source_uid: required_uid(self, tag::SOP_INSTANCE_UID)?,
            selection,
        };
        let indices = step.source_indices(self)?.collect::<Vec<_>>();
        if indices.is_empty() {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "selection contains no frames",
            ));
        }
        let mut out = Dataset::new();
        for e in self.iter() {
            if !copy_tag(e.tag)
                || matches!(
                    e.tag,
                    tag::PIXEL_DATA
                        | tag::FLOAT_PIXEL_DATA
                        | tag::DOUBLE_FLOAT_PIXEL_DATA
                        | tag::PIXEL_DATA_PROVIDER_URL
                        | tag::EXTENDED_OFFSET_TABLE
                        | tag::EXTENDED_OFFSET_TABLE_LENGTHS
                        | tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH
                        | tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE
                        | tag::FRAME_EXTRACTION_SEQUENCE
                        | tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE
                        | tag::CONCATENATION_UID
                        | tag::IN_CONCATENATION_NUMBER
                        | tag::IN_CONCATENATION_TOTAL_NUMBER
                        | tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION
                        | tag::CONCATENATION_FRAME_OFFSET_NUMBER
                        | tag::INSTANCE_CREATION_DATE
                        | tag::INSTANCE_CREATION_TIME
                        | tag::INSTANCE_CREATOR_UID
                        | tag::START_TRIM
                        | tag::STOP_TRIM
                        | tag::FRAME_NUMBERS_OF_INTEREST
                        | tag::FRAME_OF_INTEREST_DESCRIPTION
                        | tag::FRAME_OF_INTEREST_TYPE
                        | tag::REPRESENTATIVE_FRAME_NUMBER
                        | tag::ICON_IMAGE_SEQUENCE
                )
            {
                continue;
            }
            out.insert(copy_element(e));
        }
        out.put_string(tag::SOP_INSTANCE_UID, Vr::UI, instance_uid);
        out.put_string(tag::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::UI, instance_uid);
        out.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, indices.len().to_string());
        if let Some(items) = groups {
            out.put_sequence(
                tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
                indices.iter().map(|&i| copy_item(&items[i])).collect(),
            );
        }
        if self.get_string(tag::DIMENSION_ORGANIZATION_TYPE) == Some("TILED_FULL")
            && (indices.len() != count as usize
                || self.contains(tag::CONCATENATION_UID)
                || self.contains(tag::CONCATENATION_FRAME_OFFSET_NUMBER))
        {
            super::tiled::make_sparse(self, &mut out, &indices, count)?;
        }
        remap_pointers(self, &mut out, &indices)?;
        update_timing(self, &mut out, &indices)?;
        out.copy_extraction(self, selection, copy_item)?;
        out.add_contributing_equipment(
            manufacturer,
            &CodedEntry {
                value: CodeValue::Short("109105"),
                scheme: Some("DCM"),
                version: None,
                meaning: "Frame Extracting Equipment",
            },
        )?;
        copy_pixels(self, &mut out, count as usize, &indices)?;
        if self.contains(tag::EXTENDED_OFFSET_TABLE) {
            out.set_extended_offsets()?;
        }
        overlays(self, &mut out, &indices)?;
        out.validate_pixel_storage()?;
        crate::native_frame::validate_file_frames(&out, ts.is_encapsulated())?;
        Ok(out)
    }
}

// PS3.3 C.7.6.5 and C.7.6.9. Trim bounds refer to display order.
// Annotations may be unordered and repeat the same source frame.
fn remap_pointers(
    source: &Dataset,
    out: &mut Dataset,
    indices: &[usize],
) -> Result<(), DicosError> {
    let trim = source.display_frame_range()?;
    let first = indices.partition_point(|&i| i < trim.start);
    let end = indices.partition_point(|&i| i < trim.end);
    if first < end {
        for (key, n) in [(tag::START_TRIM, first + 1), (tag::STOP_TRIM, end)] {
            if source.contains(key) {
                out.put_string(key, Vr::IS, n.to_string());
            }
        }
    }

    let offset = source.logical_frame_range()?.start;
    let remap = |index: usize| indices.binary_search(&index.checked_sub(offset)?).ok();
    out.set_representative_frame_index(source.representative_frame_index()?.and_then(remap))?;
    let annotations = source
        .frames_of_interest()?
        .filter_map(|mut a| {
            a.index = remap(a.index)?;
            Some(a)
        })
        .collect::<Vec<_>>();
    out.set_frames_of_interest(&annotations)
}
