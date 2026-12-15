//! Multi-frame concatenations (PS3.3 C.7.6.16 and C.7.6.16.2.2.4).
use crate::uid::{check_uid, required_uid};
use crate::{tag, Dataset, DicosError, Element, PixelData, Tag, Value, Vr};
use std::{collections::BTreeSet, ops::Range};

fn invalid(key: Tag, reason: &str) -> DicosError {
    DicosError::InvalidValue {
        group: key.group,
        element: key.element,
        reason: reason.into(),
    }
}

fn number(ds: &Dataset, key: Tag, vr: Vr) -> Result<u32, DicosError> {
    match (vr, ds.get(key).map(|e| (e.vr, &e.value))) {
        (Vr::US, Some((Vr::US, Value::U16(n)))) => Ok((*n).into()),
        (Vr::UL, Some((Vr::UL, Value::U32(n)))) => Ok(*n),
        _ => Err(invalid(key, "missing or invalid concatenation number")),
    }
}

fn integer(ds: &Dataset, key: Tag) -> Result<i32, DicosError> {
    if let Some(Element {
        vr: Vr::IS,
        value: Value::Str(s),
        ..
    }) = ds.get(key)
    {
        if s.len() <= 12 {
            if let Ok(n) = s.trim_matches(' ').parse() {
                return Ok(n);
            }
        }
    }
    Err(invalid(key, "expected one integer string"))
}

// Only these attributes can vary independently of the shared image metadata.
// File meta and byte offsets describe the individual encoding.
fn common(key: Tag) -> bool {
    !key.is_group_0002()
        && key.element != 0
        && !matches!(
            key,
            tag::SOP_INSTANCE_UID
                | tag::INSTANCE_CREATION_DATE
                | tag::INSTANCE_CREATION_TIME
                | tag::NUMBER_OF_FRAMES
                | tag::CONCATENATION_FRAME_OFFSET_NUMBER
                | tag::IN_CONCATENATION_NUMBER
                | tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE
                | tag::PIXEL_DATA
                | tag::FLOAT_PIXEL_DATA
                | tag::DOUBLE_FLOAT_PIXEL_DATA
                | tag::EXTENDED_OFFSET_TABLE
                | tag::EXTENDED_OFFSET_TABLE_LENGTHS
                | tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH
        )
}

fn check_image<'a>(
    ds: &'a Dataset,
    stacks: &mut crate::stack::StackPositions<'a>,
) -> Result<(Tag, usize, Option<Vec<usize>>), DicosError> {
    let count = integer(ds, tag::NUMBER_OF_FRAMES)?;
    if count <= 0 {
        return Err(invalid(
            tag::NUMBER_OF_FRAMES,
            "expected positive frame count",
        ));
    }
    let count = count as usize;
    if !ds.contains(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE) {
        return Err(invalid(
            tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            "expected one shared item",
        ));
    }
    ds.validate_groups_with_stacks(stacks)?;
    ds.validate_concatenation_part()?;
    ds.validate_frame_metadata()?;
    for (meta, key) in [
        (tag::MEDIA_STORAGE_SOP_INSTANCE_UID, tag::SOP_INSTANCE_UID),
        (tag::MEDIA_STORAGE_SOP_CLASS_UID, tag::SOP_CLASS_UID),
    ] {
        if ds.contains(meta) && required_uid(ds, meta)? != required_uid(ds, key)? {
            return Err(invalid(meta, "file meta and dataset identifiers disagree"));
        }
    }
    ds.validate_pixel_storage()?;
    for group in ds.overlay_groups() {
        let key = |t: Tag| Tag::new(group, t.element);
        if ds.contains(key(tag::OVERLAY_DATA)) {
            ds.overlay(group)?;
        } else {
            // Embedded planes share the pixel frame range. Check the mapping
            // here without decoding the pixels of the borrowed instances.
            let frames = key(tag::NUMBER_OF_FRAMES_IN_OVERLAY);
            let origin = key(tag::IMAGE_FRAME_ORIGIN);
            if (ds.contains(frames) && integer(ds, frames)? != count as i32)
                || (!ds.contains(frames) && (count != 1 || ds.contains(origin)))
                || (ds.contains(origin) && number(ds, origin, Vr::US)? != 1)
            {
                return Err(invalid(
                    frames,
                    "embedded overlay must cover all image frames",
                ));
            }
        }
    }
    let mut boundaries = None;
    let key = if let Some(pd) = ds.pixel_data() {
        if ds.transfer_syntax().is_jpeg_2000_mc() {
            boundaries = Some(ds.collection_boundaries()?);
        } else if pd.num_frames() != count || pd.is_compressed() != ds.is_encapsulated() {
            return Err(invalid(
                tag::PIXEL_DATA,
                "frame count or transfer syntax mismatch",
            ));
        }
        tag::PIXEL_DATA
    } else if ds.contains(tag::FLOAT_PIXEL_DATA) {
        tag::FLOAT_PIXEL_DATA
    } else if ds.contains(tag::DOUBLE_FLOAT_PIXEL_DATA) {
        tag::DOUBLE_FLOAT_PIXEL_DATA
    } else {
        return Err(invalid(tag::PIXEL_DATA, "expected inline pixel data"));
    };
    Ok((key, count, boundaries))
}

