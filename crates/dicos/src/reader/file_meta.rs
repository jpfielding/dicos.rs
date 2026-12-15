//! Opt-in Part 10 checks. The compatibility reader can infer missing metadata.
use super::{checked_alloc, parse_value, DicosReader, DEFAULT_MAX_ELEMENT_LENGTH};
use crate::{modality::invalid, tag, transfer, uid, Dataset, DicosError, Element, Tag, Value, Vr};
use std::io::Read;

/// Read a DICOS file with checked Part 10 metadata, DICOS identity and
/// registered attributes. Check tag order and lengths in the body and each
/// sequence item. Rejects parse warnings. For recovery use [`super::parse`].
/// This is not an edition-specific IOD conformance check.
pub fn parse_dicos(reader: impl Read) -> Result<Dataset, DicosError> {
    parse_dicos_with_limit(reader, DEFAULT_MAX_ELEMENT_LENGTH)
}

/// Like [`parse_dicos`] with a per-element allocation limit in bytes.
pub fn parse_dicos_with_limit(
    reader: impl Read,
    max_element_bytes: usize,
) -> Result<Dataset, DicosError> {
    let mut reader = DicosReader::new(reader, max_element_bytes);
    reader.checked = true;
    reader.read_preamble()?;
    let metadata = reader.read_file_meta()?;
    let syntax = transfer::raw_syntax(uid::required_uid(&metadata, tag::TRANSFER_SYNTAX_UID)?)?;
    let (ds, warnings) = reader.read_encoded_body(metadata, syntax)?;
    if let Some(warning) = warnings.first() {
        return Err(DicosError::Validation(warning.to_string()));
    }
    ds.validate_dicos_file()?;
    Ok(ds)
}

impl<R: Read> DicosReader<R> {
    fn read_file_meta(&mut self) -> Result<Dataset, DicosError> {
        let group = tag::FILE_META_INFORMATION_GROUP_LENGTH;
        let mut header = [0; 8];
        self.read_exact_ctx(&mut header, "file meta group length header")?;
        if header != *b"\x02\0\0\0UL\x04\0" {
            return Err(invalid(group, "expected a leading UL of length four"));
        }
        if self.max_element_bytes < 4 {
            return Err(DicosError::LengthExceedsLimit {
                length: 4,
                limit: self.max_element_bytes,
            });
        }
        let length = self.read_u32_ctx("file meta group length")?;
        let mut ds = Dataset::new();
        ds.insert(Element::new(group, Vr::UL, Value::U32(length)));
        let mut previous = group;
        // Never allocate an entire group from its declared length. Bound reads
        // at the exact boundary even if the next bytes are a DEFLATE stream.
        let start = self.bytes_read;
        let end = start + u64::from(length);
        let mut meta = DicosReader::new(
            self.inner.by_ref().take(u64::from(length)),
            self.max_element_bytes,
        );
        meta.checked = self.checked;
        meta.bytes_read = start;
        while meta.bytes_read < end {
            let key = meta.read_tag_required("file meta tag")?;
            if !key.is_group_0002() || key <= previous {
                return Err(invalid(key, "expected group 0002 in increasing tag order"));
            }
            previous = key;
            let (vr, vl) = meta.read_explicit_vr_header(None)?;
            let vr = vr.unwrap_or(Vr::UN);
            check_meta_vr(key, vr)?;
            if vl == super::UNDEFINED_LENGTH && vr != Vr::SQ {
                return Err(invalid(key, "undefined file meta value length"));
            }
            if vl != super::UNDEFINED_LENGTH
                && (vl % 2 != 0 || u64::from(vl) > end - meta.bytes_read)
            {
                return Err(invalid(key, "invalid file meta value length"));
            }
            let elem = if vr.is_string() {
                // Validate before parse_value removes padding or splits values.
                let mut bytes = checked_alloc(vl, meta.max_element_bytes)?;
                meta.read_exact_ctx(&mut bytes, "file meta text")?;
                if vr == Vr::UI && !bytes.is_empty() {
                    let raw = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
                    let s =
                        std::str::from_utf8(raw).map_err(|_| invalid(key, "expected ASCII UID"))?;
                    uid::check_uid(key, s)?;
                } else if matches!(vr, Vr::AE | Vr::SH | Vr::UR)
                    && (bytes.iter().any(|b| !(32..=126).contains(b))
                        || (vr != Vr::UR && bytes.len() > 16)
                        || (vr == Vr::AE && !bytes.is_empty() && bytes.iter().all(|&b| b == b' ')))
                {
                    return Err(invalid(key, "invalid file meta text or padding"));
                }
                Element::new(key, vr, parse_value(vr, bytes))
            } else {
                meta.read_element_value(key, vr, vl, 0)?
            };
            ds.insert(elem);
        }
        self.bytes_read = end;
        Ok(ds)
    }
}

