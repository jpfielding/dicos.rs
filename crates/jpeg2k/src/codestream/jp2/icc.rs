//! JP2 color profiles. Restricted matrix and grayscale curves borrow the
//! original bytes. The optional ICC engine handles lookup transforms.
use super::{ByteReader, CodecError};

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JP2 ICC input profile".into())
}

enum Curve<'a> {
    Linear,
    Gamma(f64),
    Parametric(Box<[f64; 7]>),
    Table(&'a [u8]),
}

impl<'a> Curve<'a> {
    fn parse(tag: &'a [u8]) -> Result<Self, CodecError> {
        if let Some(data) = tag.strip_prefix(b"para\0\0\0\0") {
            // ICC.1:2022 Tables 67–68. Expand types 1–3 to the two
            // branches of type 4 so rendering needs only one comparison.
            let mut reader = ByteReader::new(data);
            let kind = usize::from(reader.read_u16()?);
            let count = *[1, 3, 4, 5, 7].get(kind).ok_or_else(invalid)?;
            if reader.read_u16()? != 0 || data.len() != 4 + 4 * count {
                return Err(invalid());
            }
            let mut params = [0.; 7];
            for p in &mut params[..count] {
                *p = f64::from(reader.read_u32()? as i32) / 65536.;
            }
            let [g, a, b, c, d, ..] = params;
            if g <= 0. || (kind != 0 && a <= 0.) {
                return Err(invalid());
            }
            if kind == 0 {
                return Ok(Self::Gamma(g));
            }
            if kind <= 2 {
                params = [g, a, b, 0., -b / a, c, c];
            } else if d <= 1. && a * d.max(0.) + b < 0. {
                return Err(invalid());
            }
            return Ok(Self::Parametric(Box::new(params)));
        }
        let Some(data) = tag.strip_prefix(b"curv\0\0\0\0") else {
            return Err(invalid());
        };
        let count = ByteReader::new(data).read_u32()? as usize;
        let data = &data[4..];
        if count.checked_mul(2) != Some(data.len()) {
            return Err(invalid());
        }
        match count {
            0 => Ok(Self::Linear),
            1 => {
                let gamma = u16::from_be_bytes([data[0], data[1]]);
                if gamma == 0 {
                    return Err(invalid());
                }
                Ok(Self::Gamma(f64::from(gamma) / 256.0))
            }
            _ => Ok(Self::Table(data)),
        }
    }

    fn linearize(&self, x: f64) -> f64 {
        match self {
            Self::Linear => x,
            Self::Gamma(gamma) => x.powf(*gamma),
            Self::Parametric(params) => {
                let [g, a, b, c, d, e, f] = **params;
                if x >= d {
                    ((a * x + b).max(0.).powf(g) + e).clamp(0., 1.)
                } else {
                    (c * x + f).clamp(0., 1.)
                }
            }
            Self::Table(data) => {
                let last = data.len() / 2 - 1;
                let pos = x * last as f64;
                let i = (pos as usize).min(last - 1);
                let at = |n: usize| f64::from(u16::from_be_bytes([data[2 * n], data[2 * n + 1]]));
                let a = at(i);
                (a + (pos - i as f64) * (at(i + 1) - a)) / 65535.0
            }
        }
    }
}

// Inverse of the D50-adapted sRGB primaries (Little CMS sRGB profile).
// Convert columns just once, before rendering any pixels.
fn primary(tag: &[u8]) -> Result<[f64; 3], CodecError> {
    let Some(data) = tag.strip_prefix(b"XYZ \0\0\0\0") else {
        return Err(invalid());
    };
    if data.len() != 12 {
        return Err(invalid());
    }
    let mut br = ByteReader::new(data);
    let mut fixed = || br.read_u32().map(|n| f64::from(n as i32) / 65536.0);
    let (x, y, z) = (fixed()?, fixed()?, fixed()?);
    Ok([
        3.1341863642368204 * x - 1.6172089589982757 * y - 0.4906940640063843 * z,
        -0.9787485041906946 * x + 1.916130096773587 * y + 0.03343339915999565 * z,
        0.0719639278022468 * x - 0.2289938734532033 * y + 1.4057537328964445 * z,
    ])
}

pub(super) enum Profile<'a> {
    Restricted(Shaper<'a>),
    #[cfg(feature = "icc")]
    Managed {
        channels: usize,
        transform: Box<rusty_icc::Transform>,
    },
}

