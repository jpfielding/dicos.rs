//! Specific Character Set (PS3.3 C.12.1.1.2 and PS3.5 §6.1).
use crate::{tag, Dataset, DicosError, Element, Tag, Value, Vr};
use encoding_rs::*;
use std::borrow::Cow;

pub(crate) fn applies(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::SH | Vr::LO | Vr::ST | Vr::PN | Vr::LT | Vr::UC | Vr::UT
    )
}

// ISO-IR registration number, designation (without ESC), and mapping.
// IR 100 needs a direct mapping, since WHATWG aliases Latin-1 to Windows-1252.
const SETS: &[(u16, &[u8], &Encoding)] = &[
    (6, b"(B", UTF_8),
    (13, b")I", SHIFT_JIS),
    (100, b"-A", WINDOWS_1252),
    (101, b"-B", ISO_8859_2),
    (109, b"-C", ISO_8859_3),
    (110, b"-D", ISO_8859_4),
    (144, b"-L", ISO_8859_5),
    (127, b"-G", ISO_8859_6),
    (126, b"-F", ISO_8859_7),
    (138, b"-H", ISO_8859_8),
    (148, b"-M", WINDOWS_1254),
    (203, b"-b", ISO_8859_15),
    (166, b"-T", WINDOWS_874),
    (87, b"$B", EUC_JP),
    (159, b"$(D", EUC_JP),
    (149, b"$)C", EUC_KR),
    (58, b"$)A", GBK),
];

#[derive(Clone, Copy, Default)]
pub(crate) enum Charset {
    // Accept undeclared UTF-8 from existing files. The writer declares it.
    #[default]
    Utf8,
    Chinese(&'static Encoding),
    Iso {
        first: u16,
        allowed: u32,
    },
    Unknown,
}

impl Charset {
    pub(crate) const ASCII: Self = Self::Iso {
        first: 6,
        allowed: 1,
    };

    pub(crate) fn for_dataset(self, ds: &Dataset) -> Self {
        self.resolve(ds, false)
    }

    pub(crate) fn checked(self, ds: &Dataset) -> Result<Self, DicosError> {
        match self.resolve(ds, true) {
            Self::Unknown => Err(crate::modality::invalid(
                tag::SPECIFIC_CHARACTER_SET,
                "invalid or unsupported character set declaration",
            )),
            charset => Ok(charset),
        }
    }

    fn resolve(self, ds: &Dataset, checked: bool) -> Self {
        let names = match ds.get(tag::SPECIFIC_CHARACTER_SET).map(|e| &e.value) {
            None => return self,
            Some(Value::Str(s)) => s.split('\\').collect::<Vec<_>>(),
            Some(Value::Strings(values)) => values.iter().flat_map(|s| s.split('\\')).collect(),
            Some(Value::Bytes(bytes)) if bytes.is_empty() => return Self::ASCII,
            _ => return Self::Unknown,
        };
        if names.is_empty() {
            return Self::ASCII;
        }
        if let [name] = names.as_slice() {
            match name.trim() {
                "ISO_IR 192" => return Self::Utf8,
                "GBK" => return Self::Chinese(GBK),
                "GB18030" => return Self::Chinese(GB18030),
                _ => {}
            }
        }
        let mut first = 6;
        let mut allowed = 0;
        for (index, name) in names.iter().enumerate() {
            let name = name.trim();
            let ir = if index == 0 && name.is_empty() {
                6
            } else {
                let Some(ir) = name
                    .strip_prefix("ISO_IR ")
                    .or_else(|| name.strip_prefix("ISO 2022 IR "))
                    .and_then(|s| s.parse().ok())
                else {
                    return Self::Unknown;
                };
                ir
            };
            let Some(bit) = SETS.iter().position(|s| s.0 == ir) else {
                return Self::Unknown;
            };
            // PS3.3 C.12.1.1.2, Tables C.12-2 through C.12-5. An
            // empty first value stands for ISO 2022 IR 6 with extensions.
            if checked {
                let prefix = if names.len() > 1 {
                    "ISO 2022 IR "
                } else {
                    "ISO_IR "
                };
                if allowed & (1 << bit) != 0
                    || (index == 0 && matches!(ir, 87 | 159 | 149 | 58))
                    || (!name.is_empty()
                        && (name != format!("{prefix}{ir}") || (names.len() == 1 && ir == 6)))
                {
                    return Self::Unknown;
                }
            }
            if index == 0 {
                first = ir;
            }
            allowed |= 1 << bit;
        }
        Self::Iso { first, allowed }
    }

