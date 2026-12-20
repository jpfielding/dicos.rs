use super::{invalid, read_header, skip_fill, walk_ranges, CodecError};

/// Units for the horizontal and vertical JFIF densities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DensityUnit {
    /// Relative horizontal and vertical densities without a physical scale.
    #[default]
    AspectRatio = 0,
    DotsPerInch = 1,
    DotsPerCentimeter = 2,
}

/// JFIF APP0 density. Both values must be nonzero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JfifDensity {
    pub x: u16,
    pub y: u16,
    pub unit: DensityUnit,
}

impl JfifDensity {
    pub(super) fn validate(self) -> Result<(), CodecError> {
        if self.x == 0 || self.y == 0 {
            return Err(invalid("zero JFIF density"));
        }
        Ok(())
    }

    pub(super) fn write_fields(self, fields: &mut [u8]) {
        fields[0] = self.unit as u8;
        fields[1..3].copy_from_slice(&self.x.to_be_bytes());
        fields[3..5].copy_from_slice(&self.y.to_be_bytes());
    }

    fn parse(body: &[u8]) -> Result<Self, CodecError> {
        if body.len() < 14
            || body[5] != 1
            || body[6] > 2
            || body.len() != 14 + 3 * usize::from(body[12]) * usize::from(body[13])
        {
            return Err(invalid("invalid JFIF version or thumbnail"));
        }
        let unit = match body[7] {
            0 => DensityUnit::AspectRatio,
            1 => DensityUnit::DotsPerInch,
            2 => DensityUnit::DotsPerCentimeter,
            _ => return Err(invalid("invalid JFIF density unit")),
        };
        let density = Self {
            x: u16::from_be_bytes([body[8], body[9]]),
            y: u16::from_be_bytes([body[10], body[11]]),
            unit,
        };
        density.validate()?;
        Ok(density)
    }
}

// Record the density field offset, excluding any FF marker fill bytes.
struct Inspection {
    field: Option<(usize, JfifDensity)>,
    adobe_conflict: bool,
}

fn inspect(frame: &[u8]) -> Result<Inspection, CodecError> {
    let mut found = None;
    let mut adobe_conflict = false;
    walk_ranges(frame, |segment, range| {
        let body = segment.body;
        if segment.code == 0xe0 && body.starts_with(b"JFIF\0") {
            if found.is_some() {
                return Err(invalid("duplicate JFIF marker"));
            }
            found = Some((range.end - body.len() + 7, JfifDensity::parse(body)?));
        }
        if segment.code == 0xee && body.starts_with(b"Adobe") && body.get(11) != Some(&1) {
            adobe_conflict = true;
        }
        Ok(())
    })?;
    Ok(Inspection {
        field: found,
        adobe_conflict,
    })
}

/// Read the density in a JFIF 1.00–1.02 APP0 marker. Returns None when absent.
/// Checks marker framing through EOI without decoding the image.
pub fn read_jfif_density(frame: &[u8]) -> Result<Option<JfifDensity>, CodecError> {
    Ok(inspect(frame)?.field.map(|(_, density)| density))
}

/// Update the five JFIF density bytes, retaining any thumbnail and version.
/// If absent, insert JFIF 1.01 after SOI for grayscale or conventional YCbCr
/// (component IDs 1, 2, 3) with no conflicting Adobe color declaration.
/// No pixels or Exif fields are changed.
pub fn write_jfif_density(frame: &[u8], density: JfifDensity) -> Result<Vec<u8>, CodecError> {
    density.validate()?;
    let inspection = inspect(frame)?;
    let (mut out, at) = if let Some((offset, _)) = inspection.field {
        (frame.to_vec(), offset)
    } else {
        let header = read_header(frame)?;
        if header.components.len() != 1
            && (inspection.adobe_conflict || !header.components.iter().map(|c| c.id).eq([1, 2, 3]))
        {
            return Err(invalid("JFIF requires grayscale or YCbCr"));
        }
        let pos = frame.len() - skip_fill(frame).len() + 2;
        let mut out = Vec::with_capacity(frame.len() + 18);
        out.extend_from_slice(&frame[..pos]);
        out.extend_from_slice(b"\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        out.extend_from_slice(&frame[pos..]);
        (out, pos + 11)
    };
    density.write_fields(&mut out[at..at + 5]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAY: &[u8] = &[
        255, 216, 255, 254, 0, 3, 42, 255, 192, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0, 255, 218, 0, 8,
        1, 1, 0, 0, 63, 0, 255, 0, 255, 217, 0,
    ];
    const DPI: JfifDensity = JfifDensity {
        x: 300,
        y: 600,
        unit: DensityUnit::DotsPerInch,
    };

    #[test]
    fn insert_and_update() {
        assert_eq!(read_jfif_density(GRAY).unwrap(), None);
        let mut frame = write_jfif_density(GRAY, DPI).unwrap();
        assert_eq!(read_jfif_density(&frame).unwrap(), Some(DPI));
        assert_eq!(&frame[20..], &GRAY[2..]);
        frame[5] += 3;
        frame[12] = 2;
        frame.splice(18..20, [1, 1, 42, 43, 44]);
        frame.insert(2, 255);
        for unit in [DensityUnit::AspectRatio, DensityUnit::DotsPerCentimeter] {
            let density = JfifDensity {
                x: 1,
                y: u16::MAX,
                unit,
            };
            let updated = write_jfif_density(&frame, density).unwrap();
            assert_eq!(read_jfif_density(&updated).unwrap(), Some(density));
            assert_eq!(&updated[..14], &frame[..14]);
            assert_eq!(&updated[19..], &frame[19..]);
        }
    }

    #[test]
    fn reject_invalid_density_and_thumbnail() {
        assert!(write_jfif_density(GRAY, JfifDensity { x: 0, ..DPI }).is_err());
        let frame = write_jfif_density(GRAY, DPI).unwrap();
        for (range, value) in [
            (11..12, 2),
            (12..13, 3),
            (13..14, 3),
            (14..16, 0),
            (16..18, 0),
            (18..20, 1),
        ] {
            let mut bad = frame.clone();
            bad[range].fill(value);
            assert!(read_jfif_density(&bad).is_err());
            assert!(write_jfif_density(&bad, DPI).is_err());
        }
        let duplicate = super::super::write_marker(&frame, 0xe0, &frame[6..20]).unwrap();
        assert!(read_jfif_density(&duplicate).is_err());
    }

    #[test]
    fn avoid_relabeling_rgb() {
        let mut color = GRAY.to_vec();
        color[10] = 17;
        color[16] = 3;
        color.splice(20..20, [2, 17, 0, 3, 17, 0]);
        assert!(write_jfif_density(&color, DPI).is_ok());
        let adobe = super::super::write_marker(&color, 0xee, b"Adobe\0\x64\0\0\0\0\0").unwrap();
        assert!(write_jfif_density(&adobe, DPI).is_err());
        for (i, c) in b"RGB".iter().enumerate() {
            color[17 + i * 3] = *c;
        }
        assert!(write_jfif_density(&color, DPI).is_err());
    }
}
