//! SPIFF APP8 headers and directories (ITU-T T.84 Annex F).
use crate::CodecError;

/// SPIFF fields in wire order. Enumerated values retain their numeric codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpiffHeader {
    pub major_version: u8,
    pub minor_version: u8,
    pub profile_id: u8,
    pub component_count: u8,
    pub height: u32,
    pub width: u32,
    pub color_space: u8,
    pub bits_per_sample: u8,
    pub compression_type: u8,
    pub resolution_units: u8,
    pub vertical_resolution: u32,
    pub horizontal_resolution: u32,
}

impl SpiffHeader {
    /// Build a SPIFF 2.0 header with square pixels and no physical units.
    /// The color space is explicit because three components need not be RGB.
    /// Common codes are 2 (unspecified), 8 (grayscale) and 10 (RGB).
    pub fn new(frame: &crate::ImageHeader<'_>, color_space: u8) -> Result<Self, CodecError> {
        Self::from_dimensions(
            frame.width,
            frame.height,
            frame.bits_per_sample,
            u8::try_from(frame.component_ids.len()).map_err(|_| invalid())?,
            color_space,
        )
    }

    /// Build the same SPIFF 2.0 header as [Self::new] before encoding the image.
    pub fn from_dimensions(
        width: u32,
        height: u32,
        bits_per_sample: u8,
        component_count: u8,
        color_space: u8,
    ) -> Result<Self, CodecError> {
        let header = Self {
            major_version: 2,
            minor_version: 0,
            profile_id: 0,
            component_count,
            height,
            width,
            color_space,
            bits_per_sample,
            compression_type: 6,
            resolution_units: 0,
            vertical_resolution: 1,
            horizontal_resolution: 1,
        };
        header.validate(width, height, bits_per_sample, usize::from(component_count))?;
        Ok(header)
    }
}

/// One directory entry, excluding the APP8 framing and tag bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpiffEntry<'a> {
    pub tag: u32,
    pub data: &'a [u8],
}

/// A JPEG-LS SPIFF wrapper. Entry payloads and image bytes borrow the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spiff<'a> {
    pub header: SpiffHeader,
    /// Directory order is preserved, excluding the end-of-directory entry.
    pub entries: Vec<SpiffEntry<'a>>,
    /// JPEG-LS stream beginning at the SOI in the final APP8 segment.
    pub image: &'a [u8],
}

fn invalid() -> CodecError {
    CodecError::InvalidData("malformed JPEG-LS SPIFF directory".into())
}

// Return the marker code and the bytes following it, accepting JPEG fill bytes.
fn marker(bytes: &[u8]) -> Option<(u8, &[u8])> {
    let mut rest = bytes.strip_prefix(&[0xff])?;
    while let Some(tail) = rest.strip_prefix(&[0xff]) {
        rest = tail;
    }
    let (&code, rest) = rest.split_first()?;
    Some((code, rest))
}

fn segment(rest: &[u8]) -> Result<(&[u8], &[u8]), CodecError> {
    let len = usize::from(u16::from_be_bytes(
        rest.get(..2).ok_or_else(invalid)?.try_into().unwrap(),
    ));
    let payload = rest.get(2..len).ok_or_else(invalid)?;
    Ok((payload, &rest[len..]))
}

/// Inspect the SPIFF wrapper without reading the enclosed image header or pixels.
///
/// Returns `None` for an ordinary JPEG-LS stream or a newer SPIFF revision.
/// As in CharLS, unknown directory tags and minor versions are retained.
/// A recognized header requires JPEG-LS compression and a complete directory.
/// Image dimensions and sample precision are checked separately by the decoder.
pub fn read_spiff(data: &[u8]) -> Result<Option<Spiff<'_>>, CodecError> {
    let mut entries = Vec::new();
    Ok(
        parse(data, |entry| entries.push(entry))?.map(|(header, image)| Spiff {
            header,
            image,
            entries,
        }),
    )
}

/// Visit SPIFF directory entries in wire order, excluding the end marker.
/// Each entry borrows its payload from `data`. No entry list is allocated.
/// As in [read_spiff], ordinary images and newer SPIFF revisions return
/// `None` without invoking the callback. A later directory error can occur
/// after earlier entries have been delivered.
pub fn visit_spiff_entries<'a>(
    data: &'a [u8],
    visit: impl FnMut(SpiffEntry<'a>),
) -> Result<Option<SpiffHeader>, CodecError> {
    Ok(parse(data, visit)?.map(|(header, _)| header))
}

