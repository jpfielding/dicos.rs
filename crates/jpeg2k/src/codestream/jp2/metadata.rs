use super::{malformed, next_box, split, CodecError, SIGNATURE};

/// A top-level JP2 or JPH metadata box, without the box header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jp2Metadata<T> {
    /// Raw XML bytes, without text decoding or XML validation.
    Xml(T),
    /// The 16-byte UUID and its associated binary data.
    Uuid([u8; 16], T),
}

/// Borrow the raw ICC profile from the first JP2 or JPH color specification.
/// Returns `None` for non-ICC color methods or an absent color specification.
/// Checks box framing only. Profile contents are returned without validation.
/// Raw codestreams have no container metadata and are rejected.
pub fn jp2_icc_profile(data: &[u8]) -> Result<Option<&[u8]>, CodecError> {
    if !data.starts_with(SIGNATURE) {
        return Err(malformed());
    }
    let Some(header) = split(data)?.header else {
        return Ok(None);
    };
    match super::Header::parse(header)?.color {
        Some([2 | 3, _, _, profile @ ..]) if !profile.is_empty() => Ok(Some(profile)),
        Some([2 | 3, ..] | [] | [_] | [_, _]) => Err(malformed()),
        _ => Ok(None),
    }
}

/// Visit top-level XML and UUID boxes in file order, borrowing their payloads.
/// Checks container framing without decoding pixels. Raw codestreams are rejected.
/// Earlier boxes may have been visited when a truncated UUID is encountered.
pub fn visit_jp2_metadata<'a>(
    data: &'a [u8],
    mut visit: impl FnMut(Jp2Metadata<&'a [u8]>),
) -> Result<(), CodecError> {
    let mut rest = data.strip_prefix(SIGNATURE).ok_or_else(malformed)?;
    split(data)?;
    while !rest.is_empty() {
        let (kind, body) = next_box(&mut rest)?;
        match &kind {
            b"xml " => visit(Jp2Metadata::Xml(body)),
            b"uuid" => {
                let (id, payload) = body.split_first_chunk().ok_or_else(malformed)?;
                visit(Jp2Metadata::Uuid(*id, payload));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: &[u8] = b"\0\0\0\x0ajp2c\xff\x4f";

    #[test]
    fn first_color_specification_controls_profile() {
        let mut data = SIGNATURE.to_vec();
        data.extend(b"\0\0\0\x20jp2h\0\0\0\x0ccolr\x03\0\0");
        let offset = data.len();
        data.extend(b"A\0\0\0\x0ccolr\x02\0\0B");
        data.extend(STREAM);
        let profile = jp2_icc_profile(&data).unwrap().unwrap();
        assert!(std::ptr::eq(profile, &data[offset..offset + 1]));
        let empty = [SIGNATURE, b"\0\0\0\x13jp2h\0\0\0\x0bcolr\x02\0\0", STREAM].concat();
        assert!(jp2_icc_profile(&empty).is_err());
        assert!(jp2_icc_profile(&[0xff, 0x4f]).is_err());
    }

    #[test]
    fn borrows_only_top_level_boxes_in_file_order() {
        for brand in [b"jp2 ", b"jph "] {
            let mut data = SIGNATURE.to_vec();
            data.extend(b"\0\0\0\x14ftyp");
            data.extend(brand);
            data.extend([0; 4]);
            data.extend(brand);
            // Ignore a nested XML box. The next XML uses XLBox.
            data.extend(b"\0\0\0\x10jp2h\0\0\0\x08xml ");
            data.extend(b"\0\0\0\x01xml ");
            data.extend(20u64.to_be_bytes());
            data.extend(b"<a/>");
            data.extend(STREAM);
            data.extend(b"\0\0\0\x08xml ");
            // A length of zero consumes the rest of the file.
            data.extend(b"\0\0\0\0uuid");
            data.extend([7; 16]);
            data.extend(b"\0\0\0\x08xml ");
            let mut boxes = Vec::new();
            visit_jp2_metadata(&data, |item| boxes.push(item)).unwrap();
            assert_eq!(
                boxes,
                [
                    Jp2Metadata::Xml(b"<a/>".as_slice()),
                    Jp2Metadata::Xml(&[]),
                    Jp2Metadata::Uuid([7; 16], b"\0\0\0\x08xml "),
                ]
            );
            let Jp2Metadata::Uuid(_, bytes) = boxes[2] else {
                unreachable!()
            };
            assert!(std::ptr::eq(bytes, &data[data.len() - 8..]));
        }
    }

    #[test]
    fn rejects_raw_missing_stream_and_truncated_boxes() {
        for data in [b"\xff\x4f".as_slice(), b"not boxed", SIGNATURE] {
            assert!(visit_jp2_metadata(data, |_| panic!()).is_err());
        }
        for tail in [
            b"\0\0\0\0uuid0123456789abcde".as_slice(),
            b"\0\0\0\x09xml ",
            b"\0\0\0\x01xml \0\0\0",
            b"\0\0\0\x01xml \0\0\0\0\0\0\0\x0f",
        ] {
            let data = [SIGNATURE, STREAM, tail].concat();
            assert!(visit_jp2_metadata(&data, |_| panic!()).is_err());
        }
    }
}