fn identities<'a>(
    ds: &'a Dataset,
    uid: &'a str,
    source: &'a str,
) -> Result<BTreeSet<&'a str>, DicosError> {
    let mut seen = BTreeSet::from([uid, source]);
    integer(ds, tag::INSTANCE_NUMBER)?;
    for key in [
        tag::SOP_CLASS_UID,
        tag::STUDY_INSTANCE_UID,
        tag::SERIES_INSTANCE_UID,
    ] {
        if !seen.insert(required_uid(ds, key)?) {
            return Err(invalid(key, "reused UID"));
        }
    }
    if uid == source {
        return Err(invalid(
            tag::CONCATENATION_UID,
            "source and concatenation UIDs must differ",
        ));
    }
    Ok(seen)
}

/// An ordered view of a contiguous set of instances beginning at frame zero.
/// Images and functional groups are borrowed. No pixel data is decoded or copied.
#[derive(Debug)]
pub struct Concatenation<'a> {
    parts: Vec<(usize, &'a Dataset, usize)>,
    frames: usize,
    declared_total: bool,
    pixel_key: Tag,
}

impl<'a> Concatenation<'a> {
    /// Check identities, shared attributes, frame ranges and any declared totals.
    /// Input order does not matter. Without totals, a missing tail is undetectable.
    pub fn new(instances: &'a [Dataset]) -> Result<Self, DicosError> {
        let first = instances
            .first()
            .ok_or_else(|| invalid(tag::CONCATENATION_UID, "empty concatenation"))?;
        let uid = required_uid(first, tag::CONCATENATION_UID)?;
        let source = required_uid(first, tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE)?;
        let mut seen = identities(first, uid, source)?;
        let mut parts = Vec::with_capacity(instances.len());
        let mut pixel_key = None;
        let mut stacks = crate::stack::StackPositions::default();
        for (position, ds) in instances.iter().enumerate() {
            let instance = required_uid(ds, tag::SOP_INSTANCE_UID)?;
            if !seen.insert(instance) {
                return Err(invalid(
                    tag::SOP_INSTANCE_UID,
                    "duplicate or reused instance UID",
                ));
            }
            if position != 0 {
                let mut left = first.iter().filter(|e| common(e.tag));
                let mut right = ds.iter().filter(|e| common(e.tag));
                loop {
                    match (left.next(), right.next()) {
                        (None, None) => break,
                        (Some(a), Some(b)) if a == b => (),
                        (Some(e), _) | (_, Some(e)) => {
                            return Err(invalid(e.tag, "attribute differs across concatenation"))
                        }
                    }
                }
            }
            let (key, count, _) = check_image(ds, &mut stacks)?;
            if pixel_key.replace(key).is_some_and(|old| old != key) {
                return Err(invalid(key, "pixel storage differs across concatenation"));
            }
            let offset = number(ds, tag::CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL)? as usize;
            parts.push((offset, ds, count));
        }
        parts.sort_unstable_by_key(|p| p.0);
        let mut frames = 0usize;
        for (i, &(offset, ds, count)) in parts.iter().enumerate() {
            if frames != offset {
                return Err(invalid(
                    tag::CONCATENATION_FRAME_OFFSET_NUMBER,
                    "gap or overlap in frame ranges",
                ));
            }
            if number(ds, tag::IN_CONCATENATION_NUMBER, Vr::US)? as usize != i + 1 {
                return Err(invalid(
                    tag::IN_CONCATENATION_NUMBER,
                    "expected consecutive part numbers starting at one",
                ));
            }
            frames = frames
                .checked_add(count)
                .ok_or_else(|| invalid(tag::NUMBER_OF_FRAMES, "frame count overflow"))?;
        }
        let mut declared_total = false;
        for (key, vr, total) in [
            (tag::IN_CONCATENATION_TOTAL_NUMBER, Vr::US, parts.len()),
            (tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION, Vr::UL, frames),
        ] {
            if first.contains(key) {
                if number(first, key, vr)? as usize != total {
                    return Err(invalid(
                        key,
                        "declared total differs from supplied instances",
                    ));
                }
                declared_total = true;
            }
        }
        Ok(Self {
            parts,
            frames,
            declared_total,
            pixel_key: pixel_key.ok_or_else(|| invalid(tag::PIXEL_DATA, "missing pixel data"))?,
        })
    }

