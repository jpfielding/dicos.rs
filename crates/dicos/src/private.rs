//! Private creator reservations are local to one dataset (PS3.5 §7.8).
use crate::{modality::invalid, Dataset, DicosError, Element, Tag, Value, Vr};
use std::collections::BTreeSet;

mod definitions;
pub(crate) use definitions::Definitions;

impl Tag {
    /// Whether this tag reserves a private block in its group.
    pub fn is_private_creator(self) -> bool {
        valid_group(self.group) && (0x10..=0xff).contains(&self.element)
    }
}

fn valid_group(group: u16) -> bool {
    group & 1 != 0 && (9..0xffff).contains(&group)
}

pub(crate) fn creator_name(key: Tag, name: &str) -> Result<&str, DicosError> {
    if name.len() > 64
        || name.trim().is_empty()
        || !name.bytes().all(|b| (32..=126).contains(&b) && b != b'\\')
    {
        return Err(invalid(
            key,
            "expected one nonempty default-repertoire private creator",
        ));
    }
    Ok(name.trim())
}

fn reservation(elem: &Element) -> Result<&str, DicosError> {
    match (&elem.vr, &elem.value) {
        (Vr::LO, Value::Str(name)) => creator_name(elem.tag, name),
        (Vr::LO, Value::Strings(names)) if names.len() == 1 => creator_name(elem.tag, &names[0]),
        _ => Err(invalid(elem.tag, "expected a single LO private creator")),
    }
}

impl Dataset {
    // Do not pick an arbitrary owner when the same name reserves two blocks.
    fn private_block(&self, group: u16, name: &str) -> Result<Option<u16>, DicosError> {
        let first = Tag::new(group, 0x10);
        if !valid_group(group) {
            return Err(invalid(first, "invalid private group"));
        }
        let name = creator_name(first, name)?;
        let mut found = None;
        for elem in self
            .group_elements(group)
            .take_while(|e| e.tag.element <= 0xff)
        {
            if elem.tag.is_private_creator() && reservation(elem)? == name {
                if found.is_some() {
                    return Err(invalid(elem.tag, "duplicate private creator"));
                }
                found = Some(elem.tag.element);
            }
        }
        Ok(found)
    }

    /// Look up a private element by creator and low byte within this dataset.
    /// Each sequence item has its own reservations. Missing creators or values
    /// return `Ok(None)`. Invalid or ambiguous reservations return an error.
    pub fn get_private(
        &self,
        group: u16,
        creator: &str,
        offset: u8,
    ) -> Result<Option<&Element>, DicosError> {
        let block = self.private_block(group, creator)?;
        Ok(block.and_then(|b| self.get(Tag::new(group, b << 8 | u16::from(offset)))))
    }

    /// Insert or replace a private element, returning its assigned tag.
    /// Reuses the creator's block or reserves the first free block. Never
    /// adopts orphaned values from an unreserved block. As with [Self::insert],
    /// the caller supplies the VR and matching value.
    pub fn put_private(
        &mut self,
        group: u16,
        creator: &str,
        offset: u8,
        vr: Vr,
        value: Value,
    ) -> Result<Tag, DicosError> {
        let block = match self.private_block(group, creator)? {
            Some(block) => block,
            None => {
                let mut used = [false; 256];
                for e in self.group_elements(group) {
                    if e.tag.is_private_creator() {
                        used[e.tag.element as usize] = true;
                    } else if e.tag.element >= 0x1000 {
                        used[(e.tag.element >> 8) as usize] = true;
                    }
                }
                let block = (0x10..=0xff)
                    .find(|&b| !used[b as usize])
                    .ok_or_else(|| invalid(Tag::new(group, 0x10), "no free private blocks"))?;
                self.put_string(Tag::new(group, block), Vr::LO, creator.trim());
                block
            }
        };
        let key = Tag::new(group, block << 8 | u16::from(offset));
        self.insert(Element::new(key, vr, value));
        Ok(key)
    }

    pub(crate) fn validate_private_blocks(
        &self,
        definitions: &Definitions,
    ) -> Result<(), DicosError> {
        let mut names = BTreeSet::new();
        for elem in self.iter().filter(|e| e.tag.is_private()) {
            let key = elem.tag;
            if !valid_group(key.group) {
                return Err(invalid(key, "reserved private group"));
            }
            match key.element {
                0 => (), // Retired group length, not part of a private block.
                0x10..=0xff => {
                    if !names.insert((key.group, reservation(elem)?)) {
                        return Err(invalid(key, "duplicate private creator"));
                    }
                }
                0x1000..=0xffff => {
                    definitions.check(self, elem)?;
                    if !self.contains(Tag::new(key.group, key.element >> 8)) {
                        return Err(invalid(key, "missing private creator in this dataset"));
                    }
                }
                _ => return Err(invalid(key, "reserved private element number")),
            }
        }
        Ok(())
    }
}