pub(crate) fn inspect(data: &[u8]) -> Result<Option<(SpiffHeader, &[u8])>, CodecError> {
    parse(data, |_| {})
}

fn parse<'a>(
    data: &'a [u8],
    mut entry: impl FnMut(SpiffEntry<'a>),
) -> Result<Option<(SpiffHeader, &'a [u8])>, CodecError> {
    let Some((0xd8, mut rest)) = marker(data) else {
        return Ok(None);
    };
    let payload = loop {
        let Some((code @ (0xe0..=0xef | 0xfe), tail)) = marker(rest) else {
            return Ok(None);
        };
        let (payload, next) = segment(tail)?;
        rest = next;
        if code == 0xe8 && payload.starts_with(b"SPIFF\0") {
            break payload;
        }
    };
    if payload.len() < 30 {
        return Err(invalid());
    }
    if payload[6] > 2 {
        return Ok(None);
    }
    let word = |offset: usize| u32::from_be_bytes(payload[offset..offset + 4].try_into().unwrap());
    let header = SpiffHeader {
        major_version: payload[6],
        minor_version: payload[7],
        profile_id: payload[8],
        component_count: payload[9],
        height: word(10),
        width: word(14),
        color_space: payload[18],
        bits_per_sample: payload[19],
        compression_type: payload[20],
        resolution_units: payload[21],
        vertical_resolution: word(22),
        horizontal_resolution: word(26),
    };
    if header.compression_type != 6 {
        return Err(CodecError::Unsupported(
            "SPIFF compression is not JPEG-LS".into(),
        ));
    }

    loop {
        let Some((0xe8, tail)) = marker(rest) else {
            return Err(invalid());
        };
        let (payload, next) = segment(tail)?;
        let (tag, bytes) = payload.split_at_checked(4).ok_or_else(invalid)?;
        let tag = u32::from_be_bytes(tag.try_into().unwrap());
        if tag == 1 {
            if bytes != [0xff, 0xd8] {
                return Err(invalid());
            }
            return Ok(Some((header, &tail[6..])));
        }
        entry(SpiffEntry { tag, data: bytes });
        rest = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &[u8] = b"\xff\xd8\xff\xe8\0\x20SPIFF\0\x02\x03\0\x01\0\0\x01\x02\0\0\x03\x04\x08\x0c\x06\x01\0\0\x01\x2c\0\0\0\x48";
    const END: &[u8] = b"\xff\xe8\0\x08\0\0\0\x01\xff\xd8";

    #[test]
    fn borrows_directory_and_embedded_stream() {
        let data = [
            HEADER,
            b"\xff\xff\xe8\0\x09\x80\0\0\x04abc",
            END,
            b"\xff\xf7",
        ]
        .concat();
        let s = read_spiff(&data).unwrap().unwrap();
        assert_eq!((s.header.height, s.header.width), (258, 772));
        assert_eq!(
            (s.header.vertical_resolution, s.header.horizontal_resolution),
            (300, 72)
        );
        assert_eq!(s.header.minor_version, 3);
        assert_eq!(
            s.entries,
            [SpiffEntry {
                tag: 0x80000004,
                data: b"abc"
            }]
        );
        assert_eq!(
            s.entries[0].data.as_ptr(),
            data[HEADER.len() + 9..].as_ptr()
        );
        assert_eq!(s.image, b"\xff\xd8\xff\xf7");
    }

    #[test]
    fn unrelated_metadata_and_unknown_version() {
        let plain = b"\xff\xd8\xff\xe8\0\x07mrfx\x01\xff\xf7";
        assert_eq!(read_spiff(plain).unwrap(), None);
        let mut bytes = HEADER.to_vec();
        bytes[12] = 3;
        assert_eq!(read_spiff(&bytes).unwrap(), None);
    }

    #[test]
    fn rejects_malformed_directory() {
        let mut bytes = [HEADER, END].concat();
        for end in 4..bytes.len() {
            assert!(read_spiff(&bytes[..end]).is_err(), "{end}");
        }
        for i in [26, 36, 37, 39, 43, 44, 45] {
            bytes[i] ^= 1;
            assert!(read_spiff(&bytes).is_err(), "{i}");
            bytes[i] ^= 1;
        }
    }
}
