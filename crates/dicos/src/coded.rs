//! Code Sequence Macro, PS3.3 §§8.1 and 8.8.
use crate::{
    attributes::valid_text, tag, uid::check_uid, Dataset, DicosError, Element, Tag, Value, Vr,
};

/// The mutually exclusive DICOM code identifiers. DICOS Extended Code Value
/// (0008,0101) remains a separate attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeValue<'a> {
    /// Code Value (SH), at most 16 characters.
    Short(&'a str),
    /// Long Code Value (UC), more than 16 characters.
    Long(&'a str),
    /// URN Code Value (UR), used for a URN or URL longer than 16 characters.
    Uri(&'a str),
}

/// Basic coded entry borrowed from one sequence item (PS3.3 Table 8.8-1a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodedEntry<'a> {
    pub value: CodeValue<'a>,
    /// Required except for URN Code Value.
    pub scheme: Option<&'a str>,
    /// Include when the scheme alone would be ambiguous.
    pub version: Option<&'a str>,
    pub meaning: &'a str,
}

fn invalid(key: Tag, reason: &str) -> DicosError {
    DicosError::InvalidValue {
        group: key.group,
        element: key.element,
        reason: reason.into(),
    }
}

fn text(ds: &Dataset, key: Tag) -> Result<Option<&str>, DicosError> {
    let Some(elem) = ds.get(key) else {
        return Ok(None);
    };
    let value = match &elem.value {
        Value::Str(s) => s,
        Value::Strings(v) if v.len() == 1 => &v[0],
        _ => return Err(invalid(key, "expected one text value")),
    };
    if tag::dictionary(key).map(|(_, vr)| vr) != Some(elem.vr) {
        return Err(invalid(key, "unexpected coded entry VR"));
    }
    Ok(Some(value))
}

fn check_text(key: Tag, vr: Vr, value: &str) -> Result<(), DicosError> {
    if value.trim_matches(' ').is_empty() || value.contains('\\') || !valid_text(vr, value) {
        return Err(invalid(key, "expected one nonempty coded entry value"));
    }
    Ok(())
}

impl<'a> CodeValue<'a> {
    fn field(self) -> (Tag, Vr, &'a str) {
        match self {
            Self::Short(s) => (tag::CODE_VALUE, Vr::SH, s),
            Self::Long(s) => (tag::LONG_CODE_VALUE, Vr::UC, s),
            Self::Uri(s) => (tag::URN_CODE_VALUE, Vr::UR, s),
        }
    }
}

impl CodedEntry<'_> {
    fn check(&self) -> Result<(), DicosError> {
        let (key, vr, s) = self.value.field();
        match self.value {
            CodeValue::Short(_) => check_text(key, vr, s)?,
            CodeValue::Long(_) => {
                if s.trim_end_matches(' ').chars().count() <= 16
                    || s.get(..4).is_some_and(|v| v.eq_ignore_ascii_case("urn:"))
                    || s.split_once(':').is_some_and(|(_, v)| v.starts_with("//"))
                    || s.contains('\\')
                    || s.chars().any(|c| c.is_control() && c != '\x1b')
                {
                    return Err(invalid(
                        key,
                        "expected one long code exceeding 16 characters",
                    ));
                }
            }
            CodeValue::Uri(_) => {
                // Check the scheme and character repertoire, not resolution.
                let valid = s.split_once(':').is_some_and(|(scheme, rest)| {
                    scheme
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphabetic)
                        && scheme
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
                        && !rest.is_empty()
                });
                if !valid
                    || s.len() <= 16
                    || s.split('%').skip(1).any(|escape| {
                        !escape
                            .as_bytes()
                            .get(..2)
                            .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
                    })
                    || !s.bytes().all(|b| {
                        b.is_ascii_graphic()
                            && !matches!(
                                b,
                                b'\\' | b'"' | b'<' | b'>' | b'{' | b'}' | b'|' | b'^' | b'`'
                            )
                    })
                {
                    return Err(invalid(
                        key,
                        "expected one absolute URN or URL exceeding 16 characters",
                    ));
                }
            }
        }
        if let Some(scheme) = self.scheme {
            check_text(tag::CODING_SCHEME_DESIGNATOR, Vr::SH, scheme)?;
        } else if self.version.is_some() || !matches!(self.value, CodeValue::Uri(_)) {
            return Err(invalid(
                tag::CODING_SCHEME_DESIGNATOR,
                "missing coding scheme designator",
            ));
        }
        if let Some(version) = self.version {
            check_text(tag::CODING_SCHEME_VERSION, Vr::SH, version)?;
        }
        check_text(tag::CODE_MEANING, Vr::LO, self.meaning)
    }
}

const IDENTIFIERS: [Tag; 3] = [tag::CODE_VALUE, tag::LONG_CODE_VALUE, tag::URN_CODE_VALUE];

