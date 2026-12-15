//! Multi-frame functional groups and dimension indices (PS3.3 C.7.6.16–17).
use crate::{tag, Dataset, DicosError, Element, Tag, Value, Vr};

/// One logical coordinate of a frame, in Dimension Index Sequence order.
/// The ordinal is independent of the value of the referenced attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDimension<'a> {
    /// One-based logical index from Dimension Index Values.
    pub index: u32,
    /// Tag referenced by Dimension Index Pointer.
    pub pointer: Tag,
    /// Functional group containing the referenced attribute, if specified.
    pub functional_group: Option<Tag>,
    /// Dimension organization to which this coordinate belongs.
    pub organization_uid: &'a str,
    /// Optional Dimension Description Label.
    pub label: Option<&'a str>,
    /// Creator identifying the private block of the dimension pointer.
    pub private_creator: Option<&'a str>,
    /// Creator identifying the private block of the functional group.
    pub functional_group_private_creator: Option<&'a str>,
}

impl FrameDimension<'_> {
    /// Borrow the elements indexed in a zero-based frame. A pointer to a
    /// whole functional group returns the SQ element itself. Otherwise
    /// return present attributes in group item order, including empty
    /// values. A missing group or attribute yields no elements.
    ///
    /// Private blocks are resolved separately in each sequence item.
    /// The logical index is never used as an item or frame number.
    pub fn elements(self, image: &Dataset, frame: usize) -> Result<Vec<&Element>, DicosError> {
        if self.pointer.is_private() != self.private_creator.is_some()
            || self.functional_group.is_some_and(Tag::is_private)
                != self.functional_group_private_creator.is_some()
        {
            return Err(invalid(
                self.pointer,
                "dimension pointers and private creators disagree",
            ));
        }
        let key = self.functional_group.unwrap_or(self.pointer);
        let creator = if self.functional_group.is_some() {
            self.functional_group_private_creator
        } else {
            self.private_creator
        };
        let Some(group) = image.group_element(frame, key, creator)? else {
            return Ok(Vec::new());
        };
        let items = sequence_items(group)?;
        if self.functional_group.is_none() {
            return Ok(vec![group]);
        }
        let mut elements = Vec::new();
        for item in items {
            if let Some(element) = lookup(item, self.pointer, self.private_creator)? {
                elements.push(element);
            }
        }
        Ok(elements)
    }
}

fn lookup<'a>(
    item: &'a Dataset,
    key: Tag,
    creator: Option<&str>,
) -> Result<Option<&'a Element>, DicosError> {
    match creator {
        Some(name) => item.get_private(key.group, name, key.element as u8),
        None => Ok(item.get(key)),
    }
}

/// One column of explicit frame indices, in stored frame order.
/// The caller assigns the logical ordinals across the whole organization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DimensionIndex<'a> {
    pub organization_uid: &'a str,
    pub pointer: Tag,
    /// Omit when the pointer identifies the functional group itself.
    pub functional_group: Option<Tag>,
    pub label: Option<&'a str>,
    pub private_creator: Option<&'a str>,
    pub functional_group_private_creator: Option<&'a str>,
    /// One positive ordinal per frame.
    pub values: &'a [u32],
}

impl<'a> DimensionIndex<'a> {
    /// Define a dimension using public tags, without a description label.
    pub fn new(
        organization_uid: &'a str,
        pointer: Tag,
        functional_group: Option<Tag>,
        values: &'a [u32],
    ) -> Self {
        Self {
            organization_uid,
            pointer,
            functional_group,
            values,
            label: None,
            private_creator: None,
            functional_group_private_creator: None,
        }
    }

    fn definition(&self, count: usize) -> Result<Dataset, DicosError> {
        crate::uid::check_uid(tag::DIMENSION_ORGANIZATION_UID, self.organization_uid)?;
        if self.values.len() != count || self.values.contains(&0) {
            return Err(invalid(
                tag::DIMENSION_INDEX_VALUES,
                "expected one positive index per frame",
            ));
        }
        let mut item = Dataset::new();
        item.put_string(
            tag::DIMENSION_ORGANIZATION_UID,
            Vr::UI,
            self.organization_uid,
        );
        item.put_tag(tag::DIMENSION_INDEX_POINTER, self.pointer);
        if let Some(group) = self.functional_group {
            item.put_tag(tag::FUNCTIONAL_GROUP_POINTER, group);
        }
        for (key, creator) in [
            (tag::DIMENSION_INDEX_PRIVATE_CREATOR, self.private_creator),
            (
                tag::FUNCTIONAL_GROUP_PRIVATE_CREATOR,
                self.functional_group_private_creator,
            ),
        ] {
            if let Some(name) = creator {
                item.put_string(key, Vr::LO, crate::private::creator_name(key, name)?);
            }
        }
        pointers(&item)?;
        if let Some(label) = self.label {
            put_label(&mut item, tag::DIMENSION_DESCRIPTION_LABEL, label)?;
        }
        Ok(item)
    }
}