impl<'a> Profile<'a> {
    pub(super) fn from_box(method: u8, bytes: &'a [u8]) -> Result<Self, CodecError> {
        Self::parse(method, bytes, false)
    }

    // Decode older files with lookup profiles for compatibility, but never
    // write them as restricted JP2 profiles (T.800 Table I.9).
    pub(super) fn restricted_channels(bytes: &'a [u8]) -> Result<usize, CodecError> {
        Ok(Self::parse(2, bytes, true)?.channels())
    }

    fn parse(method: u8, bytes: &'a [u8], writing: bool) -> Result<Self, CodecError> {
        if bytes.len() < 132
            || ByteReader::new(bytes).read_u32()? as usize != bytes.len()
            || &bytes[36..40] != b"acsp"
        {
            return Err(invalid());
        }
        if method == 2
            && (!matches!(bytes[8], 2 | 4) || !matches!(&bytes[12..16], b"scnr" | b"mntr"))
        {
            return Err(CodecError::Unsupported(
                "expected JP2 ICC input or display profile".into(),
            ));
        }
        let count = ByteReader::new(&bytes[128..]).read_u32()? as usize;
        if count > (bytes.len() - 132) / 12 {
            return Err(invalid());
        }
        let end = 132 + count * 12;
        let tags = bytes[132..end].chunks_exact(12);
        let mut lookup = false;
        for entry in tags.clone() {
            let mut br = ByteReader::new(&entry[4..]);
            let offset = br.read_u32()? as usize;
            let size = br.read_u32()? as usize;
            if offset < end
                || offset % 4 != 0
                || size < 8
                || size > bytes.len().saturating_sub(offset)
            {
                return Err(invalid());
            }
            lookup |= matches!(&entry[..3], b"A2B" | b"D2B");
        }
        if method == 2 && !lookup && &bytes[20..24] == b"XYZ " {
            // ICC.1 Annex G, Tables G.2, G.3, G.5 and G.6. Keep the
            // reader tolerant of existing profiles missing descriptive tags.
            if writing {
                for key in [b"desc", b"cprt", b"wtpt"] {
                    if tags.clone().filter(|entry| &entry[..4] == key).count() != 1 {
                        return Err(invalid());
                    }
                }
            }
            return Shaper::parse(bytes, tags).map(Self::Restricted);
        }
        if writing {
            return Err(CodecError::Unsupported(
                "restricted JP2 requires a grayscale or matrix RGB profile with XYZ PCS".into(),
            ));
        }
        #[cfg(not(feature = "icc"))]
        return Err(CodecError::Unsupported(
            "extended ICC color requires the icc feature".into(),
        ));
        #[cfg(feature = "icc")]
        {
            use rusty_icc::{ColorSpace, Intent, Layout, Transform};
            if !matches!(bytes[8], 2 | 4) || !matches!(&bytes[20..24], b"XYZ " | b"Lab ") {
                return Err(invalid());
            }
            let profile = rusty_icc::Profile::new_from_slice(bytes).map_err(|_| invalid())?;
            let (channels, layout) = match profile.header.color_space {
                ColorSpace::Gray => (1, Layout::Gray),
                ColorSpace::Rgb => (3, Layout::Rgb),
                _ => return Err(CodecError::Unsupported("JP2 ICC input color space".into())),
            };
            if layout == Layout::Rgb
                && profile.header.pcs == ColorSpace::Lab
                && profile
                    .a2b(Intent::Perceptual)
                    .map_err(|_| invalid())?
                    .is_none()
            {
                return Err(invalid());
            }
            let transform = Transform::new(
                &profile,
                layout,
                &rusty_icc::Profile::new_srgb(),
                Layout::Rgb,
                Intent::Perceptual,
                Default::default(),
            )
            .map_err(|_| invalid())?;
            Ok(Self::Managed {
                channels,
                transform: Box::new(transform),
            })
        }
    }

    pub(super) fn channels(&self) -> usize {
        match self {
            Self::Restricted(p) => {
                if p.primaries.is_some() {
                    3
                } else {
                    1
                }
            }
            #[cfg(feature = "icc")]
            Self::Managed { channels, .. } => *channels,
        }
    }