    /// Reconstruct the source instance without transcoding. Requires a verified
    /// total and one transfer syntax throughout. For larger images that cannot
    /// fit a single instance, use [`Self::frame`] to access the parts directly.
    pub fn reassemble(&self) -> Result<Dataset, DicosError> {
        if !self.declared_total || self.frames > i32::MAX as usize {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "a verified total fitting a single IS is required",
            ));
        }
        let first = self.parts[0].1;
        let syntax = first.transfer_syntax();
        if self
            .parts()
            .any(|ds| ds.transfer_syntax().uid() != syntax.uid())
        {
            return Err(invalid(
                tag::TRANSFER_SYNTAX_UID,
                "reassembly requires one transfer syntax",
            ));
        }
        let source = required_uid(first, tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE)?;
        let mut ds = first.clone();
        first.resize_concatenation_overlays(
            &mut ds,
            self.frames,
            self.parts.iter().all(|p| p.2 == self.parts[0].2),
        )?;
        for key in [
            tag::CONCATENATION_UID,
            tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
            tag::IN_CONCATENATION_NUMBER,
            tag::IN_CONCATENATION_TOTAL_NUMBER,
            tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION,
            tag::CONCATENATION_FRAME_OFFSET_NUMBER,
            tag::INSTANCE_CREATION_DATE,
            tag::INSTANCE_CREATION_TIME,
            tag::EXTENDED_OFFSET_TABLE,
            tag::EXTENDED_OFFSET_TABLE_LENGTHS,
            tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
        ] {
            ds.remove(key);
        }
        ds.put_string(tag::SOP_INSTANCE_UID, Vr::UI, source);
        ds.put_string(tag::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::UI, source);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, self.frames.to_string());

        let group = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        if self.parts().any(|part| part.contains(group)) {
            let mut items = Vec::with_capacity(self.frames);
            for &(_, part, n) in &self.parts {
                if let Some(local) = part.get_sequence(group) {
                    items.extend_from_slice(local);
                } else {
                    items.resize_with(items.len() + n, Dataset::new);
                }
            }
            ds.put_sequence(group, items);
        }
        let key = self.pixel_key;
        let mismatch = || invalid(key, "inconsistent pixel storage");
        let target = &mut ds.get_mut(key).ok_or_else(mismatch)?.value;
        if let Value::PixelData(PixelData::Encapsulated { offsets, .. }) = target {
            offsets.clear();
        }
        for part in self.parts().skip(1) {
            let next = &part.get(key).ok_or_else(mismatch)?.value;
            match (&mut *target, next) {
                (
                    Value::PixelData(PixelData::Native { frames }),
                    Value::PixelData(PixelData::Native { frames: more }),
                ) => frames.extend_from_slice(more),
                (
                    Value::PixelData(PixelData::Encapsulated { frames, .. }),
                    Value::PixelData(PixelData::Encapsulated { frames: more, .. }),
                ) => frames.extend_from_slice(more),
                (Value::F32s(a), Value::F32s(b)) => a.extend_from_slice(b),
                (Value::F64s(a), Value::F64s(b)) => a.extend_from_slice(b),
                (Value::Bytes(a), Value::Bytes(b)) => a.extend_from_slice(b),
                _ => return Err(mismatch()),
            }
        }
        if ds.is_encapsulated() && !syntax.is_jpeg_2000_mc() {
            ds.set_extended_offsets()?;
        }
        Ok(ds)
    }

    /// Instances ordered by increasing frame offset.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = &'a Dataset> + '_ {
        self.parts.iter().map(|&(_, ds, _)| ds)
    }

    /// Number of frames in the supplied instances.
    pub fn number_of_frames(&self) -> usize {
        self.frames
    }

    /// Whether the instance count or frame count was explicitly declared and verified.
    pub fn has_declared_total(&self) -> bool {
        self.declared_total
    }

    /// Resolve a zero-based global index to its instance and zero-based local index.
    pub fn frame(&self, index: usize) -> Option<(&'a Dataset, usize)> {
        if index >= self.frames {
            return None;
        }
        let i = self.parts.partition_point(|&(start, _, _)| start <= index);
        let (start, ds, _) = self.parts[i - 1];
        Some((ds, index - start))
    }
}