impl Dataset {
    /// Read and validate the basic coded entry on this item. This does not
    /// check vocabulary membership, context groups or DICOS extension fields.
    pub fn coded_entry(&self) -> Result<CodedEntry<'_>, DicosError> {
        let mut found = IDENTIFIERS.into_iter().filter(|&key| self.contains(key));
        let key = found
            .next()
            .ok_or_else(|| invalid(tag::CODE_VALUE, "missing code identifier"))?;
        if let Some(extra) = found.next() {
            return Err(invalid(extra, "multiple code identifiers"));
        }
        let s = text(self, key)?.ok_or_else(|| invalid(key, "missing code identifier"))?;
        let entry = CodedEntry {
            value: match key {
                tag::CODE_VALUE => CodeValue::Short(s),
                tag::LONG_CODE_VALUE => CodeValue::Long(s),
                _ => CodeValue::Uri(s),
            },
            scheme: text(self, tag::CODING_SCHEME_DESIGNATOR)?,
            version: text(self, tag::CODING_SCHEME_VERSION)?,
            meaning: text(self, tag::CODE_MEANING)?
                .ok_or_else(|| invalid(tag::CODE_MEANING, "missing code meaning"))?,
        };
        entry.check()?;
        Ok(entry)
    }

    /// Replace just the basic fields after validation. Other attributes,
    /// including equivalent codes, context and DICOS extensions, are retained.
    pub fn set_coded_entry(&mut self, entry: &CodedEntry<'_>) -> Result<(), DicosError> {
        entry.check()?;
        for key in IDENTIFIERS {
            self.remove(key);
        }
        let (key, vr, s) = entry.value.field();
        self.put_string(key, vr, s);
        for (key, value) in [
            (tag::CODING_SCHEME_DESIGNATOR, entry.scheme),
            (tag::CODING_SCHEME_VERSION, entry.version),
        ] {
            if let Some(s) = value {
                self.put_string(key, Vr::SH, s);
            } else {
                self.remove(key);
            }
        }
        self.put_string(tag::CODE_MEANING, Vr::LO, entry.meaning);
        Ok(())
    }

    /// Check a Code Sequence item including enhanced encoding and equivalent
    /// code items. Does not resolve scheme versions or context group membership.
    pub fn validate_code_item(&self) -> Result<(), DicosError> {
        self.check_code_fields()?;
        if let Some(elem) = self.get(tag::EQUIVALENT_CODE_SEQUENCE) {
            let Element {
                vr: Vr::SQ,
                value: Value::Sequence(items),
                ..
            } = elem
            else {
                return Err(invalid(elem.tag, "expected equivalent code sequence"));
            };
            if items.is_empty() {
                return Err(invalid(elem.tag, "expected at least one equivalent code"));
            }
            for item in items {
                item.check_code_fields()?;
                if item.contains(elem.tag) {
                    return Err(invalid(elem.tag, "nested equivalent codes"));
                }
            }
        }
        Ok(())
    }

    fn check_code_fields(&self) -> Result<(), DicosError> {
        self.coded_entry()?;
        let field = |key, required| {
            let value = text(self, key)?;
            if let Some(s) = value {
                let (_, vr) = tag::dictionary(key)
                    .ok_or_else(|| invalid(key, "unknown coded entry field"))?;
                if vr == Vr::UI {
                    check_uid(key, s)?;
                } else {
                    check_text(key, vr, s)?;
                }
            } else if required {
                return Err(invalid(key, "missing conditional code attribute"));
            }
            Ok(value)
        };
        let cid = field(tag::CONTEXT_IDENTIFIER, false)?;
        let mapping = field(tag::MAPPING_RESOURCE, cid.is_some())?;
        let version = field(tag::CONTEXT_GROUP_VERSION, cid.is_some())?;
        field(tag::MAPPING_RESOURCE_NAME, false)?;
        field(tag::CONTEXT_UID, false)?;
        field(tag::MAPPING_RESOURCE_UID, false)?;
        let extended = match field(tag::CONTEXT_GROUP_EXTENSION_FLAG, false)? {
            None | Some("N") => false,
            Some("Y") => true,
            _ => {
                return Err(invalid(
                    tag::CONTEXT_GROUP_EXTENSION_FLAG,
                    "expected Y or N",
                ))
            }
        };
        field(tag::CONTEXT_GROUP_LOCAL_VERSION, extended)?;
        field(tag::CONTEXT_GROUP_EXTENSION_CREATOR_UID, extended)?;
        if mapping == Some("DCMR") {
            if cid.is_some_and(|s| {
                !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
            }) {
                return Err(invalid(
                    tag::CONTEXT_IDENTIFIER,
                    "expected decimal DCMR context identifier without leading zeros",
                ));
            }
            if version.is_some_and(|s| s.len() != 8) {
                return Err(invalid(
                    tag::CONTEXT_GROUP_VERSION,
                    "expected DCMR version YYYYMMDD",
                ));
            }
        }
        Ok(())
    }
}
