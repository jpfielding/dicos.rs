//! DICOS attributes in PS3.6 Table 6-1 and PS3.5 sections 6.2 and 6.4.
use crate::{
    charset::Charset, private::Definitions, reader::MAX_NESTING_DEPTH, tag, Dataset, DicosError,
    Element, Tag, Value, Vr,
};

impl Tag {
    /// Registered value representation for a DICOS attribute in PS3.6 Table 6-1.
    /// Returns `None` for shared DICOM fields and unregistered addresses.
    pub fn dicos_vr(self) -> Option<Vr> {
        if self.group == 0x4010
            || matches!(self, tag::EXTENDED_CODE_VALUE | tag::EXTENDED_CODE_MEANING)
        {
            tag::dictionary(self).map(|(_, vr)| vr)
        } else {
            None
        }
    }
}

impl Dataset {
    /// Insert or replace one registered DICOS field, inferring its VR.
    ///
    /// Checks the supplied value and any nested DICOS attributes before
    /// changing this dataset. Unrelated existing fields are left unchecked.
    /// Use [`Self::insert`] for unknown, shared or historical fields.
    pub fn put_dicos_attribute(&mut self, key: Tag, value: Value) -> Result<(), DicosError> {
        let vr = key
            .dicos_vr()
            .ok_or_else(|| crate::modality::invalid(key, "unregistered DICOS attribute"))?;
        let element = Element::new(key, vr, value);
        validate(std::iter::once(&element), &mut Vec::new(), Scope::Dicos)?;
        self.insert(element);
        Ok(())
    }

    /// Check all registered DICOS attributes in groups 0008 and 4010, including nested items.
    ///
    /// Checks VR, typed value, multiplicity and string syntax. Empty fields and
    /// unregistered tags are allowed. This does not check required attributes,
    /// defined terms, sequence item counts or edition-specific module rules.
    /// The first error identifies the tag and enclosing zero-based item indices.
    pub fn validate_dicos_attributes(&self) -> Result<(), DicosError> {
        validate(self.iter(), &mut Vec::new(), Scope::Dicos)
    }

    /// Check registered public attributes recursively against PS3.6, including
    /// value types, multiplicities and text syntax. Unknown and private tags
    /// are skipped. Does not require a file identity, pixels or specific IOD.
    pub fn validate_standard_attributes(&self) -> Result<(), DicosError> {
        validate(self.iter(), &mut Vec::new(), Scope::Standard)
    }

    /// Check DICOS identity, optional file metadata, pixel storage and
    /// registered public attributes. The writer computes the group length.
    /// Use [`crate::parse_dicos`] to check the original byte layout as well.
    pub fn validate_dicos_file(&self) -> Result<crate::DicosStorage, DicosError> {
        let storage = self.validate_dicos_identity()?;
        self.validate_file_meta()?;
        self.validate_equipment()?;
        self.contributing_equipment()?;
        self.validate_derivation()?;
        let syntax = crate::transfer::raw_syntax(self.transfer_syntax().uid())?;
        self.validate_pixel_storage()?;
        self.frame_extractions()?;
        self.validate_concatenation_part()?;
        self.validate_frame_metadata()?;
        if syntax.is_jpip() {
            self.validate_jpip_reference()?;
        }
        crate::native_frame::validate_checked_frames(self, syntax.is_encapsulated())?;
        let definitions = Definitions::read(self, true)?;
        self.validate_private_blocks(&definitions)?;
        validate(
            self.iter(),
            &mut Vec::new(),
            Scope::File(
                &definitions,
                syntax.uid(),
                PixelContext::new(self),
                Charset::default().checked(self)?,
            ),
        )?;
        Ok(storage)
    }
}

// A nested image starts a new pixel domain. Other sequence items inherit
// the enclosing image and, inside per-frame functional groups, its frame.
#[derive(Clone, Copy)]
pub(crate) struct PixelContext<'a> {
    image: &'a Dataset,
    stored: Option<bool>,
    frame: usize,
    sequence: Option<Tag>,
}

