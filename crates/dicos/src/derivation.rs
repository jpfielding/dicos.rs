//! Image derivation metadata (PS3.3 C.12.4, C.7.6.1.1.5 and C.7.6.16.2.6).
use crate::{
    attributes::{text_parts, valid_text},
    dimensions::{sequence, take_items},
    modality::{invalid, single},
    tag,
    uid::{check_uid, required_uid},
    CodeValue, CodedEntry, Dataset, DicosError, Element, SopReference, Tag, Value, Vr,
};

fn optional_items(ds: &Dataset, key: Tag) -> Result<&[Dataset], DicosError> {
    match sequence(ds, key)? {
        Some([]) => Err(invalid(key, "expected one or more items")),
        Some(items) => Ok(items),
        None => Ok(&[]),
    }
}

fn source(item: &Dataset) -> Result<SopReference<'_>, DicosError> {
    let purpose = tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE;
    if let Some(items) = sequence(item, purpose)? {
        let [code] = items else {
            return Err(invalid(purpose, "expected exactly one purpose"));
        };
        code.validate_code_item()?;
    }
    let spatial = tag::SPATIAL_LOCATIONS_PRESERVED;
    if item.contains(spatial) {
        match single(item, spatial, Vr::CS)? {
            "" | "YES" | "NO" => {}
            "REORIENTED_ONLY" => {
                let key = tag::PATIENT_ORIENTATION;
                let mut axes = text_parts(item, key, Vr::CS)?;
                for _ in 0..2 {
                    if !axes
                        .next()
                        .is_some_and(|s| !s.trim().is_empty() && valid_text(Vr::CS, s))
                    {
                        return Err(invalid(key, "expected both source orientation axes"));
                    }
                }
                if axes.next().is_some() {
                    return Err(invalid(key, "expected two source orientation axes"));
                }
            }
            _ => return Err(invalid(spatial, "unknown spatial preservation value")),
        }
    }
    item.sop_reference()
}

