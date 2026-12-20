//! DICOM ICC Profile Module (PS3.3 C.11.15).
use crate::{
    attributes::valid_text,
    img::Image,
    modality::{invalid, single},
    tag, Dataset, DicosError, Element, RgbImage, Value, Vr,
};
use rusty_icc::{Intent, Layout, Profile, Transform};

/// Well-known Color Space (0028,2002) terms from DICOM PS3.3 C.11.15.1.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbColorSpace {
    Srgb,
    AdobeRgb,
    RommRgb,
    DisplayP3,
}

impl std::str::FromStr for RgbColorSpace {
    type Err = DicosError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "SRGB" => Ok(Self::Srgb),
            "ADOBERGB" => Ok(Self::AdobeRgb),
            "ROMMRGB" => Ok(Self::RommRgb),
            "DISPLAYP3" => Ok(Self::DisplayP3),
            _ => Err(invalid(tag::COLOR_SPACE, "unrecognized RGB color space")),
        }
    }
}

impl RgbColorSpace {
    /// DICOM Code String for the color space.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Srgb => "SRGB",
            Self::AdobeRgb => "ADOBERGB",
            Self::RommRgb => "ROMMRGB",
            Self::DisplayP3 => "DISPLAYP3",
        }
    }

    fn profile(self) -> Result<Profile, DicosError> {
        use rusty_icc::{
            color::{Xy, D65_XY},
            Curve, ProfileClass,
        };

        let mut profile = match self {
            Self::Srgb => Profile::new_srgb(),
            Self::DisplayP3 => Profile::new_display_p3(),
            // Adobe RGB (1998) uses an exact exponent of 563/256.
            Self::AdobeRgb => Profile::new_rgb(
                D65_XY,
                [
                    Xy::new(0.64, 0.33),
                    Xy::new(0.21, 0.71),
                    Xy::new(0.15, 0.06),
                ],
                Curve::gamma(563. / 256.),
            )
            .map_err(profile_error)?,
            // ISO 22028-2 relative ROMM RGB. The linear toe ends at
            // 1/512 in linear light, or 1/32 in the encoded samples.
            Self::RommRgb => Profile::new_rgb(
                Xy::new(0.3457, 0.3585),
                [
                    Xy::new(0.7347, 0.2653),
                    Xy::new(0.1596, 0.8404),
                    Xy::new(0.0366, 0.0001),
                ],
                Curve::parametric(3, &[1.8, 1., 0., 1. / 16., 1. / 32.]).map_err(profile_error)?,
            )
            .map_err(profile_error)?,
        };
        profile.header.class = ProfileClass::Input;
        profile.set_description(self.as_str());
        Ok(profile)
    }
}

fn profile_error(error: rusty_icc::Error) -> DicosError {
    crate::CodecError::Backend {
        codec: "ICC",
        source: Box::new(error),
    }
    .into()
}

fn transform(data: &[u8]) -> Result<Transform, DicosError> {
    let Some(header) = data.get(..132) else {
        return Err(invalid(tag::ICC_PROFILE, "truncated ICC profile"));
    };
    let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    let data = crate::types::unpadded_icc(data);
    if size != data.len()
        || !matches!(data[8], 2 | 4)
        || &data[12..20] != b"scnrRGB "
        || !matches!(&data[20..24], b"Lab " | b"XYZ ")
    {
        return Err(invalid(
            tag::ICC_PROFILE,
            "expected an ICC v2 or v4 RGB input device profile with XYZ or Lab PCS",
        ));
    }
    rgb_transform(data)
}

pub(crate) fn rgb_transform(data: &[u8]) -> Result<Transform, DicosError> {
    to_srgb(&Profile::new_from_slice(data).map_err(profile_error)?)
}

fn to_srgb(profile: &Profile) -> Result<Transform, DicosError> {
    let intent = match profile.header.rendering_intent {
        0 => Intent::Perceptual,
        1 => Intent::RelativeColorimetric,
        2 => Intent::Saturation,
        3 => Intent::AbsoluteColorimetric,
        _ => return Err(invalid(tag::ICC_PROFILE, "invalid ICC rendering intent")),
    };
    if profile.header.pcs == rusty_icc::ColorSpace::Lab
        && profile.a2b(intent).map_err(profile_error)?.is_none()
    {
        return Err(invalid(
            tag::ICC_PROFILE,
            "RGB to Lab requires an input lookup table",
        ));
    }
    Transform::new(
        profile,
        Layout::Rgb,
        &Profile::new_srgb(),
        Layout::Rgb,
        intent,
        Default::default(),
    )
    .map_err(profile_error)
}

impl Dataset {
    /// Validate and replace the RGB input profile and optional Color Space label.
    /// Supply a label only when the profile describes that well-known space.
    pub fn set_icc_profile(
        &mut self,
        data: &[u8],
        color_space: Option<&str>,
    ) -> Result<(), DicosError> {
        if let Some(name) = color_space {
            if name.trim().is_empty() || !valid_text(Vr::CS, name) {
                return Err(invalid(tag::COLOR_SPACE, "expected one color space label"));
            }
        }
        transform(data)?;
        self.insert(Element::new(
            tag::ICC_PROFILE,
            Vr::OB,
            Value::Bytes(data.to_vec()),
        ));
        if let Some(name) = color_space {
            self.put_string(tag::COLOR_SPACE, Vr::CS, name);
        } else {
            self.remove(tag::COLOR_SPACE);
        }
        Ok(())
    }