impl Dataset {
    pub(crate) fn defines_pixel_context(&self) -> bool {
        self.contains(tag::PIXEL_REPRESENTATION)
            || self.contains(tag::PIXEL_DATA)
            || self.contains(tag::FLOAT_PIXEL_DATA)
            || self.contains(tag::DOUBLE_FLOAT_PIXEL_DATA)
    }
}

impl<'a> PixelContext<'a> {
    pub(crate) fn new(image: &'a Dataset) -> Self {
        Self {
            image,
            stored: image.pixel_representation().map(|n| n == 1),
            frame: 0,
            sequence: None,
        }
    }

    pub(crate) fn item(self, key: Tag, index: usize, item: &'a Dataset) -> Self {
        if item.defines_pixel_context() {
            return Self::new(item);
        }
        Self {
            frame: if key == tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE {
                index
            } else {
                self.frame
            },
            sequence: Some(key),
            ..self
        }
    }

    // LUT Descriptor signedness follows its input, which may be the
    // modality output rather than the stored pixels (PS3.3 C.11.2).
    pub(crate) fn signed(self, key: Tag) -> Result<Option<bool>, DicosError> {
        match (self.sequence, key) {
            (Some(tag::PRESENTATION_LUT_SEQUENCE), tag::LUT_DESCRIPTOR) => Ok(Some(false)),
            (Some(tag::VOI_LUT_SEQUENCE), tag::LUT_DESCRIPTOR)
                if self.stored.is_some() || self.image.contains(tag::MODALITY_LUT_SEQUENCE) =>
            {
                self.image.voi_signed(self.frame).map(Some)
            }
            (
                Some(tag::REAL_WORLD_VALUE_MAPPING_SEQUENCE),
                tag::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED | tag::REAL_WORLD_VALUE_LAST_VALUE_MAPPED,
            ) if self.image.contains(tag::FLOAT_PIXEL_DATA)
                || self.image.contains(tag::DOUBLE_FLOAT_PIXEL_DATA) =>
            {
                Ok(Some(true))
            }
            _ => Ok(self.stored),
        }
    }
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Dicos,
    Standard,
    File(&'a Definitions, &'a str, PixelContext<'a>, Charset),
}

fn validate<'a>(
    elements: impl Iterator<Item = &'a Element>,
    path: &mut Vec<(Tag, usize)>,
    scope: Scope<'_>,
) -> Result<(), DicosError> {
    for elem in elements {
        if matches!(scope, Scope::File(..))
            && (matches!(elem.tag.group, 0x0000 | 0x0006 | 0xfffe | 0xffff)
                || (!path.is_empty() && elem.tag.is_group_0002()))
        {
            return Err(crate::modality::invalid(
                elem.tag,
                "group not permitted in this dataset",
            ));
        }
        if !matches!(scope, Scope::Dicos) || elem.tag.dicos_vr().is_some() {
            check(elem, scope).map_err(|reason| {
                let mut location = String::new();
                for (tag, index) in path.iter() {
                    use std::fmt::Write;
                    let _ = write!(location, "{tag}[{index}]/");
                }
                DicosError::InvalidValue {
                    group: elem.tag.group,
                    element: elem.tag.element,
                    reason: format!("{location}{} {reason}", elem.tag.name()),
                }
            })?;
        }
        if let Value::Sequence(items) = &elem.value {
            if matches!(scope, Scope::File(..)) && !matches!(elem.vr, Vr::SQ | Vr::UN) {
                return Err(crate::modality::invalid(
                    elem.tag,
                    "sequence requires SQ or UN",
                ));
            }
            if path.len() >= MAX_NESTING_DEPTH {
                return Err(DicosError::NestingTooDeep {
                    max: MAX_NESTING_DEPTH,
                });
            }
            for (index, item) in items.iter().enumerate() {
                let mut nested = scope;
                if let Scope::File(definitions, uid, context, charset) = scope {
                    nested = Scope::File(
                        definitions,
                        uid,
                        context.item(elem.tag, index, item),
                        charset.checked(item)?,
                    );
                    item.validate_private_blocks(definitions)?;
                    // Nested images may be native under a compressed parent.
                    // Encapsulated items must share the enclosing codec (PS3.5 A.4).
                    if item.pixel_data().is_some()
                        || item.contains(tag::FLOAT_PIXEL_DATA)
                        || item.contains(tag::DOUBLE_FLOAT_PIXEL_DATA)
                    {
                        item.validate_pixel_storage()?;
                        let compressed = item
                            .pixel_data()
                            .is_some_and(crate::PixelData::is_compressed);
                        if compressed && item.transfer_syntax().uid() != uid {
                            return Err(crate::modality::invalid(
                                tag::PIXEL_DATA,
                                "nested pixel codec differs from enclosing file",
                            ));
                        }
                        crate::native_frame::validate_checked_frames(item, compressed)?;
                    }
                }
                path.push((elem.tag, index));
                validate(item.iter(), path, nested)?;
                path.pop();
            }
        } else if matches!(scope, Scope::File(..)) && elem.vr == Vr::SQ {
            return Err(crate::modality::invalid(
                elem.tag,
                "expected sequence items",
            ));
        }
    }
    Ok(())
}