    // These fields always use the default repertoire, regardless of the
    // declaration in the containing dataset.
    pub(crate) fn for_tag(self, key: Tag) -> Self {
        if key.is_group_0002() || key.is_private_creator() || key == tag::PRIVATE_CREATOR_REFERENCE
        {
            Self::default()
        } else {
            self
        }
    }

    pub(crate) fn validate(self, elem: &Element) -> Result<(), String> {
        if !applies(elem.vr) {
            return Ok(());
        }
        let check = |s: &str| {
            if s.contains('\x1b') {
                return Err("contains a literal ISO 2022 escape in decoded text".to_owned());
            }
            self.for_tag(elem.tag)
                .encode(elem.vr, s)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        match &elem.value {
            Value::Str(s) => check(s),
            Value::Strings(v) => v.iter().try_for_each(|s| check(s)),
            _ => Ok(()),
        }
    }

    pub(crate) fn decode(self, vr: Vr, data: &[u8], checked: bool) -> Option<String> {
        match self {
            Self::Utf8 => Some(std::str::from_utf8(data).ok()?.to_owned()),
            Self::Chinese(enc) => Some(
                enc.decode_without_bom_handling_and_without_replacement(data)?
                    .into_owned(),
            ),
            Self::Unknown => None,
            Self::Iso { first, allowed } => decode_iso(vr, data, first, allowed, checked),
        }
    }

    pub(crate) fn encode(self, vr: Vr, text: &str) -> Result<Cow<'_, [u8]>, DicosError> {
        let special_roman = matches!(self, Self::Iso { first: 13, .. })
            && (text.contains('~') || (single_text(vr) && text.contains('\\')));
        if !applies(vr) || (text.is_ascii() && !special_roman) {
            return Ok(Cow::Borrowed(text.as_bytes()));
        }
        let result = match self {
            Self::Utf8 => Some(Cow::Borrowed(text.as_bytes())),
            Self::Chinese(enc) => {
                let (bytes, _, errors) = enc.encode(text);
                (!errors
                    && enc
                        .decode_without_bom_handling_and_without_replacement(&bytes)
                        .as_deref()
                        == Some(text))
                .then_some(bytes)
            }
            Self::Iso { first, allowed } => encode_iso(vr, text, first, allowed).map(Cow::Owned),
            Self::Unknown => None,
        };
        result.ok_or_else(|| {
            DicosError::Validation(format!(
                "{vr:?} value cannot be represented in Specific Character Set"
            ))
        })
    }
}

pub(crate) fn single_text(vr: Vr) -> bool {
    matches!(vr, Vr::ST | Vr::LT | Vr::UT)
}

fn resets(vr: Vr, b: u8) -> bool {
    matches!(b, b'\n' | b'\r' | 0x0c)
        || (vr == Vr::PN && matches!(b, b'^' | b'='))
        || (b == b'\\' && !single_text(vr))
}

// G0 and G1 are designated independently. In particular, a caret or
// backslash inside a JIS pair is data, never a delimiter.
fn decode_iso(vr: Vr, mut input: &[u8], first: u16, allowed: u32, checked: bool) -> Option<String> {
    let roman = if first == 13 { 14 } else { 6 };
    let initial = |low, high| low == roman && (first == 6 || high == first);
    let (mut low, mut high) = (roman, first);
    let mut out = String::with_capacity(input.len());
    while let Some((&b, rest)) = input.split_first() {
        input = rest;
        if b == 0x1b {
            if checked && allowed.count_ones() < 2 {
                return None;
            }
            if first == 13 && input.starts_with(b"(J") {
                low = 14;
                input = &input[2..];
                continue;
            }
            let (bit, &(ir, esc, _)) = SETS
                .iter()
                .enumerate()
                .find(|(_, s)| input.starts_with(s.1))?;
            if ir != 6 && allowed & (1 << bit) == 0 {
                return None;
            }
            input = &input[esc.len()..];
            if matches!(ir, 6 | 87 | 159) {
                low = ir
            } else {
                high = ir
            }
            continue;
        }
        let ir = if b < 128 { low } else { high };
        if b < 128 && (!matches!(ir, 87 | 159) || b <= 0x20) {
            out.push(if ir == 14 && b == b'\\' && single_text(vr) {
                '¥'
            } else if ir == 14 && b == b'~' {
                '‾'
            } else {
                char::from(b)
            });
            if resets(vr, b) {
                if checked && !initial(low, high) {
                    return None;
                }
                (low, high) = (roman, first)
            }
            continue;
        }
        if ir == 6
            || (checked && (0x80..0xa0).contains(&b))
            || (ir == 13 && !(0xa1..=0xdf).contains(&b))
        {
            return None;
        }
        if ir == 100 {
            out.push(char::from(b));
            continue;
        }
        let enc = SETS.iter().find(|s| s.0 == ir)?.2;
        let mut pair = [0x8f, b, 0];
        let bytes = if matches!(ir, 87 | 159 | 149 | 58) {
            let (&second, rest) = input.split_first()?;
            input = rest;
            let range = if ir == 87 || ir == 159 {
                0x21..=0x7e
            } else {
                0xa1..=0xfe
            };
            if !range.contains(&b) || !range.contains(&second) {
                return None;
            }
            pair[1] = b | 128;
            pair[2] = second | 128;
            &pair[usize::from(ir != 159)..]
        } else {
            &pair[1..2]
        };
        out.push_str(&enc.decode_without_bom_handling_and_without_replacement(bytes)?);
    }
    (!checked || initial(low, high)).then_some(out)
}

// encoding_rs decodes JIS X 0212 but its web-compatible EUC-JP encoder
// only emits JIS X 0208. Build the reverse map only for IR 159 writers.
fn jis_0212(c: char) -> Option<[u8; 2]> {
    use std::{collections::HashMap, sync::OnceLock};
    static MAP: OnceLock<HashMap<char, [u8; 2]>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        for row in 0xa1..=0xfe {
            for col in 0xa1..=0xfe {
                let bytes = [0x8f, row, col];
                if let Some(text) =
                    EUC_JP.decode_without_bom_handling_and_without_replacement(&bytes)
                {
                    if let Some(ch) = text.chars().next() {
                        map.insert(ch, [row, col]);
                    }
                }
            }
        }
        map
    })
    .get(&c)
    .copied()
}

