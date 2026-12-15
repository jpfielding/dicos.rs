//! SOP Common private data element definitions (PS3.3 C.12.1.1.7).
use super::{creator_name, reservation, valid_group};
use crate::{
    modality::{invalid, single},
    tag::*,
    Dataset, DicosError, Element, Value, Vr,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Definitions(BTreeMap<String, BTreeMap<(u16, u8), Definition>>);

struct Definition {
    vr: Vr,
    vm: Option<Count>,
    items: Option<Count>,
}

struct Count {
    min: u32,
    max: Option<u32>,
    stride: u32,
}

impl Count {
    fn read(ds: &Dataset, key: Tag) -> Result<Self, DicosError> {
        let bad = || invalid(key, "expected a fixed count or a valid count range");
        let values = ds
            .get(key)
            .filter(|e| e.vr == Vr::UL)
            .and_then(|e| e.value.as_u32s())
            .ok_or_else(bad)?;
        let (min, max, stride) = match *values {
            [n] => (n, Some(n), 1),
            [min, max] => (min, (max != 0).then_some(max), 1),
            [min, max, stride] if key == PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY => {
                (min, (max != 0).then_some(max), stride)
            }
            _ => return Err(bad()),
        };
        if stride == 0 || max.is_some_and(|n| n < min) {
            return Err(bad());
        }
        Ok(Self { min, max, stride })
    }

    fn allows(&self, count: usize) -> bool {
        let Ok(n) = u32::try_from(count) else {
            return false;
        };
        n >= self.min && self.max.is_none_or(|max| n <= max) && (n - self.min) % self.stride == 0
    }
}

fn number(ds: &Dataset, key: Tag) -> Result<u16, DicosError> {
    let elem = ds.get(key).filter(|e| e.vr == Vr::US);
    match elem.map(|e| &e.value) {
        Some(Value::U16(n)) => Ok(*n),
        Some(Value::U16s(v)) if v.len() == 1 => Ok(v[0]),
        _ => Err(invalid(key, "expected one US value")),
    }
}

fn items(ds: &Dataset, key: Tag) -> Result<&[Dataset], DicosError> {
    ds.get_sequence(key)
        .filter(|v| !v.is_empty() && ds.get(key).is_some_and(|e| e.vr == Vr::SQ))
        .ok_or_else(|| invalid(key, "expected a nonempty sequence"))
}

fn offsets(ds: &Dataset, key: Tag) -> Result<(), DicosError> {
    let bad = || invalid(key, "expected increasing offsets in 0..=255");
    let elem = ds.get(key).filter(|e| e.vr == Vr::US).ok_or_else(bad)?;
    let values = match &elem.value {
        Value::U16(n) => std::slice::from_ref(n),
        Value::U16s(v) => v,
        _ => return Err(bad()),
    };
    if !matches!(values.last(), Some(0..=255)) || values.windows(2).any(|w| w[0] >= w[1]) {
        return Err(bad());
    }
    Ok(())
}

fn check_status(block: &Dataset) -> Result<(), DicosError> {
    let key = BLOCK_IDENTIFYING_INFORMATION_STATUS;
    let status = single(block, key, Vr::CS)?;
    if !matches!(status, "SAFE" | "UNSAFE" | "MIXED") {
        return Err(invalid(key, "invalid block identifying information status"));
    }
    if status == "MIXED" || block.contains(NONIDENTIFYING_PRIVATE_ELEMENTS) {
        offsets(block, NONIDENTIFYING_PRIVATE_ELEMENTS)?;
    }
    if block.contains(DEIDENTIFICATION_ACTION_SEQUENCE) {
        for action in items(block, DEIDENTIFICATION_ACTION_SEQUENCE)? {
            offsets(action, IDENTIFYING_PRIVATE_ELEMENTS)?;
            if !matches!(
                single(action, DEIDENTIFICATION_ACTION, Vr::CS)?,
                "D" | "Z" | "X" | "U"
            ) {
                return Err(invalid(
                    DEIDENTIFICATION_ACTION,
                    "invalid deidentification action",
                ));
            }
        }
    }
    Ok(())
}

impl Definitions {
    // VR resolution runs before character set decoding. Only checked file I/O
    // requires the descriptive fields and verifies the declared counts.
    pub(crate) fn read(ds: &Dataset, checked: bool) -> Result<Self, DicosError> {
        let mut result = Self::default();
        if !ds.contains(PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE) {
            return Ok(result);
        }
        let mut keywords = BTreeSet::new();
        for block in items(ds, PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE)? {
            let group = number(block, PRIVATE_GROUP_REFERENCE)?;
            if !valid_group(group) {
                return Err(invalid(PRIVATE_GROUP_REFERENCE, "invalid private group"));
            }
            let name = creator_name(
                PRIVATE_CREATOR_REFERENCE,
                single(block, PRIVATE_CREATOR_REFERENCE, Vr::LO)?,
            )?;
            if checked {
                check_status(block)?;
            }
            if !block.contains(PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE) {
                continue;
            }
            let entries = result.0.entry(name.to_owned()).or_default();
            for def in items(block, PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE)? {
                let offset = u8::try_from(number(def, PRIVATE_DATA_ELEMENT)?)
                    .map_err(|_| invalid(PRIVATE_DATA_ELEMENT, "expected an offset in 0..=255"))?;
                let key = PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION;
                let code = single(def, key, Vr::CS)?;
                let vr = Vr::from_bytes(code.as_bytes())
                    .filter(|_| code.len() == 2)
                    .ok_or_else(|| invalid(key, "unknown private VR"))?;
                let mut entry = Definition {
                    vr,
                    vm: None,
                    items: None,
                };
                if checked {
                    let keyword = single(def, PRIVATE_DATA_ELEMENT_KEYWORD, Vr::UC)?;
                    if keyword.is_empty() || !keywords.insert((group, name, keyword)) {
                        return Err(invalid(
                            PRIVATE_DATA_ELEMENT_KEYWORD,
                            "empty or duplicate keyword",
                        ));
                    }
                    if single(def, PRIVATE_DATA_ELEMENT_NAME, Vr::UC)?.is_empty() {
                        return Err(invalid(
                            PRIVATE_DATA_ELEMENT_NAME,
                            "empty private element name",
                        ));
                    }
                    let vm = Count::read(def, PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY)?;
                    if vr == Vr::SQ {
                        if vm.min != 1 || vm.max != Some(1) {
                            return Err(invalid(
                                PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY,
                                "SQ requires VM 1",
                            ));
                        }
                        entry.items = Some(Count::read(def, PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS)?);
                    }
                    entry.vm = Some(vm);
                }
                if entries.insert((group, offset), entry).is_some() {
                    return Err(invalid(
                        PRIVATE_DATA_ELEMENT,
                        "duplicate private definition",
                    ));
                }
            }
        }
        Ok(result)
    }

    fn lookup(&self, ds: &Dataset, key: Tag) -> Option<&Definition> {
        if self.0.is_empty() || !key.is_private() || key.element < 0x1000 {
            return None;
        }
        let creator = ds.get(Tag::new(key.group, key.element >> 8))?;
        self.0
            .get(reservation(creator).ok()?)?
            .get(&(key.group, key.element as u8))
    }

    pub(crate) fn vr(&self, ds: &Dataset, key: Tag) -> Option<Vr> {
        self.lookup(ds, key).map(|e| e.vr)
    }

    pub(crate) fn check(&self, ds: &Dataset, elem: &Element) -> Result<(), DicosError> {
        let Some(def) = self.lookup(ds, elem.tag) else {
            return Ok(());
        };
        if def.vr != elem.vr {
            return Err(invalid(elem.tag, "VR disagrees with private definition"));
        }
        let count = match (def.vr, &elem.value) {
            (Vr::SQ, Value::Sequence(items)) => {
                if def.items.as_ref().is_some_and(|n| !n.allows(items.len())) {
                    return Err(invalid(elem.tag, "unexpected private sequence item count"));
                }
                1
            }
            (_, Value::Bytes(v)) if v.is_empty() => 0,
            (vr, Value::Bytes(v)) => {
                let width = if vr == Vr::AT {
                    4
                } else {
                    vr.endian_word_size(elem.tag).unwrap_or(1)
                };
                if v.len() % width != 0 {
                    return Err(invalid(elem.tag, "incomplete private value"));
                }
                if matches!(
                    vr,
                    Vr::US | Vr::SS | Vr::UL | Vr::SL | Vr::UV | Vr::SV | Vr::AT | Vr::FL | Vr::FD
                ) {
                    v.len() / width
                } else {
                    1
                }
            }
            _ => crate::attributes::value_count(elem)
                .map_err(|_| invalid(elem.tag, "value disagrees with private VR"))?,
        };
        if count != 0 && def.vm.as_ref().is_some_and(|n| !n.allows(count)) {
            return Err(invalid(elem.tag, "unexpected private value multiplicity"));
        }
        Ok(())
    }
}
