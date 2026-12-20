use super::super::{backend, invalid, JpegXlGainMapBundle};
use super::{CodecError, JpegXlDecoder};
use jxl_color::{
    ColorEncodingWithProfile, ColourEncoding, ColourSpace, EnumColourEncoding, Primaries,
    TransferFunction,
};

// A device LUT has no single set of linear RGB primaries in which we can
// apply per-channel gains. Only use profiles reducible to an enum encoding.
fn profile(bytes: &[u8]) -> Result<EnumColourEncoding, CodecError> {
    let parsed = ColorEncodingWithProfile::with_icc(bytes).map_err(|e| backend(Box::new(e)))?;
    match parsed.encoding() {
        ColourEncoding::Enum(color) => Ok(color.clone()),
        _ => {
            // jxl-color 0.11 does not recognize its own sampled HDR curves.
            // Require a complete profile match, never infer a curve from a name.
            let intent = bytes
                .get(67)
                .and_then(|&v| jxl_color::RenderingIntent::try_from(u32::from(v)).ok())
                .ok_or_else(invalid)?;
            let colour_space = match bytes.get(16..20) {
                Some(b"RGB ") => ColourSpace::Rgb,
                Some(b"GRAY") => ColourSpace::Grey,
                _ => {
                    return Err(CodecError::Unsupported(
                        "expected RGB or gray ICC profile".into(),
                    ))
                }
            };
            for primaries in [Primaries::Bt2100, Primaries::Srgb, Primaries::P3] {
                for tf in [TransferFunction::Pq, TransferFunction::Hlg] {
                    let candidate = EnumColourEncoding {
                        colour_space,
                        primaries,
                        tf,
                        ..EnumColourEncoding::srgb(intent)
                    };
                    if jxl_color::icc::colour_encoding_to_icc(&candidate) == bytes {
                        return Ok(candidate);
                    }
                }
            }
            Err(CodecError::Unsupported(
                "JPEG XL gain map requires a reducible RGB or gray ICC profile".into(),
            ))
        }
    }
}

pub(super) fn resolve(
    base: &JpegXlDecoder,
    bundle: &JpegXlGainMapBundle<'_>,
    use_base: bool,
) -> Result<(EnumColourEncoding, EnumColourEncoding), CodecError> {
    let source = match &base.image.image_header().metadata.colour_encoding {
        ColourEncoding::Enum(color) => color.clone(),
        _ => profile(base.original_icc().ok_or_else(invalid)?)?,
    };
    let target = if use_base {
        source.clone()
    } else {
        match bundle.alternate_color()? {
            Some(ColourEncoding::Enum(color)) => color,
            None if bundle.compressed_icc.is_empty() => source.clone(),
            _ => profile(&bundle.alternate_icc()?.ok_or_else(invalid)?)?,
        }
    };
    // XYB with an opaque profile is rendered in linear sRGB by prepare_render.
    let rendered = base.xyb_target.clone().unwrap_or(source);
    Ok((rendered, target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{img::Image, jpeg_xl_gain_map, JpegXlGainMap, JpegXlPerceptual};
    use jxl_color::{icc::colour_encoding_to_icc, RenderingIntent};

    #[test]
    fn resolves_sampled_hdr_profiles() {
        for space in [ColourSpace::Grey, ColourSpace::Rgb] {
            for primaries in [Primaries::Srgb, Primaries::P3, Primaries::Bt2100] {
                for tf in [TransferFunction::Pq, TransferFunction::Hlg] {
                    let color = EnumColourEncoding {
                        colour_space: space,
                        primaries,
                        tf,
                        ..EnumColourEncoding::srgb(RenderingIntent::Relative)
                    };
                    let bytes = colour_encoding_to_icc(&color);
                    let resolved = profile(&bytes).unwrap_or_else(|e| panic!("{color:?}: {e}"));
                    assert_eq!(resolved.colour_space, space);
                    assert_eq!(resolved.tf, tf);
                    if space == ColourSpace::Rgb {
                        assert_eq!(resolved.primaries, primaries);
                    }
                }
            }
        }
    }

    #[test]
    fn resolves_embedded_base_and_alternate_profiles() {
        let srgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
        let config = jixel::EncodeConfig::default()
            .with_lossless(true)
            .with_icc_profile(colour_encoding_to_icc(&srgb));
        let bytes = jixel::encode_image(&[0; 12], 2, 2, &config).unwrap();
        let base = JpegXlDecoder::new(&bytes).unwrap();
        assert!(base.original_icc().is_some());

        let alternate = EnumColourEncoding::bt2100_pq(RenderingIntent::Relative);
        let map = JpegXlGainMap::gray8(vec![17; 64], 8, 8, Default::default())
            .with_alternate_icc_profile(colour_encoding_to_icc(&alternate));
        let data = JpegXlPerceptual::new(90)
            .unwrap()
            .with_gain_map(map)
            .unwrap()
            .encode(&Image::new(32, 32, [99, 37, 88]), 8)
            .unwrap();
        let mut bundle = jpeg_xl_gain_map(&data).unwrap().unwrap();
        let (src, dst) = resolve(&base, &bundle, false).unwrap();
        assert_eq!(src.cicp(), srgb.cicp());
        assert_eq!(dst.cicp(), alternate.cicp());

        bundle.compressed_icc = &bundle.compressed_icc[..1];
        assert!(resolve(&base, &bundle, false).is_err());
        assert_eq!(resolve(&base, &bundle, true).unwrap().1.cicp(), srgb.cicp());
    }
}