fn check_meta_vr(key: Tag, vr: Vr) -> Result<(), DicosError> {
    if vr == Vr::UN || tag::dictionary(key).is_some_and(|(_, expected)| expected != vr) {
        return Err(invalid(key, "invalid file meta VR"));
    }
    Ok(())
}

impl Dataset {
    pub(crate) fn validate_file_meta(&self) -> Result<(), DicosError> {
        for elem in self.iter().filter(|e| e.tag.is_group_0002()) {
            let key = elem.tag;
            if key == tag::FILE_META_INFORMATION_GROUP_LENGTH {
                continue; // Recomputed at serialization.
            }
            check_meta_vr(key, elem.vr)?;
            // PS3.5 §7.4.5 permits zero-length Type 3 elements.
            if matches!(&elem.value, Value::Str(s) if s.is_empty())
                && matches!(elem.vr, Vr::AE | Vr::SH | Vr::UR)
            {
                continue;
            }
            match key {
                tag::IMPLEMENTATION_VERSION_NAME
                | tag::SOURCE_APPLICATION_ENTITY_TITLE
                | tag::SENDING_APPLICATION_ENTITY_TITLE
                | tag::RECEIVING_APPLICATION_ENTITY_TITLE => {
                    if !matches!(&elem.value, Value::Str(s) if s.len() <= 16 && (elem.vr != Vr::AE || !s.trim().is_empty())
                        && s.bytes().all(|b| (32..=126).contains(&b) && b != b'\\'))
                    {
                        return Err(invalid(
                            key,
                            "expected one printable ASCII value up to 16 characters",
                        ));
                    }
                }
                tag::SOURCE_PRESENTATION_ADDRESS
                | tag::SENDING_PRESENTATION_ADDRESS
                | tag::RECEIVING_PRESENTATION_ADDRESS => {
                    if !matches!(&elem.value, Value::Str(s) if presentation_address(s)) {
                        return Err(invalid(key, "invalid DICOM presentation address"));
                    }
                }
                tag::PRIVATE_INFORMATION_CREATOR_UID => {
                    uid::required_uid(self, key)?;
                    if !self.contains(tag::PRIVATE_INFORMATION) {
                        return Err(invalid(
                            tag::PRIVATE_INFORMATION,
                            "missing private information",
                        ));
                    }
                }
                tag::PRIVATE_INFORMATION => {
                    uid::required_uid(self, tag::PRIVATE_INFORMATION_CREATOR_UID)?;
                    if !matches!(&elem.value, Value::Bytes(bytes) if !bytes.is_empty()) {
                        return Err(invalid(key, "expected nonempty private information"));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

// PS3.10 §7.1.1.1. Check the address form without resolving it.
fn presentation_address(s: &str) -> bool {
    if !s.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return false;
    }
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("dicom") {
        rest.rsplit_once(':').is_some_and(|(host, port)| {
            !host.is_empty()
                && !host.contains(['/', '?', '#', '@'])
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok()
        })
    } else if scheme.eq_ignore_ascii_case("http") {
        rest.strip_prefix("//")
            .is_some_and(|url| !url.is_empty() && !url.starts_with(['/', '?', '#', ':']))
    } else {
        false
    }
}
