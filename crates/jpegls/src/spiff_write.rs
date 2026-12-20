//! SPIFF header validation and lossless wrapping of JPEG-LS streams.
use crate::{read_header, CodecError, SpiffEntry, SpiffHeader};
use std::io::Write;

impl SpiffHeader {
    /// Check JPEG-LS profile, color and resolution fields against the image.
    pub fn validate(
        &self,
        width: u32,
        height: u32,
        bits_per_sample: u8,
        component_count: usize,
    ) -> Result<(), CodecError> {
        let color_matches = match self.color_space {
            2 => component_count != 0, // unspecified
            8 => component_count == 1,
            1 | 3 | 4 | 9..=11 | 14 => component_count == 3,
            12 | 13 => component_count == 4,
            _ => false,
        };
        if self.profile_id != 0
            || self.compression_type != 6
            || !color_matches
            || self.resolution_units > 2
            || self.vertical_resolution == 0
            || self.horizontal_resolution == 0
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS SPIFF header".into(),
            ));
        }
        if width == 0
            || height == 0
            || !(2..=16).contains(&bits_per_sample)
            || self.width != width
            || self.height != height
            || self.bits_per_sample != bits_per_sample
            || usize::from(self.component_count) != component_count
        {
            return Err(CodecError::InvalidData(
                "SPIFF header disagrees with JPEG-LS frame".into(),
            ));
        }
        Ok(())
    }
}