    pub(super) fn render(&self, samples: [f64; 3], max: i64) -> Result<[i64; 3], CodecError> {
        match self {
            Self::Restricted(p) => Ok(p.render(samples, max)),
            #[cfg(feature = "icc")]
            Self::Managed {
                channels,
                transform,
            } => {
                let input = samples.map(|n| n as f32);
                let mut rgb = [0f32; 3];
                transform
                    .transform(&input[..*channels], &mut rgb)
                    .map_err(|_| invalid())?;
                Ok(rgb.map(|x| (f64::from(x.clamp(0., 1.)) * max as f64).round() as i64))
            }
        }
    }
}

pub(super) struct Shaper<'a> {
    curves: [Curve<'a>; 3],
    primaries: Option<[[f64; 3]; 3]>,
}

impl<'a> Shaper<'a> {
    fn parse(bytes: &'a [u8], tags: std::slice::ChunksExact<'a, u8>) -> Result<Self, CodecError> {
        let tag = |key: &[u8; 4]| {
            let mut matching = tags.clone().filter(|entry| &entry[..4] == key);
            let entry = matching.next().ok_or_else(invalid)?;
            if matching.next().is_some() {
                return Err(invalid());
            }
            let mut br = ByteReader::new(&entry[4..]);
            let start = br.read_u32()? as usize;
            let len = br.read_u32()? as usize;
            Ok(&bytes[start..start + len])
        };
        match &bytes[16..20] {
            b"GRAY" => Ok(Self {
                curves: [Curve::parse(tag(b"kTRC")?)?, Curve::Linear, Curve::Linear],
                primaries: None,
            }),
            b"RGB " => Ok(Self {
                curves: [
                    Curve::parse(tag(b"rTRC")?)?,
                    Curve::parse(tag(b"gTRC")?)?,
                    Curve::parse(tag(b"bTRC")?)?,
                ],
                primaries: Some([
                    primary(tag(b"rXYZ")?)?,
                    primary(tag(b"gXYZ")?)?,
                    primary(tag(b"bXYZ")?)?,
                ]),
            }),
            _ => Err(CodecError::Unsupported("JP2 ICC input color space".into())),
        }
    }