fn pixel_range(
    element: &Element,
    frames: Range<usize>,
    count: usize,
) -> Result<Element, DicosError> {
    // Floating point storage is one contiguous array, already checked for
    // divisibility by the number of frames by validate_pixel_storage.
    let span = |len: usize| {
        let stride = len / count;
        frames.start * stride..frames.end * stride
    };
    let value = match &element.value {
        Value::PixelData(PixelData::Native { frames: data }) => {
            Value::PixelData(PixelData::native(data[frames].to_vec()))
        }
        Value::PixelData(PixelData::Encapsulated { frames: data, .. }) => {
            Value::PixelData(PixelData::encapsulated(data[frames].to_vec(), Vec::new()))
        }
        Value::F32s(data) => Value::F32s(data[span(data.len())].to_vec()),
        Value::F64s(data) => Value::F64s(data[span(data.len())].to_vec()),
        Value::Bytes(data) => Value::Bytes(data[span(data.len())].to_vec()),
        _ => return Err(invalid(element.tag, "unexpected pixel storage")),
    };
    Ok(Element::new(element.tag, element.vr, value))
}

// One stored codestream can cover several logical frames, and a part
// boundary can fall anywhere within it. Visit each codestream once.
fn partition_collections(
    ds: &Dataset,
    _base: &mut Dataset,
    boundaries: &[usize],
    parts: &[(&str, u32)],
) -> Result<Vec<Vec<Vec<u8>>>, DicosError> {
    let streams = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "expected encapsulated collections"))?;
    let mut output = vec![Vec::new(); parts.len()];
    let mut part = 0;
    let mut end = parts[0].1 as usize;
    for (stream, span) in streams.iter().zip(boundaries.windows(2)) {
        if span[0] == end {
            part += 1;
            end += parts[part].1 as usize;
        }
        if span[1] <= end {
            output[part].push(stream.clone());
            continue;
        }
        #[cfg(not(feature = "jpeg2k"))]
        return Err(invalid(
            tag::NUMBER_OF_FRAMES,
            "splitting inside a JPEG 2000 Part 2 collection requires the jpeg2k feature",
        ));
        #[cfg(feature = "jpeg2k")]
        {
            let first = part;
            let mut ranges = Vec::new();
            let mut start = span[0];
            while end < span[1] {
                ranges.push(start..end);
                start = end;
                part += 1;
                end += parts[part].1 as usize;
            }
            ranges.push(start..span[1]);
            ds.extract_collection(
                _base,
                stream,
                span[1] - span[0],
                span[0],
                ranges.into_iter().zip(&mut output[first..=part]),
            )?;
        }
    }
    Ok(output)
}