fn check(elem: &Element, scope: Scope<'_>) -> Result<(), String> {
    if let Scope::File(_, _, _, charset) = scope {
        charset.validate(elem)?;
    }
    let Some(vm) = elem.tag.value_multiplicity(elem.vr) else {
        if let Some((_, expected)) = tag::dictionary(elem.tag) {
            return Err(format!("requires {expected}, found {}", elem.vr));
        }
        return Ok(());
    };
    if let Scope::File(_, _, context, _) = scope {
        if matches!(elem.vr, Vr::US | Vr::SS) && elem.tag.is_pixel_word() {
            if let Some(signed) = context.signed(elem.tag).map_err(|e| e.to_string())? {
                let expected = if signed { Vr::SS } else { Vr::US };
                if elem.vr != expected {
                    return Err(format!(
                        "requires {expected} for this image, found {}",
                        elem.vr
                    ));
                }
            }
        }
    }
    let count = value_count(elem)?;
    if count != 0 {
        if elem.tag == tag::TIMEZONE_OFFSET_FROM_UTC {
            crate::temporal::offset_value(elem).map_err(str::to_owned)?;
        }
        if !vm.allows(count) {
            return Err(format!("requires VM {vm}, found {count}"));
        }
    }
    Ok(())
}

pub(crate) fn value_count(elem: &Element) -> Result<usize, String> {
    let vr = elem.vr;
    Ok(match (vr, &elem.value) {
        (Vr::SQ | Vr::UN, Value::Sequence(_)) | (Vr::OB | Vr::UN, Value::Bytes(_)) => 1,
        (Vr::OB | Vr::OW, Value::PixelData(_)) if elem.tag == tag::PIXEL_DATA => 1,
        (Vr::OW, Value::Bytes(v)) if v.len() % 2 == 0 => 1,
        (Vr::OW, Value::U16s(_)) => 1,
        (Vr::AT, Value::Tags(v)) => v.len(),
        (Vr::SS, Value::I16(_)) | (Vr::SL, Value::I32(_)) | (Vr::UL, Value::U32(_)) => 1,
        (Vr::SS, Value::I16s(v)) => v.len(),
        // The first and third descriptor words remain unsigned under SS.
        (Vr::SS, Value::U16s(v)) if elem.tag.is_lut_descriptor() => v.len(),
        (Vr::SL, Value::I32s(v)) => v.len(),
        (Vr::UL, Value::U32s(v)) => v.len(),
        // Numeric elements of length zero are preserved as empty bytes by the reader.
        (_, Value::Bytes(b)) if b.is_empty() && vr != Vr::SQ => 0,
        (Vr::US, Value::U16(_)) | (Vr::FL, Value::F32(_)) | (Vr::FD, Value::F64(_)) => 1,
        (Vr::SV, Value::I64(_)) | (Vr::UV, Value::U64(_)) => 1,
        (Vr::SV, Value::I64s(v)) => v.len(),
        (Vr::UV, Value::U64s(v)) => v.len(),
        // A bulk stream has VM 1 regardless of its number of words.
        (Vr::OF, Value::F32s(_))
        | (Vr::OD, Value::F64s(_))
        | (Vr::OL, Value::U32s(_))
        | (Vr::OV, Value::U64s(_)) => 1,
        (Vr::OF | Vr::OL, Value::Bytes(v)) if v.len() % 4 == 0 => 1,
        (Vr::OD | Vr::OV, Value::Bytes(v)) if v.len() % 8 == 0 => 1,
        (Vr::US, Value::U16s(v)) => v.len(),
        (Vr::FL, Value::F32s(v)) => v.len(),
        (Vr::FD, Value::F64s(v)) => v.len(),
        (_, Value::Str(s)) if vr.is_string() => check_text_parts(vr, std::iter::once(s.as_str()))?,
        (_, Value::Strings(values)) if vr.is_string() => {
            check_text_parts(vr, values.iter().map(String::as_str))?
        }
        _ => return Err(format!("has an incompatible value for {vr}")),
    })
}

