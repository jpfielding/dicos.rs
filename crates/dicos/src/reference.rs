//! SOP and image references and the Common Instance Reference Module (PS3.3 §§10.8, 10.3 and C.12.2).
use crate::attributes::positive_is;
use crate::modality::invalid;
use crate::uid::{check_uid, required_uid};
use crate::{tag, Dataset, DicosError, Element, Tag, Value, Vr};

/// One reference sequence item. Empty lists omit the corresponding selector.
/// Frame numbers are one-based, unlike the zero-based pixel accessors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SopReference<'a> {
    pub class_uid: &'a str,
    pub instance_uid: &'a str,
    pub frame_numbers: Vec<u32>,
    pub segment_numbers: Vec<u16>,
}

impl<'a> SopReference<'a> {
    /// Reference the entire instance using the dataset identifiers.
    pub fn from_target(target: &'a Dataset) -> Result<Self, DicosError> {
        let reference = Self {
            class_uid: required_uid(target, tag::SOP_CLASS_UID)?,
            instance_uid: required_uid(target, tag::SOP_INSTANCE_UID)?,
            frame_numbers: Vec::new(),
            segment_numbers: Vec::new(),
        };
        reference.check()?;
        Ok(reference)
    }

    fn check(&self) -> Result<(), DicosError> {
        check_uid(tag::REFERENCED_SOP_CLASS_UID, self.class_uid)?;
        check_uid(tag::REFERENCED_SOP_INSTANCE_UID, self.instance_uid)?;
        if self.class_uid == self.instance_uid {
            return Err(invalid(
                tag::REFERENCED_SOP_INSTANCE_UID,
                "class and instance UIDs must differ",
            ));
        }
        if self
            .frame_numbers
            .iter()
            .any(|&n| n == 0 || n > i32::MAX as u32)
        {
            return Err(invalid(
                tag::REFERENCED_FRAME_NUMBER,
                "frame number outside positive IS range",
            ));
        }
        Ok(())
    }

    /// Check both UIDs and any frame and segment selectors against a target's
    /// metadata. Does not read pixels or enforce IOD-specific relationships.
    pub fn validate_target(&self, target: &Dataset) -> Result<(), DicosError> {
        self.check()?;
        if self.class_uid != required_uid(target, tag::SOP_CLASS_UID)? {
            return Err(invalid(
                tag::REFERENCED_SOP_CLASS_UID,
                "target class differs",
            ));
        }
        if self.instance_uid != required_uid(target, tag::SOP_INSTANCE_UID)? {
            return Err(invalid(
                tag::REFERENCED_SOP_INSTANCE_UID,
                "target instance differs",
            ));
        }
        if !self.frame_numbers.is_empty() {
            let count = match target.get(tag::NUMBER_OF_FRAMES) {
                None => 1,
                Some(Element {
                    vr: Vr::IS,
                    value: Value::Str(s),
                    ..
                }) => positive_is(tag::NUMBER_OF_FRAMES, s)?,
                _ => {
                    return Err(invalid(
                        tag::NUMBER_OF_FRAMES,
                        "expected one integer string",
                    ))
                }
            };
            if self.frame_numbers.iter().any(|&n| n > count) {
                return Err(invalid(
                    tag::REFERENCED_FRAME_NUMBER,
                    "frame outside target",
                ));
            }
        }
        if !self.segment_numbers.is_empty() {
            let items = target
                .get_sequence(tag::SEGMENT_SEQUENCE)
                .ok_or_else(|| invalid(tag::SEGMENT_SEQUENCE, "missing target segments"))?;
            let mut numbers = std::collections::HashSet::new();
            for item in items {
                let Some(Element {
                    vr: Vr::US,
                    value: Value::U16(n),
                    ..
                }) = item.get(tag::SEGMENT_NUMBER)
                else {
                    return Err(invalid(tag::SEGMENT_NUMBER, "expected one segment number"));
                };
                if !numbers.insert(*n) {
                    return Err(invalid(tag::SEGMENT_NUMBER, "duplicate target segment"));
                }
            }
            if self.segment_numbers.iter().any(|n| !numbers.contains(n)) {
                return Err(invalid(
                    tag::REFERENCED_SEGMENT_NUMBER,
                    "segment absent from target",
                ));
            }
        }
        Ok(())
    }
}