fn put_label(item: &mut Dataset, key: Tag, label: &str) -> Result<(), DicosError> {
    if label.contains('\\') || !crate::attributes::valid_text(Vr::LO, label) {
        return Err(invalid(key, "expected a single LO value"));
    }
    item.put_string(key, Vr::LO, label);
    Ok(())
}

fn pointers(item: &Dataset) -> Result<(Tag, Option<Tag>), DicosError> {
    let read = |key| {
        item.get_tag(key)
            .filter(|_| item.get(key).is_some_and(|e| e.vr == Vr::AT))
            .ok_or_else(|| invalid(key, "expected one attribute tag"))
    };
    let pointer = read(tag::DIMENSION_INDEX_POINTER)?;
    if matches!(
        pointer,
        tag::FRAME_CONTENT_SEQUENCE | tag::DIMENSION_INDEX_VALUES
    ) {
        return Err(invalid(
            tag::DIMENSION_INDEX_POINTER,
            "cannot index frame content or dimension index values",
        ));
    }
    let key = tag::FUNCTIONAL_GROUP_POINTER;
    let group = item.contains(key).then(|| read(key)).transpose()?;
    if group == Some(pointer) {
        return Err(invalid(key, "omit when indexing the group itself"));
    }
    for (key, target) in [
        (tag::DIMENSION_INDEX_PRIVATE_CREATOR, Some(pointer)),
        (tag::FUNCTIONAL_GROUP_PRIVATE_CREATOR, group),
    ] {
        if target.is_some_and(Tag::is_private) {
            crate::private::creator_name(key, crate::modality::single(item, key, Vr::LO)?)?;
        } else if item.contains(key) {
            return Err(invalid(key, "unexpected creator without a private pointer"));
        }
    }
    Ok((pointer, group))
}

// Validate the definitions once per instance, independently of frame order.
fn dimension_count(ds: &Dataset, full: bool) -> Result<usize, DicosError> {
    let key = tag::DIMENSION_ORGANIZATION_SEQUENCE;
    let uid = tag::DIMENSION_ORGANIZATION_UID;
    let mut organizations = std::collections::BTreeSet::new();
    for item in sequence(ds, key)?.unwrap_or_default() {
        organizations.insert(crate::uid::required_uid(item, uid)?);
    }
    if organizations.is_empty() {
        return Err(invalid(key, "expected at least one dimension organization"));
    }
    let key = tag::DIMENSION_INDEX_SEQUENCE;
    let definitions = match sequence(ds, key)? {
        None if full => return Ok(0),
        None | Some([]) => return Err(invalid(key, "expected dimension definitions")),
        Some(items) => items,
    };
    for item in definitions {
        if !organizations.contains(crate::uid::required_uid(item, uid)?) {
            return Err(invalid(uid, "undeclared dimension organization"));
        }
        pointers(item)?;
    }
    Ok(definitions.len())
}

fn indices(
    content: Option<&[Dataset]>,
    dimensions: usize,
    full: bool,
) -> Result<&[u32], DicosError> {
    let key = tag::DIMENSION_INDEX_VALUES;
    let item = match content {
        None if full || dimensions == 0 => return Ok(&[]),
        Some([item]) => item,
        _ => {
            return Err(invalid(
                tag::FRAME_CONTENT_SEQUENCE,
                "expected exactly one Frame Content item",
            ))
        }
    };
    if dimensions == 0 && !item.contains(key) {
        return Ok(&[]);
    }
    item.get(key)
        .filter(|e| e.vr == Vr::UL)
        .and_then(|e| e.value.as_u32s())
        .filter(|v| dimensions != 0 && v.len() == dimensions && !v.contains(&0))
        .ok_or_else(|| invalid(key, "expected one positive UL per dimension"))
}

fn invalid(tag: Tag, reason: &str) -> DicosError {
    DicosError::InvalidValue {
        group: tag.group,
        element: tag.element,
        reason: reason.into(),
    }
}

pub(crate) fn original(ds: &Dataset, key: Tag) -> bool {
    ds.get_string(key)
        .and_then(|v| v.split('\\').next())
        .is_some_and(|s| s.trim() == "ORIGINAL")
}