// Check padding before the recovery reader trims trailing NULs and spaces.
// PS3.5 6.4 permits one final pad byte beyond the last value's limit.
pub(crate) fn check_wire_text(key: Tag, vr: Vr, bytes: &[u8]) -> Result<(), DicosError> {
    if !vr.is_string() || bytes.is_empty() || tag::dictionary(key).is_none() {
        return Ok(());
    }
    let error = || crate::modality::invalid(key, "invalid text or padding");
    let raw = if vr == Vr::UI {
        bytes.strip_suffix(&[0]).unwrap_or(bytes)
    } else {
        bytes.strip_suffix(b" ").unwrap_or(bytes)
    };
    if raw.contains(&0) {
        return Err(error());
    }
    // Delimiters and character counts in encoded text must be interpreted
    // after Specific Character Set resolution, including inside sequences.
    if crate::charset::applies(vr) && (!raw.is_ascii() || raw.contains(&0x1b)) {
        return Ok(());
    }
    let text = std::str::from_utf8(raw).map_err(|_| error())?;
    check_text_parts(vr, std::iter::once(text)).map_err(|_| error())?;
    Ok(())
}

// Handle both a joined put_string value and the reader's split form.
// PS3.5 6.4 treats delimiter-only values as empty elements.
pub(crate) fn text_parts(
    ds: &Dataset,
    key: Tag,
    vr: Vr,
) -> Result<impl Iterator<Item = &str>, DicosError> {
    let mut values: &[String] = match ds.get(key) {
        None => &[],
        Some(e) if e.vr != vr => return Err(crate::modality::invalid(key, "incorrect text VR")),
        Some(e) => match &e.value {
            Value::Str(s) => std::slice::from_ref(s),
            Value::Strings(v) => v,
            Value::Bytes(v) if v.is_empty() => &[],
            _ => return Err(crate::modality::invalid(key, "expected text")),
        },
    };
    if values.iter().all(|v| v.bytes().all(|b| b == b'\\')) {
        values = &[];
    }
    Ok(values.iter().flat_map(|v| v.split('\\')))
}

fn check_text_parts<'a>(vr: Vr, values: impl Iterator<Item = &'a str>) -> Result<usize, String> {
    let mut count = 0;
    let mut populated = false;
    for s in values {
        // LT, ST and UT use backslash as ordinary text. For other VRs, accept
        // both put_string's joined form and the reader's split representation.
        let split = !matches!(vr, Vr::ST | Vr::LT | Vr::UT | Vr::UR);
        for part in s.split(|c| split && c == '\\') {
            count += 1;
            if !part.is_empty() {
                populated = true;
                if !valid_text(vr, part) {
                    return Err(format!("has invalid {vr} at value {count}"));
                }
            }
        }
    }
    Ok(if populated { count } else { 0 })
}