fn encode_iso(vr: Vr, text: &str, first: u16, allowed: u32) -> Option<Vec<u8>> {
    let roman = if first == 13 { b"\x1b(J" } else { b"\x1b(B" };
    // PS3.5 6.1.2.5.3: restore both initial designations before a
    // delimiter and at the end. IR 6 alone has no G1 to restore.
    let restore_high = |out: &mut Vec<u8>, high: u16| {
        if high != first && first != 6 {
            let (_, esc, _) = SETS.iter().find(|s| s.0 == first)?;
            out.push(0x1b);
            out.extend_from_slice(esc);
        }
        Some(())
    };
    let mut out = Vec::with_capacity(text.len());
    let (mut low, mut high) = (6, first);
    for c in text.chars() {
        if c.is_ascii() || (first == 13 && (c == '‾' || (single_text(vr) && c == '¥'))) {
            if first == 13 && c == '~' {
                return None;
            }
            if low != 6 {
                out.extend(roman);
                low = 6
            }
            let b = match c {
                '‾' => b'~',
                '¥' => b'\\',
                _ => c as u8,
            };
            if resets(vr, b) {
                restore_high(&mut out, high)?;
                high = first;
            }
            out.push(b);
            continue;
        }
        let mut utf8 = [0; 4];
        let s = c.encode_utf8(&mut utf8);
        let (ir, esc, bytes) = SETS.iter().enumerate().find_map(|(bit, &(ir, esc, enc))| {
            if ir == 6 || allowed & (1 << bit) == 0 {
                return None;
            }
            if ir == 100 {
                return Some((ir, esc, Cow::Owned(vec![u8::try_from(c).ok()?])));
            }
            if ir == 159 {
                return Some((ir, esc, Cow::Owned(jis_0212(c)?.to_vec())));
            }
            let (bytes, _, bad) = enc.encode(s);
            if bad {
                return None;
            }
            let valid = match ir {
                13 => matches!(bytes.as_ref(), [0xa1..=0xdf]),
                87 | 149 | 58 => matches!(bytes.as_ref(), [0xa1..=0xfe, 0xa1..=0xfe]),
                _ => matches!(bytes.as_ref(), [0xa0..=0xff]),
            };
            valid.then_some((ir, esc, bytes))
        })?;
        let jis = matches!(ir, 87 | 159);
        let active = if jis { &mut low } else { &mut high };
        if *active != ir {
            out.push(0x1b);
            out.extend(esc);
            *active = ir
        }
        if jis {
            out.extend(bytes[bytes.len() - 2..].iter().map(|b| b & 127))
        } else {
            out.extend_from_slice(&bytes)
        }
    }
    if low != 6 {
        out.extend(roman)
    }
    restore_high(&mut out, high)?;
    // Some legacy mappings accept aliases that do not round-trip.
    (decode_iso(vr, &out, first, allowed, false)? == text).then_some(out)
}