impl Dataset {
    /// Read the reference on this sequence item, preserving selector order.
    pub fn sop_reference(&self) -> Result<SopReference<'_>, DicosError> {
        let key = tag::REFERENCED_FRAME_NUMBER;
        let mut frame_numbers = Vec::new();
        if self.contains(key) {
            for value in crate::attributes::text_parts(self, key, Vr::IS)? {
                frame_numbers.push(positive_is(key, value)?);
            }
            if frame_numbers.is_empty() {
                return Err(invalid(key, "expected frame numbers as IS"));
            }
        }
        let key = tag::REFERENCED_SEGMENT_NUMBER;
        let segment_numbers = match self.get(key) {
            None => Vec::new(),
            Some(Element {
                vr: Vr::US,
                value: Value::U16(n),
                ..
            }) => vec![*n],
            Some(Element {
                vr: Vr::US,
                value: Value::U16s(ns),
                ..
            }) if !ns.is_empty() => ns.clone(),
            _ => return Err(invalid(key, "expected segment numbers as US")),
        };
        let reference = SopReference {
            class_uid: required_uid(self, tag::REFERENCED_SOP_CLASS_UID)?,
            instance_uid: required_uid(self, tag::REFERENCED_SOP_INSTANCE_UID)?,
            frame_numbers,
            segment_numbers,
        };
        reference.check()?;
        Ok(reference)
    }

    /// Replace the reference on this item, retaining purpose codes and other
    /// attributes. Empty selector lists remove any previous selectors.
    pub fn set_sop_reference(&mut self, reference: &SopReference<'_>) -> Result<(), DicosError> {
        reference.check()?;
        self.put_string(tag::REFERENCED_SOP_CLASS_UID, Vr::UI, reference.class_uid);
        self.put_string(
            tag::REFERENCED_SOP_INSTANCE_UID,
            Vr::UI,
            reference.instance_uid,
        );
        let key = tag::REFERENCED_FRAME_NUMBER;
        self.remove(key);
        match reference.frame_numbers.as_slice() {
            [] => {}
            [n] => self.put_string(key, Vr::IS, n.to_string()),
            ns => self.insert(Element::new(
                key,
                Vr::IS,
                Value::Strings(ns.iter().map(u32::to_string).collect()),
            )),
        }
        let key = tag::REFERENCED_SEGMENT_NUMBER;
        self.remove(key);
        match reference.segment_numbers.as_slice() {
            [] => {}
            [n] => self.put_u16(key, Vr::US, *n),
            ns => self.insert(Element::new(key, Vr::US, Value::U16s(ns.to_vec()))),
        }
        Ok(())
    }
}

/// One whole instance in the Common Instance Reference Module (PS3.3 C.12.2).
/// Frame and segment selections belong on the original image references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommonInstanceReference<'a> {
    pub study_uid: &'a str,
    pub series_uid: &'a str,
    pub class_uid: &'a str,
    pub instance_uid: &'a str,
}

impl<'a> CommonInstanceReference<'a> {
    /// Borrow all four identifiers from the referenced dataset.
    pub fn from_target(target: &'a Dataset) -> Result<Self, DicosError> {
        let sop = SopReference::from_target(target)?;
        let reference = Self {
            study_uid: required_uid(target, tag::STUDY_INSTANCE_UID)?,
            series_uid: required_uid(target, tag::SERIES_INSTANCE_UID)?,
            class_uid: sop.class_uid,
            instance_uid: sop.instance_uid,
        };
        check_hierarchy(reference.study_uid, std::slice::from_ref(&reference))?;
        Ok(reference)
    }

    /// Check the referenced instance and its enclosing series and study.
    pub fn validate_target(&self, target: &Dataset) -> Result<(), DicosError> {
        check_hierarchy(self.study_uid, std::slice::from_ref(self))?;
        if self.study_uid != required_uid(target, tag::STUDY_INSTANCE_UID)? {
            return Err(invalid(tag::STUDY_INSTANCE_UID, "target study differs"));
        }
        if self.series_uid != required_uid(target, tag::SERIES_INSTANCE_UID)? {
            return Err(invalid(tag::SERIES_INSTANCE_UID, "target series differs"));
        }
        self.sop_reference().validate_target(target)
    }

    /// The SOP Instance Reference Macro without image selectors.
    pub fn sop_reference(&self) -> SopReference<'a> {
        SopReference {
            class_uid: self.class_uid,
            instance_uid: self.instance_uid,
            frame_numbers: Vec::new(),
            segment_numbers: Vec::new(),
        }
    }
}

// PS3.5 §9. A UID must identify the same entity across the entire list.
#[derive(Clone, Copy, PartialEq)]
enum Role<'a> {
    Study,
    Series(&'a str),
    Class,
    Instance { series: &'a str, class: &'a str },
}