// Prefer plain decimal. If it exceeds DS's 16 bytes, use scientific
// notation with the most significant digits that fit.
pub(crate) fn decimal(key: Tag, x: f64) -> Result<String, DicosError> {
    let plain = x.to_string();
    if x.is_finite() && plain.len() <= 16 {
        return Ok(plain);
    }
    for precision in (0..=14).rev() {
        let s = format!("{x:.precision$e}");
        if s.len() <= 16 && s.parse::<f64>().is_ok_and(|n| n.is_finite() && n != 0.0) {
            return Ok(s);
        }
    }
    Err(DicosError::InvalidValue {
        group: key.group,
        element: key.element,
        reason: "value outside representable DS range".into(),
    })
}

// PS3.5 permits relative references as well as absolute URIs. Check
// the RFC 3986 character repertoire and percent escapes, not the scheme.
fn valid_uri_text(s: &str) -> bool {
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|b| b.is_ascii_hexdigit())) {
                return false;
            }
        } else if !b.is_ascii_alphanumeric() && !b"-._~:/?#[]@!$&'()*+,;=".contains(&b) {
            return false;
        }
    }
    !s.is_empty()
}

pub(crate) fn valid_text(vr: Vr, s: &str) -> bool {
    match vr {
        Vr::AE => {
            s.len() <= 16
                && !s.trim_matches(' ').is_empty()
                && s.bytes().all(|b| (32..=126).contains(&b) && b != b'\\')
        }
        Vr::AS => matches!(
            s.as_bytes(),
            [
                b'0'..=b'9',
                b'0'..=b'9',
                b'0'..=b'9',
                b'D' | b'W' | b'M' | b'Y'
            ]
        ),
        Vr::IS => s.len() <= 12 && s.trim_matches(' ').parse::<i32>().is_ok(),
        Vr::UI => crate::uid::valid_uid(s),
        Vr::UR => valid_uri_text(s.trim_end_matches(' ')),
        Vr::PN => {
            s.split('=').count() <= 3
                && s.split('=').all(|group| {
                    group.chars().count() <= 64
                        && group.split('^').count() <= 5
                        && group.chars().all(|c| !c.is_control() || c == '\x1b')
                })
        }
        Vr::CS => {
            s.len() <= 16
                && s.bytes().all(|c| {
                    c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, b' ' | b'_')
                })
        }
        Vr::DS => {
            s.len() <= 16
                && s.bytes()
                    .all(|c| matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E' | b' '))
                && s.trim_matches(' ').parse::<f64>().is_ok()
        }
        Vr::DT => crate::DicomDateTime::parse(s).is_some(),
        Vr::DA => crate::DicomDate::parse(s).is_some(),
        Vr::TM => crate::DicomTime::parse(s).is_some(),
        Vr::SH | Vr::LO | Vr::ST | Vr::LT | Vr::UC | Vr::UT => {
            let limit = match vr {
                Vr::SH => 16,
                Vr::LO => 64,
                Vr::ST => 1024,
                Vr::LT => 10240,
                _ => usize::MAX,
            };
            s.chars().count() <= limit
                && s.chars().all(|c| {
                    !c.is_control()
                        || c == '\x1b'
                        || (matches!(vr, Vr::ST | Vr::LT | Vr::UT)
                            && matches!(c, '\t' | '\r' | '\n' | '\x0c'))
                })
        }
        _ => false,
    }
}

// IS has a signed 32-bit range and at most 12 bytes per value.
pub(crate) fn positive_is(key: Tag, text: &str) -> Result<u32, DicosError> {
    if text.len() <= 12 {
        if let Ok(n @ 1..=i32::MAX) = text.trim_matches(' ').parse::<i32>() {
            return Ok(n as u32);
        }
    }
    Err(crate::modality::invalid(
        key,
        "expected a positive integer string",
    ))
}