pub(crate) fn needs_utf8(ds: &Dataset) -> bool {
    !ds.contains(tag::SPECIFIC_CHARACTER_SET)
        && ds.iter().any(|e| match &e.value {
            Value::Sequence(items) => items.iter().any(needs_utf8),
            Value::Str(s) => applies(e.vr) && !s.is_ascii(),
            Value::Strings(v) => applies(e.vr) && v.iter().any(|s| !s.is_ascii()),
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse, write, Element, Tag};
    use tag::{PATIENT_NAME, SPECIFIC_CHARACTER_SET};

    fn roundtrip(ds: &Dataset) -> Dataset {
        let mut bytes = Vec::new();
        write(&mut bytes, ds).unwrap();
        parse(bytes.as_slice()).unwrap()
    }

    #[test]
    fn inherited_charset_and_item_override() {
        let sequence = Tag::new(0x0032, 0x1064);
        let mut item = Dataset::new();
        item.put_string(PATIENT_NAME, Vr::PN, "Renée");
        let mut other = Dataset::new();
        other.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 192");
        other.put_string(PATIENT_NAME, Vr::PN, "中文");
        let mut ds = Dataset::new();
        ds.put_sequence(sequence, vec![item.clone(), other, item]);
        let auto = roundtrip(&ds);
        assert_eq!(auto.get_string(SPECIFIC_CHARACTER_SET), Some("ISO_IR 192"));
        assert!(!ds.contains(SPECIFIC_CHARACTER_SET));
        ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 100");
        let mut bytes = Vec::new();
        write(&mut bytes, &ds).unwrap();
        assert_eq!(bytes.windows(6).filter(|w| *w == b"Ren\xe9e ").count(), 2);
        assert_eq!(
            roundtrip(&ds).get_sequence(sequence),
            ds.get_sequence(sequence)
        );
        ds.put_string(PATIENT_NAME, Vr::PN, "王");
        assert!(matches!(
            write(&mut Vec::new(), &ds),
            Err(DicosError::Validation(_))
        ));
    }

    #[test]
    fn invalid_or_unknown_text_stays_opaque() {
        for name in ["ISO_IR 192", "ISO_IR 999", "GB18030"] {
            let mut ds = Dataset::new();
            ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, name);
            ds.insert(Element::new(
                PATIENT_NAME,
                Vr::PN,
                Value::Bytes(vec![0xff, 0xff]),
            ));
            assert_eq!(
                roundtrip(&roundtrip(&ds)).get(PATIENT_NAME),
                ds.get(PATIENT_NAME)
            );
        }
    }

    #[test]
    fn jis_delimiters_and_supplementary_kanji() {
        let mut ds = Dataset::new();
        ds.insert(Element::new(
            SPECIFIC_CHARACTER_SET,
            Vr::CS,
            Value::Strings(vec![
                "".into(),
                "ISO 2022 IR 87".into(),
                "ISO 2022 IR 159".into(),
            ]),
        ));
        let charset = Charset::default().for_dataset(&ds);
        let bytes = b"\x1b$B$\\$^\x1b(B^\x1b$(D0!\x1b(B\\Smith";
        assert_eq!(
            charset.decode(Vr::PN, bytes, false).as_deref(),
            Some("ぼま^丂\\Smith")
        );
        assert_eq!(
            charset.encode(Vr::PN, "ぼま^丂\\Smith").unwrap().as_ref(),
            bytes
        );
        ds.insert(Element::new(
            PATIENT_NAME,
            Vr::PN,
            Value::Bytes(bytes.to_vec()),
        ));
        assert_eq!(
            roundtrip(&ds).get_strs(PATIENT_NAME).unwrap(),
            ["ぼま^丂", "Smith"]
        );
        assert!(charset.decode(Vr::PN, b"\x1b$B$", false).is_none());
        assert!(charset.decode(Vr::PN, b"\x1b$)C\xc8\xab", false).is_none());
    }

    #[test]
    fn jis_roman_yen_is_only_text_in_single_valued_vrs() {
        let mut ds = Dataset::new();
        ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 13");
        let charset = Charset::default().for_dataset(&ds);
        assert_eq!(charset.decode(Vr::UT, b"\\~", false).as_deref(), Some("¥‾"));
        assert_eq!(charset.encode(Vr::UT, "¥‾").unwrap().as_ref(), b"\\~");
        assert!(charset.encode(Vr::UT, "\\").is_err());
        assert_eq!(
            charset.decode(Vr::LO, b"\\~", false).as_deref(),
            Some("\\‾")
        );
        assert!(charset.encode(Vr::LO, "¥").is_err());
    }

    #[test]
    fn multi_value_declaration_and_delimiter_resets() {
        let mut ds = Dataset::new();
        ds.put_string(
            SPECIFIC_CHARACTER_SET,
            Vr::CS,
            "ISO 2022 IR 100\\ISO 2022 IR 144",
        );
        ds.put_string(PATIENT_NAME, Vr::PN, "Л^é\\Л");
        assert_eq!(roundtrip(&ds).get_strs(PATIENT_NAME).unwrap(), ["Л^é", "Л"]);
        let charset = Charset::default().for_dataset(&ds);
        assert_eq!(
            charset.decode(Vr::PN, b"\x1b-L\xbb^\xe9", false).as_deref(),
            Some("Л^é")
        );
    }

    #[test]
    fn single_byte_repertoires_and_gbk() {
        for (name, text, raw) in [
            ("ISO_IR 101", "Ł", 0xa3),
            ("ISO_IR 109", "Ħ", 0xa1),
            ("ISO_IR 110", "ĸ", 0xa2),
            ("ISO_IR 148", "Ğ", 0xd0),
            ("ISO_IR 203", "€", 0xa4),
            ("ISO_IR 166", "ก", 0xa1),
            ("ISO_IR 13", "ﾔ", 0xd4),
        ] {
            let mut ds = Dataset::new();
            ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, name);
            let charset = Charset::default().for_dataset(&ds);
            assert_eq!(charset.encode(Vr::LO, text).unwrap().as_ref(), [raw]);
            assert_eq!(charset.decode(Vr::LO, &[raw], false).as_deref(), Some(text));
        }
        let mut ds = Dataset::new();
        ds.put_string(SPECIFIC_CHARACTER_SET, Vr::CS, "GBK");
        ds.put_string(PATIENT_NAME, Vr::PN, "王^小东");
        assert_eq!(roundtrip(&ds).get_string(PATIENT_NAME), Some("王^小东"));
    }
}