fn check_hierarchy<'a>(
    study: &'a str,
    refs: &[CommonInstanceReference<'a>],
) -> Result<(), DicosError> {
    let mut seen = std::collections::HashMap::from([(study, Role::Study)]);
    for r in refs {
        for (key, uid, role) in [
            (tag::STUDY_INSTANCE_UID, r.study_uid, Role::Study),
            (
                tag::SERIES_INSTANCE_UID,
                r.series_uid,
                Role::Series(r.study_uid),
            ),
            (tag::REFERENCED_SOP_CLASS_UID, r.class_uid, Role::Class),
            (
                tag::REFERENCED_SOP_INSTANCE_UID,
                r.instance_uid,
                Role::Instance {
                    series: r.series_uid,
                    class: r.class_uid,
                },
            ),
        ] {
            if seen.insert(uid, role).is_some_and(|old| old != role) {
                return Err(invalid(
                    key,
                    "conflicting UID in instance reference hierarchy",
                ));
            }
        }
    }
    Ok(())
}

fn required_items(ds: &Dataset, key: Tag) -> Result<&[Dataset], DicosError> {
    crate::dimensions::sequence(ds, key)?
        .filter(|items| !items.is_empty())
        .ok_or_else(|| invalid(key, "expected one or more reference items"))
}

fn read_series<'a>(
    ds: &'a Dataset,
    study_uid: &'a str,
    out: &mut Vec<CommonInstanceReference<'a>>,
) -> Result<(), DicosError> {
    for series in required_items(ds, tag::REFERENCED_SERIES_SEQUENCE)? {
        let series_uid = required_uid(series, tag::SERIES_INSTANCE_UID)?;
        for item in required_items(series, tag::REFERENCED_INSTANCE_SEQUENCE)? {
            out.push(CommonInstanceReference {
                study_uid,
                series_uid,
                class_uid: required_uid(item, tag::REFERENCED_SOP_CLASS_UID)?,
                instance_uid: required_uid(item, tag::REFERENCED_SOP_INSTANCE_UID)?,
            });
        }
    }
    Ok(())
}

impl Dataset {
    /// Read PS3.3 C.12.2, returning local references first and preserving
    /// item order within each sequence. Only use this with that module.
    pub fn common_instance_references(
        &self,
    ) -> Result<Vec<CommonInstanceReference<'_>>, DicosError> {
        let other = tag::STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE;
        let mut refs = Vec::new();
        if !self.contains(tag::REFERENCED_SERIES_SEQUENCE) && !self.contains(other) {
            return Ok(refs);
        }
        let study = required_uid(self, tag::STUDY_INSTANCE_UID)?;
        if self.contains(tag::REFERENCED_SERIES_SEQUENCE) {
            read_series(self, study, &mut refs)?;
        }
        if self.contains(other) {
            for item in required_items(self, other)? {
                let uid = required_uid(item, tag::STUDY_INSTANCE_UID)?;
                if uid == study {
                    return Err(invalid(other, "current study listed as another study"));
                }
                read_series(item, uid, &mut refs)?;
            }
        }
        check_hierarchy(study, &refs)?;
        Ok(refs)
    }

    /// Replace both Common Instance Reference sequences, including their
    /// item metadata. Groups are sorted by UID. Instances retain first-seen
    /// order within a series. Empty input removes both sequences.
    pub fn set_common_instance_references(
        &mut self,
        refs: &[CommonInstanceReference<'_>],
    ) -> Result<(), DicosError> {
        use std::collections::{BTreeMap, HashSet};
        let local = tag::REFERENCED_SERIES_SEQUENCE;
        let other = tag::STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE;
        if refs.is_empty() {
            self.remove(local);
            self.remove(other);
            return Ok(());
        }
        let study = required_uid(self, tag::STUDY_INSTANCE_UID)?;
        check_hierarchy(study, refs)?;
        let mut studies = BTreeMap::<_, BTreeMap<_, Vec<Dataset>>>::new();
        let mut seen = HashSet::new();
        for r in refs {
            if !seen.insert(r.instance_uid) {
                continue;
            }
            check_uid(tag::STUDY_INSTANCE_UID, r.study_uid)?;
            check_uid(tag::SERIES_INSTANCE_UID, r.series_uid)?;
            let mut item = Dataset::new();
            item.set_sop_reference(&r.sop_reference())?;
            studies
                .entry(r.study_uid)
                .or_default()
                .entry(r.series_uid)
                .or_default()
                .push(item);
        }
        let mut same = Vec::new();
        let mut others = Vec::new();
        for (uid, series) in studies {
            let items = series
                .into_iter()
                .map(|(id, instances)| {
                    let mut item = Dataset::new();
                    item.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, id);
                    item.put_sequence(tag::REFERENCED_INSTANCE_SEQUENCE, instances);
                    item
                })
                .collect();
            if uid == study {
                same = items;
            } else {
                let mut item = Dataset::new();
                item.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, uid);
                item.put_sequence(local, items);
                others.push(item);
            }
        }
        for (key, items) in [(local, same), (other, others)] {
            if items.is_empty() {
                self.remove(key);
            } else {
                self.put_sequence(key, items);
            }
        }
        Ok(())
    }
}