/// Wrap an existing JPEG-LS image in a SPIFF 2.0 header and APP8 directory.
/// The input SOI doubles as the end-of-directory payload. All original image
/// bytes are retained. Checks the image header and directory before writing,
/// without decoding or validating the entropy-coded scans.
pub fn write_spiff(
    encoded: &[u8],
    header: &SpiffHeader,
    entries: &[SpiffEntry<'_>],
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    if !encoded.starts_with(&[0xff, 0xd8]) {
        return Err(CodecError::InvalidData("missing JPEG-LS SOI".into()));
    }
    let frame = read_header(encoded)?;
    // Unknown SPIFF revisions are opaque APP8 data to the reader. Never
    // wrap those as a second directory either.
    if frame.metadata.iter().any(|segment| {
        matches!(segment, crate::MetadataSegment::Application(8, data) if data.starts_with(b"SPIFF\0"))
    }) {
        return Err(CodecError::InvalidData("nested SPIFF image".into()));
    }
    header.validate(
        frame.width,
        frame.height,
        frame.bits_per_sample,
        frame.component_ids.len(),
    )?;
    write_prefix(header, entries, out)?;
    out.write_all(encoded)?;
    Ok(())
}

// The caller validates the header against the frame, then supplies the
// embedded SOI as the last two bytes of the end-of-directory segment.
pub(crate) fn write_prefix(
    header: &SpiffHeader,
    entries: &[SpiffEntry<'_>],
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    if (header.major_version, header.minor_version) != (2, 0) {
        return Err(CodecError::Unsupported("expected SPIFF version 2.0".into()));
    }
    // Segment length includes its own two bytes and the four-byte tag.
    for entry in entries {
        if entry.tag == 1 || entry.data.len() > usize::from(u16::MAX) - 6 {
            return Err(CodecError::InvalidData(
                "invalid SPIFF directory entry".into(),
            ));
        }
    }
    out.write_all(b"\xff\xd8\xff\xe8\x00\x20SPIFF\0")?;
    out.write_all(&[
        header.major_version,
        header.minor_version,
        header.profile_id,
        header.component_count,
    ])?;
    out.write_all(&header.height.to_be_bytes())?;
    out.write_all(&header.width.to_be_bytes())?;
    out.write_all(&[
        header.color_space,
        header.bits_per_sample,
        header.compression_type,
        header.resolution_units,
    ])?;
    out.write_all(&header.vertical_resolution.to_be_bytes())?;
    out.write_all(&header.horizontal_resolution.to_be_bytes())?;
    for entry in entries {
        out.write_all(&[0xff, 0xe8])?;
        out.write_all(&(entry.data.len() as u16 + 6).to_be_bytes())?;
        out.write_all(&entry.tag.to_be_bytes())?;
        out.write_all(entry.data)?;
    }
    out.write_all(&[0xff, 0xe8, 0, 8, 0, 0, 0, 1])?;
    Ok(())
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;

    #[test]
    fn prefix_matches_wrapped_image() {
        let (image, header) = fixture();
        let built = SpiffHeader::from_dimensions(2, 1, 16, 1, header.color_space).unwrap();
        assert_eq!(
            built,
            SpiffHeader::new(&read_header(&image).unwrap(), header.color_space).unwrap()
        );
        assert!(SpiffHeader::from_dimensions(2, 1, 16, 1, 10).is_err());
        let entries = [SpiffEntry {
            tag: 6,
            data: b"title",
        }];
        let mut file = Vec::new();
        write_spiff(&image, &built, &entries, &mut file).unwrap();
        let mut prefix = Vec::new();
        write_prefix(&built, &entries, &mut prefix).unwrap();
        assert_eq!(prefix, file.strip_suffix(image.as_slice()).unwrap());
    }

    fn fixture() -> (Vec<u8>, SpiffHeader) {
        let mut image = Vec::new();
        crate::encode(&[16, 65535], 2, 1, &mut image).unwrap();
        let header = SpiffHeader {
            major_version: 2,
            minor_version: 0,
            profile_id: 0,
            component_count: 1,
            height: 1,
            width: 2,
            color_space: 8,
            bits_per_sample: 16,
            compression_type: 6,
            resolution_units: 1,
            vertical_resolution: 300,
            horizontal_resolution: 72,
        };
        (image, header)
    }

    #[test]
    fn directory_layout_preserves_entire_image() {
        let (image, header) = fixture();
        let mut out = Vec::new();
        let entries = [SpiffEntry {
            tag: 6,
            data: b"CT",
        }];
        write_spiff(&image, &header, &entries, &mut out).unwrap();
        assert_eq!(
            &out[..54],
            &[
                255, 216, 255, 232, 0, 32, 83, 80, 73, 70, 70, 0, 2, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0,
                2, 8, 16, 6, 1, 0, 0, 1, 44, 0, 0, 0, 72, 255, 232, 0, 8, 0, 0, 0, 6, 67, 84, 255,
                232, 0, 8, 0, 0, 0, 1,
            ]
        );
        assert_eq!(&out[54..], image);
        let parsed = crate::read_spiff(&out).unwrap().unwrap();
        assert_eq!(parsed.image, image);
        assert!(write_spiff(&out, &header, &[], &mut Vec::new()).is_err());
        out[12] = 3;
        assert!(write_spiff(&out, &header, &[], &mut Vec::new()).is_err());
    }

    #[test]
    fn directory_bounds_and_atomic_validation() {
        let (image, header) = fixture();
        let data = vec![0; 65530];
        let max = SpiffEntry {
            tag: 4,
            data: &data[..65529],
        };
        let mut valid = Vec::new();
        let mut padded = vec![0xff];
        padded.extend_from_slice(&image);
        assert!(write_spiff(&padded, &header, &[], &mut valid).is_err());
        assert!(valid.is_empty());
        write_spiff(&image, &header, &[max], &mut valid).unwrap();
        assert_eq!(&valid[38..40], &[255, 255]);
        for entry in [
            SpiffEntry { tag: 1, data: &[] },
            SpiffEntry {
                tag: 4,
                data: &data,
            },
        ] {
            let mut out = Vec::new();
            assert!(write_spiff(&image, &header, &[entry], &mut out).is_err());
            assert!(out.is_empty());
        }
    }

    #[test]
    fn invalid_headers_write_nothing() {
        let (image, h) = fixture();
        for bad in [
            SpiffHeader { width: 1, ..h },
            SpiffHeader { height: 2, ..h },
            SpiffHeader {
                bits_per_sample: 8,
                ..h
            },
            SpiffHeader {
                component_count: 3,
                color_space: 10,
                ..h
            },
            SpiffHeader {
                color_space: 10,
                ..h
            },
            SpiffHeader {
                resolution_units: 3,
                ..h
            },
            SpiffHeader {
                vertical_resolution: 0,
                ..h
            },
            SpiffHeader {
                horizontal_resolution: 0,
                ..h
            },
            SpiffHeader { profile_id: 1, ..h },
            SpiffHeader {
                compression_type: 5,
                ..h
            },
            SpiffHeader {
                major_version: 3,
                ..h
            },
        ] {
            let mut out = Vec::new();
            assert!(write_spiff(&image, &bad, &[], &mut out).is_err(), "{bad:?}");
            assert!(out.is_empty());
        }
    }
}