impl Dataset {
    /// Split a multi-frame image with functional groups into two or more
    /// instances. Each pair supplies a new SOP Instance UID and frame count
    /// in stored order. The counts must cover the original image exactly.
    ///
    /// With `jpeg2k`, Part 2 collections crossing part boundaries are
    /// decoded once and re-encoded reversibly. In this case YBR_RCT and
    /// YBR_ICT become RGB across all parts. Without jpeg2k, splits must fall
    /// between complete collections.
    /// Overlay masks must apply identically at the same local frame indices
    /// in every part. Embedded overlays require equal part sizes.
    /// All other stored samples and codestreams are copied unchanged.
    /// The caller is responsible for UID ownership and IOD-specific rules.
    pub fn split_concatenation(
        &self,
        uid: &str,
        parts: &[(&str, u32)],
    ) -> Result<Vec<Dataset>, DicosError> {
        if self.contains(tag::CONCATENATION_UID) || !(2..=u16::MAX as usize).contains(&parts.len())
        {
            return Err(invalid(
                tag::CONCATENATION_UID,
                "expected an unsplit source and 2 to 65535 parts",
            ));
        }
        let (key, count, boundaries) = check_image(self, &mut Default::default())?;
        let source = required_uid(self, tag::SOP_INSTANCE_UID)?;
        check_uid(tag::CONCATENATION_UID, uid)?;
        let mut seen = identities(self, uid, source)?;
        let mut remaining = count;
        for &(instance, n) in parts {
            check_uid(tag::SOP_INSTANCE_UID, instance)?;
            if !seen.insert(instance) {
                return Err(invalid(
                    tag::SOP_INSTANCE_UID,
                    "duplicate or reused part UID",
                ));
            }
            if n == 0 || n as usize > remaining {
                return Err(invalid(tag::NUMBER_OF_FRAMES, "invalid part frame count"));
            }
            remaining -= n as usize;
        }
        if remaining != 0 {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "part sizes do not cover the source",
            ));
        }
        let mut base = Dataset::new();
        for elem in self
            .iter()
            .filter(|e| common(e.tag) || e.tag.is_group_0002())
        {
            base.insert(elem.clone());
        }
        self.resize_concatenation_overlays(
            &mut base,
            parts[0].1 as usize,
            parts.iter().all(|p| p.1 == parts[0].1),
        )?;
        base.put_string(tag::CONCATENATION_UID, Vr::UI, uid);
        base.put_string(
            tag::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
            Vr::UI,
            source,
        );
        base.put_u16(
            tag::IN_CONCATENATION_TOTAL_NUMBER,
            Vr::US,
            parts.len() as u16,
        );
        base.put_u32(
            tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION,
            Vr::UL,
            count as u32,
        );
        let pixels = self
            .get(key)
            .ok_or_else(|| invalid(key, "missing pixel data"))?;
        let mut result = Vec::with_capacity(parts.len());
        let mut start = 0;
        let mut collections = boundaries
            .as_deref()
            .map(|starts| partition_collections(self, &mut base, starts, parts))
            .transpose()?;
        for (i, &(instance, n)) in parts.iter().enumerate() {
            let end = start + n as usize;
            let mut ds = base.clone();
            ds.put_string(tag::SOP_INSTANCE_UID, Vr::UI, instance);
            ds.put_string(tag::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::UI, instance);
            ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, n.to_string());
            ds.put_u16(tag::IN_CONCATENATION_NUMBER, Vr::US, (i + 1) as u16);
            ds.put_u32(tag::CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, start as u32);
            if let Some(items) = self.get_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) {
                ds.put_sequence(
                    tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
                    items[start..end].to_vec(),
                );
            }
            let element = if let Some(streams) = &mut collections {
                let data = PixelData::encapsulated(std::mem::take(&mut streams[i]), Vec::new());
                Element::new(key, Vr::OB, Value::PixelData(data))
            } else {
                pixel_range(pixels, start..end, count)?
            };
            ds.insert(element);
            if self.contains(tag::EXTENDED_OFFSET_TABLE) {
                ds.set_extended_offsets()?;
            }
            result.push(ds);
            start = end;
        }
        Ok(result)
    }
}