pub(crate) fn sequence(ds: &Dataset, key: Tag) -> Result<Option<&[Dataset]>, DicosError> {
    ds.get(key).map(sequence_items).transpose()
}

fn sequence_items(element: &Element) -> Result<&[Dataset], DicosError> {
    match element {
        Element {
            vr: Vr::SQ,
            value: Value::Sequence(items),
            ..
        } => Ok(items),
        _ => Err(invalid(element.tag, "expected a sequence")),
    }
}

pub(crate) fn take_items(ds: &mut Dataset, key: Tag) -> Vec<Dataset> {
    match ds.remove(key).map(|e| e.value) {
        Some(Value::Sequence(items)) => items,
        _ => Vec::new(),
    }
}

impl Dataset {
    /// Check multi-frame functional groups and dimension indices
    /// (PS3.3 C.7.6.16–17) when present. Empty items are allowed. This does
    /// not check which macros a particular IOD requires or permits.
    pub fn validate_functional_groups(&self) -> Result<(), DicosError> {
        self.validate_groups_with_stacks(&mut Default::default())
    }

    pub(crate) fn validate_groups_with_stacks<'a>(
        &'a self,
        stacks: &mut crate::stack::StackPositions<'a>,
    ) -> Result<(), DicosError> {
        use crate::modality::single;
        let acquisition = self.multi_energy_ct()?;
        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let full = self.get_string(tag::DIMENSION_ORGANIZATION_TYPE) == Some("TILED_FULL");
        let dimensions = if self.contains(tag::DIMENSION_ORGANIZATION_SEQUENCE)
            || self.contains(tag::DIMENSION_INDEX_SEQUENCE)
            || self.contains(tag::DIMENSION_ORGANIZATION_TYPE)
        {
            dimension_count(self, full)?
        } else if !self.contains(shared) && !self.contains(local) {
            return Ok(());
        } else {
            0
        };
        let key = tag::NUMBER_OF_FRAMES;
        let count = crate::attributes::positive_is(key, single(self, key, Vr::IS)?)?;
        let Some([common]) = sequence(self, shared)? else {
            return Err(invalid(shared, "expected one shared item"));
        };
        let content = tag::FRAME_CONTENT_SEQUENCE;
        if common.contains(content) {
            return Err(invalid(content, "Frame Content must be per-frame"));
        }
        if let Some(items) = sequence(common, tag::DERIVATION_IMAGE_SEQUENCE)? {
            self.validate_frame_derivations(items)?;
        }
        let frames = sequence(self, local)?;
        self.validate_ct_exposures(common, frames.unwrap_or_default(), acquisition)?;
        crate::MultiEnergyCt::check_paths(acquisition, common, false)?;
        let Some(frames) = frames else {
            crate::FrameTiming::default().check_required(self, Some(common), None)?;
            if dimensions != 0 && !full {
                return Err(invalid(local, "missing dimension indices"));
            }
            return Ok(());
        };
        if frames.len() != count as usize {
            return Err(invalid(local, "expected one item per frame"));
        }
        for (i, frame) in frames.iter().enumerate() {
            crate::MultiEnergyCt::check_paths(acquisition, frame, false)?;
            let items = sequence(frame, content)?;
            indices(items, dimensions, full)?;
            let (timing, position) = match items {
                Some([item]) => (
                    crate::FrameTiming::read(item)?,
                    crate::StackPosition::read(item)?,
                ),
                _ => (crate::FrameTiming::default(), None),
            };
            timing.check_required(self, Some(common), Some(frame))?;
            if let Some(position) = position {
                stacks.record(self, i, position)?;
            } else if self.requires_temporal_stack(Some(common), Some(frame)) {
                return Err(invalid(
                    tag::STACK_ID,
                    "missing stack for Enhanced PET or functional MR",
                ));
            }
            if let Some(items) = sequence(frame, tag::DERIVATION_IMAGE_SEQUENCE)? {
                self.validate_frame_derivations(items)?;
            }
            for group in frame.iter().filter(|e| e.vr == Vr::SQ) {
                let key = group.tag;
                // A creator can occupy a different block in each item.
                let duplicate = if key.is_private() {
                    let owner = Tag::new(key.group, key.element >> 8);
                    common
                        .get_private(key.group, single(frame, owner, Vr::LO)?, key.element as u8)?
                        .is_some()
                } else {
                    common.contains(key)
                };
                if duplicate {
                    return Err(invalid(
                        key,
                        &format!("group is shared and repeated in frame {}", i + 1),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn frame_count_for_groups(&self) -> Result<usize, DicosError> {
        let count = if self.contains(tag::NUMBER_OF_FRAMES) {
            self.get_u32(tag::NUMBER_OF_FRAMES)
                .filter(|&n| n > 0)
                .ok_or_else(|| invalid(tag::NUMBER_OF_FRAMES, "expected a positive frame count"))?
                as usize
        } else {
            1
        };
        Ok(count)
    }

    pub(crate) fn pixel_count_matches(&self, count: usize) -> bool {
        if self.contains(tag::PIXEL_DATA) && self.transfer_syntax().is_jpeg_2000_mc() {
            return self.collection_boundaries().is_ok();
        }
        self.pixel_data().is_none_or(|pd| pd.num_frames() == count)
    }

    // Each row holds one set of replacement attributes per single-item group.
    // Validate every group before moving items. Keep unrelated attributes
    // and expand a shared item only when its replacements vary by frame.
    pub(crate) fn set_frame_groups<const GROUPS: usize, F: AsRef<[Element]> + PartialEq>(
        &mut self,
        groups: [Tag; GROUPS],
        rows: Vec<[F; GROUPS]>,
        clear: &[Tag],
    ) -> Result<(), DicosError> {
        let count = self.frame_count_for_groups()?;
        if count != rows.len() || count > i32::MAX as usize || !self.pixel_count_matches(count) {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "expected one set of attributes per frame",
            ));
        }
        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let existing = sequence(self, local)?.unwrap_or_default();
        let mut per_frame = [false; GROUPS];
        for (j, group) in groups.into_iter().enumerate() {
            for i in 0..count {
                if !matches!(self.functional_group(i, group)?, None | Some([_])) {
                    return Err(invalid(group, "expected exactly one item"));
                }
            }
            per_frame[j] = group == tag::FRAME_CONTENT_SEQUENCE
                || existing.iter().any(|frame| frame.contains(group))
                || rows.iter().skip(1).any(|row| row[j] != rows[0][j]);
        }
        let mut common = take_items(self, shared).pop().unwrap_or_default();
        let mut frames = take_items(self, local);
        if frames.is_empty() && per_frame.contains(&true) {
            frames.resize_with(count, Dataset::new);
        }
        for (j, group) in groups.into_iter().enumerate() {
            let mut template = take_items(&mut common, group).pop().unwrap_or_default();
            if per_frame[j] {
                for (frame, row) in frames.iter_mut().zip(&rows) {
                    let mut item = take_items(frame, group)
                        .pop()
                        .unwrap_or_else(|| template.clone());
                    for &key in clear {
                        item.remove(key);
                    }
                    for e in row[j].as_ref() {
                        item.insert(e.clone());
                    }
                    frame.put_sequence(group, vec![item]);
                }
            } else {
                for &key in clear {
                    template.remove(key);
                }
                for e in rows[0][j].as_ref() {
                    template.insert(e.clone());
                }
                common.put_sequence(group, vec![template]);
            }
        }
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, count.to_string());
        self.put_sequence(shared, vec![common]);
        if !frames.is_empty() {
            self.put_sequence(local, frames);
        }
        Ok(())
    }

    /// Replace explicit dimension definitions, their organization list and
    /// the indices in each Frame Content item. Preserves other functional
    /// group data and frame order. Set the image frames first.
    ///
    /// The caller supplies the referenced attributes and determines which
    /// values are equivalent across frames and related instances.
    pub fn set_frame_dimensions(
        &mut self,
        dimensions: &[DimensionIndex<'_>],
    ) -> Result<(), DicosError> {
        if dimensions.is_empty() || dimensions.len() > u32::MAX as usize / 4 {
            return Err(invalid(
                tag::DIMENSION_INDEX_SEQUENCE,
                "expected a nonempty dimension list fitting a UL value field",
            ));
        }
        let count = self.frame_count_for_groups()?;
        if count > i32::MAX as usize || !self.pixel_count_matches(count) {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "expected a positive IS matching Pixel Data",
            ));
        }
        let mut organizations = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut definitions = Vec::with_capacity(dimensions.len());
        for dimension in dimensions {
            definitions.push(dimension.definition(count)?);
            if seen.insert(dimension.organization_uid) {
                let mut item = Dataset::new();
                item.put_string(
                    tag::DIMENSION_ORGANIZATION_UID,
                    Vr::UI,
                    dimension.organization_uid,
                );
                organizations.push(item);
            }
        }
        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let content = tag::FRAME_CONTENT_SEQUENCE;
        if let Some(items) = sequence(self, shared)? {
            if items.len() != 1 || items[0].contains(content) {
                return Err(invalid(
                    shared,
                    "expected one shared item without Frame Content",
                ));
            }
        }
        if let Some(items) = sequence(self, local)? {
            if items.len() != count {
                return Err(invalid(local, "expected one item per frame"));
            }
            for item in items {
                if !matches!(sequence(item, content)?, None | Some([_])) {
                    return Err(invalid(content, "expected exactly one item"));
                }
            }
        }
        // All validation precedes mutation. Move the existing items to avoid
        // cloning unrelated functional groups or pixel data.
        let mut frames = match self.remove(local).map(|e| e.value) {
            Some(Value::Sequence(items)) => items,
            _ => vec![Dataset::new(); count],
        };
        for (i, frame) in frames.iter_mut().enumerate() {
            let mut item = match frame.remove(content).map(|e| e.value) {
                Some(Value::Sequence(mut items)) => items.remove(0),
                _ => Dataset::new(),
            };
            let values = dimensions.iter().map(|d| d.values[i]).collect();
            item.insert(Element::new(
                tag::DIMENSION_INDEX_VALUES,
                Vr::UL,
                Value::U32s(values),
            ));
            frame.put_sequence(content, vec![item]);
        }
        if !self.contains(shared) {
            self.put_sequence(shared, vec![Dataset::new()]);
        }
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, count.to_string());
        self.put_sequence(local, frames);
        self.put_sequence(tag::DIMENSION_ORGANIZATION_SEQUENCE, organizations);
        self.put_sequence(tag::DIMENSION_INDEX_SEQUENCE, definitions);
        Ok(())
    }

    /// Borrow a functional group for a zero-based frame. Shared groups apply
    /// to every frame. Missing groups return None, including on ordinary images.
    /// Reject ambiguous sources and inconsistent group counts.
    pub fn functional_group(
        &self,
        frame: usize,
        key: Tag,
    ) -> Result<Option<&[Dataset]>, DicosError> {
        self.group_element(frame, key, None)?
            .map(sequence_items)
            .transpose()
    }

    fn group_element(
        &self,
        frame: usize,
        key: Tag,
        creator: Option<&str>,
    ) -> Result<Option<&Element>, DicosError> {
        let count = self.frame_count_for_groups()?;
        if frame >= count {
            return Err(DicosError::Validation(format!(
                "frame index {frame} outside 0..{count}"
            )));
        }
        let shared = match sequence(self, tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)? {
            None => None,
            Some([item]) => lookup(item, key, creator)?,
            Some(_) => {
                return Err(invalid(
                    tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
                    "expected exactly one item",
                ))
            }
        };
        if key == tag::FRAME_CONTENT_SEQUENCE && shared.is_some() {
            return Err(invalid(key, "Frame Content must be per-frame"));
        }
        let Some(items) = sequence(self, tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)? else {
            return Ok(shared);
        };
        if items.len() != count {
            return Err(invalid(
                tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
                "expected one item per frame",
            ));
        }
        let local = lookup(&items[frame], key, creator)?;
        if local.is_some() && shared.is_some() {
            return Err(invalid(
                key,
                "group is present in both shared and per-frame data",
            ));
        }
        Ok(local.or(shared))
    }

    /// Read explicit dimension indices for a zero-based frame. Returns an
    /// empty vector if neither indices nor definitions are present. Does not
    /// infer implicit tile coordinates or reorder frames.
    pub fn frame_dimensions(&self, frame: usize) -> Result<Vec<FrameDimension<'_>>, DicosError> {
        let definitions = match sequence(self, tag::DIMENSION_INDEX_SEQUENCE)? {
            Some([]) => {
                return Err(invalid(
                    tag::DIMENSION_INDEX_SEQUENCE,
                    "expected dimension definitions",
                ))
            }
            items => items.unwrap_or_default(),
        };
        let values = indices(
            self.functional_group(frame, tag::FRAME_CONTENT_SEQUENCE)?,
            definitions.len(),
            self.get_string(tag::DIMENSION_ORGANIZATION_TYPE) == Some("TILED_FULL"),
        )?;
        definitions
            .iter()
            .zip(values)
            .map(|(item, &index)| {
                let (pointer, functional_group) = pointers(item)?;
                let organization_uid =
                    crate::uid::required_uid(item, tag::DIMENSION_ORGANIZATION_UID)?;
                Ok(FrameDimension {
                    index,
                    pointer,
                    functional_group,
                    organization_uid,
                    label: item.get_string(tag::DIMENSION_DESCRIPTION_LABEL),
                    private_creator: item.get_string(tag::DIMENSION_INDEX_PRIVATE_CREATOR),
                    functional_group_private_creator: item
                        .get_string(tag::FUNCTIONAL_GROUP_PRIVATE_CREATOR),
                })
            })
            .collect()
    }
}