impl Dataset {
    /// Source Image Sequence references in recorded order, including selectors.
    /// Use this on the image or on an individual Derivation Image Sequence item.
    /// Both an absent sequence and an empty sequence yield an empty list.
    /// Checked file I/O enforces the different cardinalities in these contexts.
    pub fn source_image_references(&self) -> Result<Vec<SopReference<'_>>, DicosError> {
        sequence(self, tag::SOURCE_IMAGE_SEQUENCE)?
            .unwrap_or_default()
            .iter()
            .map(source)
            .collect()
    }

    /// Borrow the Derivation Image Sequence for a zero-based frame.
    /// None means no group was recorded. An explicitly empty sequence
    /// returns `Some(&[])`. Source frame numbers inside items are one-based.
    pub fn frame_derivations(&self, frame: usize) -> Result<Option<&[Dataset]>, DicosError> {
        let items = self.functional_group(frame, tag::DERIVATION_IMAGE_SEQUENCE)?;
        if let Some(items) = items {
            self.validate_frame_derivations(items)?;
        }
        Ok(items)
    }

    pub(crate) fn validate_frame_derivations(&self, items: &[Dataset]) -> Result<(), DicosError> {
        // Table C.7.6.16-7 exempts legacy converted enhanced CT, MR and PET
        // from supplying the two codes. The source sequence remains Type 2.
        let legacy = matches!(
            self.get_string(tag::SOP_CLASS_UID),
            Some(
                "1.2.840.10008.5.1.4.1.1.2.2"
                    | "1.2.840.10008.5.1.4.1.1.4.4"
                    | "1.2.840.10008.5.1.4.1.1.128.1"
            )
        );
        for item in items {
            let key = tag::DERIVATION_CODE_SEQUENCE;
            let codes = optional_items(item, key)?;
            if !legacy && codes.is_empty() {
                return Err(invalid(key, "missing frame derivation code"));
            }
            for code in codes {
                code.validate_code_item()?;
            }
            let key = tag::SOURCE_IMAGE_SEQUENCE;
            let sources = sequence(item, key)?
                .ok_or_else(|| invalid(key, "missing frame source sequence"))?;
            for reference in sources {
                let purpose = tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE;
                if !legacy && !reference.contains(purpose) {
                    return Err(invalid(purpose, "missing frame source purpose"));
                }
                source(reference)?;
            }
        }
        Ok(())
    }

    /// Replace the derivation lists for all frames in storage order.
    /// Identical lists are stored once in the shared group. An empty list
    /// records an explicit empty sequence. Other functional groups are retained.
    pub fn set_frame_derivations(&mut self, mut rows: Vec<Vec<Dataset>>) -> Result<(), DicosError> {
        let count = self.frame_count_for_groups()?;
        if count != rows.len() || count > i32::MAX as usize || !self.pixel_count_matches(count) {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "expected one derivation list per frame",
            ));
        }
        let group = tag::DERIVATION_IMAGE_SEQUENCE;
        for (index, row) in rows.iter().enumerate() {
            self.functional_group(index, group)?;
            self.validate_frame_derivations(row)?;
            for item in row {
                item.validate_standard_attributes()?;
            }
        }

        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let mut common = take_items(self, shared).pop().unwrap_or_default();
        let mut frames = take_items(self, local);
        if rows.iter().all(|row| *row == rows[0]) {
            common.put_sequence(group, rows.pop().unwrap());
            for frame in &mut frames {
                frame.remove(group);
            }
        } else {
            common.remove(group);
            frames.resize_with(count, Dataset::new);
            for (frame, row) in frames.iter_mut().zip(rows) {
                frame.put_sequence(group, row);
            }
        }
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, count.to_string());
        self.put_sequence(shared, vec![common]);
        if !frames.is_empty() {
            self.put_sequence(local, frames);
        }
        Ok(())
    }

    pub(crate) fn validate_derivation(&self) -> Result<(), DicosError> {
        for item in optional_items(self, tag::SOURCE_IMAGE_SEQUENCE)? {
            source(item)?;
        }
        for code in optional_items(self, tag::DERIVATION_CODE_SEQUENCE)? {
            code.validate_code_item()?;
        }
        Ok(())
    }

    /// Record a newly encoded lossy copy of an existing image. Call after a
    /// successful lossy encode while the predecessor's identity is still set.
    /// Preserves the second and later Image Type values and prior source items.
    /// Supply a globally unique instance UID. No pixels are copied or encoded.
    pub fn record_lossy_derivation(&mut self, new_instance_uid: &str) -> Result<(), DicosError> {
        let key = tag::SOP_INSTANCE_UID;
        check_uid(key, new_instance_uid)?;
        let previous = SopReference::from_target(self)?;
        if self.has_lossy_compression()? != Some(true) {
            return Err(invalid(
                tag::LOSSY_IMAGE_COMPRESSION,
                "expected recorded lossy compression",
            ));
        }
        for field in [
            tag::SOP_CLASS_UID,
            key,
            tag::STUDY_INSTANCE_UID,
            tag::SERIES_INSTANCE_UID,
            tag::FRAME_OF_REFERENCE_UID,
            tag::IMPLEMENTATION_CLASS_UID,
            tag::TRANSFER_SYNTAX_UID,
        ] {
            if self.contains(field) && required_uid(self, field)? == new_instance_uid {
                return Err(invalid(key, "expected a new instance UID"));
            }
        }
        let media = tag::MEDIA_STORAGE_SOP_INSTANCE_UID;
        if self.contains(media) && required_uid(self, media)? != previous.instance_uid {
            return Err(invalid(media, "file and dataset identifiers disagree"));
        }
        let class = tag::MEDIA_STORAGE_SOP_CLASS_UID;
        if self.contains(class) && required_uid(self, class)? != previous.class_uid {
            return Err(invalid(class, "file and dataset classes disagree"));
        }

        let image_type = tag::IMAGE_TYPE;
        let mut values: Vec<_> = text_parts(self, image_type, Vr::CS)?
            .map(str::to_owned)
            .collect();
        if values.len() < 2
            || !matches!(values[0].trim(), "ORIGINAL" | "DERIVED")
            || !matches!(values[1].trim(), "PRIMARY" | "SECONDARY")
            || values.iter().any(|s| !valid_text(Vr::CS, s))
        {
            return Err(invalid(image_type, "expected an existing valid Image Type"));
        }
        values[0] = "DERIVED".into();
        self.validate_derivation()?;
        for item in optional_items(self, tag::SOURCE_IMAGE_SEQUENCE)? {
            if required_uid(item, tag::REFERENCED_SOP_INSTANCE_UID)? == new_instance_uid {
                return Err(invalid(key, "cannot reuse a source instance UID"));
            }
        }
        let mut item = Dataset::new();
        item.set_sop_reference(&previous)?;
        let mut code = Dataset::new();
        code.set_coded_entry(&CodedEntry {
            value: CodeValue::Short("113040"),
            scheme: Some("DCM"),
            version: None,
            meaning: "Lossy Compression",
        })?;

        for (key, entry) in [
            (tag::SOURCE_IMAGE_SEQUENCE, item),
            (tag::DERIVATION_CODE_SEQUENCE, code),
        ] {
            let mut history = take_items(self, key);
            history.push(entry);
            self.put_sequence(key, history);
        }
        self.insert(Element::new(image_type, Vr::CS, Value::Strings(values)));
        self.put_string(tag::LOSSY_IMAGE_COMPRESSION, Vr::CS, "01");
        self.put_string(key, Vr::UI, new_instance_uid);
        if self.contains(media) {
            self.put_string(media, Vr::UI, new_instance_uid);
        }
        for key in [
            tag::INSTANCE_CREATION_DATE,
            tag::INSTANCE_CREATION_TIME,
            tag::INSTANCE_CREATOR_UID,
        ] {
            self.remove(key);
        }
        Ok(())
    }
}