// Shared frame metadata describes the logical image. Number of Frames
// describes only this instance. A missing tail can leave the total unknown.
pub(crate) struct FrameSpan {
    pub local: Range<usize>,
    pub total: Option<usize>,
}

impl FrameSpan {
    pub fn fits_vector(&self, len: usize) -> bool {
        self.total
            .map_or(len >= self.local.end, |total| len == total)
    }
}

impl Dataset {
    pub(crate) fn frame_span(&self) -> Result<FrameSpan, DicosError> {
        let count = self.frame_count_for_groups()?;
        if !self.contains(tag::CONCATENATION_FRAME_OFFSET_NUMBER) {
            return Ok(FrameSpan {
                local: 0..count,
                total: Some(count),
            });
        }
        let key = tag::CONCATENATION_FRAME_OFFSET_NUMBER;
        let start = number(self, key, Vr::UL)? as usize;
        let end = start
            .checked_add(count)
            .ok_or_else(|| invalid(key, "frame range overflow"))?;
        let key = tag::TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION;
        let total = if self.contains(key) {
            let n = number(self, key, Vr::UL)? as usize;
            if n < end {
                return Err(invalid(key, "part exceeds logical frame count"));
            }
            Some(n)
        } else if self.contains(tag::IN_CONCATENATION_TOTAL_NUMBER)
            && number(self, tag::IN_CONCATENATION_TOTAL_NUMBER, Vr::US)?
                == number(self, tag::IN_CONCATENATION_NUMBER, Vr::US)?
        {
            Some(end)
        } else {
            None
        };
        Ok(FrameSpan {
            local: start..end,
            total,
        })
    }

    /// Zero-based logical frame range stored in this instance. For a standalone
    /// image this starts at zero. Pixel accessors always take local indices.
    pub fn logical_frame_range(&self) -> Result<Range<usize>, DicosError> {
        Ok(self.frame_span()?.local)
    }

    pub(crate) fn validate_concatenation_part(&self) -> Result<(), DicosError> {
        use tag::*;
        if !self.contains(CONCATENATION_UID) {
            if [
                IN_CONCATENATION_NUMBER,
                IN_CONCATENATION_TOTAL_NUMBER,
                CONCATENATION_FRAME_OFFSET_NUMBER,
                TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION,
            ]
            .iter()
            .any(|&key| self.contains(key))
            {
                return Err(invalid(CONCATENATION_UID, "missing concatenation UID"));
            }
            return Ok(());
        }
        let uid = required_uid(self, CONCATENATION_UID)?;
        let source = required_uid(self, SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE)?;
        if !identities(self, uid, source)?.insert(required_uid(self, SOP_INSTANCE_UID)?) {
            return Err(invalid(SOP_INSTANCE_UID, "reused part UID"));
        }
        if integer(self, NUMBER_OF_FRAMES)? <= 0
            || !self.contains(SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        {
            return Err(invalid(
                CONCATENATION_UID,
                "expected multi-frame image with functional groups",
            ));
        }
        let part = number(self, IN_CONCATENATION_NUMBER, Vr::US)?;
        let offset = number(self, CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL)?;
        if part == 0 || (part == 1) != (offset == 0) || offset < part - 1 {
            return Err(invalid(
                IN_CONCATENATION_NUMBER,
                "part number and frame offset disagree",
            ));
        }
        let span = self.frame_span()?;
        if self.contains(IN_CONCATENATION_TOTAL_NUMBER) {
            let parts = number(self, IN_CONCATENATION_TOTAL_NUMBER, Vr::US)?;
            if parts < 2 || parts < part {
                return Err(invalid(IN_CONCATENATION_TOTAL_NUMBER, "invalid part count"));
            }
            if let Some(total) = span.total {
                let remaining = total - span.local.end;
                if remaining < (parts - part) as usize || (parts == part && remaining != 0) {
                    return Err(invalid(
                        TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION,
                        "frame count inconsistent with remaining parts",
                    ));
                }
            }
        }
        Ok(())
    }
}