    /// Describe existing RGB samples with a matching ICC v4 input profile
    /// and Color Space label. Does not convert or rewrite pixel data.
    pub fn set_rgb_color_space(&mut self, space: RgbColorSpace) -> Result<(), DicosError> {
        self.set_icc_profile(&space.profile()?.encode(), Some(space.as_str()))
    }

    /// Blend co-located frames as in [`Self::blend_frames`] and convert the
    /// clamped RGB result to 16-bit sRGB using the required dataset ICC profile.
    /// The profile applies after blending, before output quantization.
    pub fn blend_frames_srgb(&self, frames: &[usize]) -> Result<RgbImage, DicosError> {
        let data = self
            .icc_profile()?
            .ok_or_else(|| invalid(tag::ICC_PROFILE, "missing blending profile"))?;
        let profile = transform(data)?;
        let names = self.blend_names(frames)?;
        let mut pixels = self.blended_pixels(&names)?;
        let w = self.columns().unwrap_or_default().into();
        let h = self.rows().unwrap_or_default().into();
        render_float(w, h, Some(&profile), |buf| {
            for target in buf.chunks_exact_mut(3) {
                let rgb = pixels
                    .next()
                    .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing blended pixel"))??;
                target.copy_from_slice(&rgb.map(|v| v as f32));
            }
            Ok(())
        })
    }

    /// Decode a color frame, apply the dataset ICC profile after palette
    /// lookup or YBR conversion, and return full-range 16-bit sRGB samples.
    /// Without a dataset profile, use JPEG XL codestream color information,
    /// an embedded JPEG ICC profile or a recognized Color Space label.
    pub fn srgb_frame(&self, index: usize) -> Result<RgbImage, DicosError> {
        let profile = self.icc_profile()?.map(transform).transpose()?;
        #[cfg(feature = "jpeg-xl-decode")]
        if self.transfer_syntax().is_jpeg_xl() {
            return self.jxl_srgb_frame(index, profile);
        }
        let syntax = self.transfer_syntax();
        let embedded = if profile.is_none() && (syntax.is_jpeg_dct() || syntax.is_jpeg_lossless()) {
            self.jpeg_icc_profile(index)?
        } else {
            None
        };
        let profile = match (profile, embedded) {
            (Some(t), _) => Some(t),
            (None, Some(bytes)) => Some(rgb_transform(&bytes)?),
            (None, None) => match single(self, tag::COLOR_SPACE, Vr::CS)?.parse()? {
                RgbColorSpace::Srgb => None,
                space => Some(to_srgb(&space.profile()?)?),
            },
        };
        // A palette's output depth is independent of its index precision.
        let bits = if self.get_string(tag::PHOTOMETRIC_INTERPRETATION) == Some("PALETTE COLOR") {
            self.get(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR)
                .and_then(|e| e.value.as_u16s())
                .and_then(|v| v.get(2))
                .copied()
        } else {
            self.get_u16(tag::BITS_STORED)
        }
        .filter(|b| (1..=64).contains(b))
        .ok_or_else(|| invalid(tag::BITS_STORED, "invalid color precision"))?;
        match self.bits_allocated() {
            Some(24 | 32) => render(self.rgb32_frame(index)?, bits, profile.as_ref()),
            Some(40 | 48 | 56 | 64) => render(self.rgb64_frame(index)?, bits, profile.as_ref()),
            _ => render(self.rgb_frame(index)?, bits, profile.as_ref()),
        }
    }
}

fn render<T: Copy + Into<u64>>(
    image: Image<[T; 3]>,
    bits: u16,
    conversion: Option<&Transform>,
) -> Result<RgbImage, DicosError> {
    let max = u64::MAX >> (64 - bits);
    let mut src = image.data().iter().flatten().copied().map(|v| {
        let value = v.into();
        if value > max {
            return Err(invalid(
                tag::BITS_STORED,
                "color sample exceeds declared precision",
            ));
        }
        Ok(value)
    });
    if conversion.is_none() {
        let mut out = RgbImage::new(image.width(), image.height(), [0; 3]);
        for (value, sample) in src.zip(out.data_mut().iter_mut().flatten()) {
            *sample = ((u128::from(value?) * 65535 + u128::from(max / 2)) / u128::from(max)) as u16;
        }
        return Ok(out);
    }
    render_float(image.width(), image.height(), conversion, |buf| {
        for (sample, value) in buf.iter_mut().zip(src.by_ref()) {
            *sample = (value? as f64 / max as f64) as f32;
        }
        Ok(())
    })
}

/// Apply the profile before quantizing to 16 bits. Dark channels near
/// gamut boundaries are especially sensitive to rounding the input first.
pub(crate) fn render_float(
    width: u32,
    height: u32,
    conversion: Option<&Transform>,
    mut read: impl FnMut(&mut [f32]) -> Result<(), DicosError>,
) -> Result<RgbImage, DicosError> {
    let mut out = RgbImage::new(width, height, [0; 3]);
    let mut input = [0f32; 3 * 512];
    let mut converted = [0f32; 3 * 512];
    for dst in out.data_mut().chunks_mut(512) {
        let buf = &mut input[..dst.len() * 3];
        read(buf)?;
        let values = if let Some(t) = conversion {
            let output = &mut converted[..buf.len()];
            t.transform(buf, output).map_err(profile_error)?;
            output
        } else {
            buf
        };
        for (sample, &v) in dst.iter_mut().flatten().zip(values.iter()) {
            *sample = (f64::from(v.clamp(0., 1.)) * 65535.).round() as u16;
        }
    }
    Ok(out)
}