    pub(super) fn render(&self, samples: [f64; 3], max: i64) -> [i64; 3] {
        let linear = |i: usize| self.curves[i].linearize(samples[i]);
        let encode = |v| super::srgb(v, max);
        let Some([r, g, b]) = self.primaries else {
            return [encode(linear(0)); 3];
        };
        let [x, y, z] = [0, 1, 2].map(linear);
        std::array::from_fn(|i| encode(r[i] * x + g[i] * y + b[i] * z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray() -> Vec<u8> {
        let mut data = vec![0u8; 158];
        data[..4].copy_from_slice(&158u32.to_be_bytes());
        data[8] = 2;
        data[12..24].copy_from_slice(b"scnrGRAYXYZ ");
        data[36..40].copy_from_slice(b"acsp");
        data[131] = 1;
        data[132..136].copy_from_slice(b"kTRC");
        data[139] = 144;
        data[143] = 14;
        data[144..148].copy_from_slice(b"curv");
        data[155] = 1;
        data[156] = 2;
        data
    }

    #[test]
    fn parametric_curve_branches_and_lengths() {
        fn tag(kind: u16, values: &[f64]) -> Vec<u8> {
            let mut bytes = b"para\0\0\0\0".to_vec();
            bytes.extend(kind.to_be_bytes());
            bytes.extend([0; 2]);
            for &v in values {
                bytes.extend(((v * 65536.) as i32).to_be_bytes());
            }
            bytes
        }
        for (kind, params, expected) in [
            (0, &[2.][..], [0.0625, 0.25, 1.]),
            (1, &[2., 1., -0.5], [0., 0., 0.25]),
            (2, &[2., 1., -0.5, 0.125], [0.125, 0.125, 0.375]),
            (3, &[2., 1., 0., 0.25, 0.5], [0.0625, 0.25, 1.]),
            (4, &[2., 1., 0., 0.25, 0.5, 0.25, 0.125], [0.1875, 0.5, 1.]),
        ] {
            let bytes = tag(kind, params);
            let curve = Curve::parse(&bytes).unwrap();
            assert_eq!([0.25, 0.5, 1.].map(|x| curve.linearize(x)), expected);
            for n in 0..bytes.len() {
                assert!(Curve::parse(&bytes[..n]).is_err());
            }
        }
        for data in [
            tag(0, &[0.]),
            tag(1, &[1., 0., 0.]),
            tag(3, &[1., 1., -0.5, 1., 0.25]),
            tag(5, &[1.]),
        ] {
            assert!(Curve::parse(&data).is_err());
        }
    }

    #[test]
    fn incomplete_gray_profile_is_readable_but_not_writable() {
        let profile = gray();
        let image = crate::PlanarImage {
            width: 1,
            height: 1,
            origin: (0, 0),
            components: vec![crate::ComponentPlane {
                width: 1,
                height: 1,
                sampling: (1, 1),
                precision: 36,
                signed: false,
                samples: vec![1u64 << 35],
            }],
        };
        let mut bytes = Vec::new();
        let options = crate::Jpeg2kOptions {
            num_decomp_levels: 0,
            ..Default::default()
        };
        assert!(crate::encode_jp2_planar64(
            &image,
            crate::Jp2ColorSpace::RestrictedIcc(&profile),
            &options,
            &mut bytes,
        )
        .is_err());
        assert!(bytes.is_empty());
        crate::encode_jp2_planar64(&image, crate::Jp2ColorSpace::Gray, &options, &mut bytes)
            .unwrap();
        assert_eq!(
            crate::decode_rgb64(&bytes, 1, 1, Default::default()).unwrap(),
            [[1u64 << 35; 3]]
        );
        assert_eq!(
            crate::decode_planar64(&bytes, Default::default()).unwrap(),
            image
        );
    }

    #[test]
    fn gray_gamma_and_table_endpoints() {
        let data = gray();
        let p = Profile::from_box(2, &data).unwrap();
        assert_eq!(p.channels(), 1);
        assert_eq!(p.render([128. / 255., 0., 0.], 255).unwrap(), [137; 3]);
        let curve = Curve::parse(b"curv\0\0\0\0\0\0\0\x03\0\0\x40\0\xff\xff").unwrap();
        assert_eq!(curve.linearize(0.0), 0.0);
        assert_eq!(curve.linearize(0.25), 8192.0 / 65535.0);
        assert_eq!(curve.linearize(1.0), 1.0);
    }

    #[cfg(feature = "icc")]
    #[test]
    fn restricted_lab_lookup() {
        use rusty_icc::{Clut, ColorSpace, LegacyLut, Lut, ProfileClass, Tag};
        let mut profile = rusty_icc::Profile::new_srgb();
        profile.header.version = 0x02100000;
        profile.header.class = ProfileClass::Input;
        profile.header.pcs = ColorSpace::Lab;
        for sig in [b"rTRC", b"gTRC", b"bTRC", b"rXYZ", b"gXYZ", b"bXYZ"] {
            profile.remove_tag(*sig);
        }
        // In v2 Lab, white is 0xff00 and neutral a* and b* are 0x8000.
        profile.set_tag(
            *b"A2B0",
            Tag::Lut(Lut::Lut16(LegacyLut {
                matrix: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
                input_tables: vec![vec![0, 65535]; 3],
                output_tables: vec![vec![0, 65535]; 3],
                clut: Clut {
                    grid: vec![2; 3],
                    outputs: 3,
                    precision: 2,
                    data: (0..8)
                        .flat_map(|i| [if i & 2 == 0 { 0 } else { 0xff00 }, 0x8000, 0x8000])
                        .collect(),
                },
            })),
        );
        let data = profile.encode();
        assert!(Profile::restricted_channels(&data).is_err());
        let p = Profile::from_box(2, &data).unwrap();
        assert_eq!(p.channels(), 3);
        assert_eq!(p.render([1., 0., 1.], 255).unwrap(), [0; 3]);
        assert_eq!(p.render([0., 1., 0.], 255).unwrap(), [255; 3]);
        assert_eq!(p.render([0., 128. / 255., 0.], 255).unwrap(), [119; 3]);
    }

    #[test]
    fn reject_bad_profiles_before_rendering() {
        let data = gray();
        for n in 0..data.len() {
            let mut truncated = data[..n].to_vec();
            if n >= 4 {
                truncated[..4].copy_from_slice(&(n as u32).to_be_bytes());
            }
            assert!(Profile::from_box(2, &truncated).is_err());
        }
        for (index, value) in [
            (8, 3),
            (12, 0),
            (36, 0),
            (128, 0xff),
            (139, 132),
            (139, 145),
            (140, 0xff),
            (144, 0),
            (152, 0xff),
            (156, 0),
        ] {
            let mut bad = data.clone();
            bad[index] = value;
            assert!(Profile::from_box(2, &bad).is_err(), "offset {index}");
        }
    }
}
