use super::{CodecError, JpegXlAlternateColor, JpegXlGainMapBundle};
use jxl_bitstream::Bitstream;
use jxl_oxide_common::Bundle;

fn finish(bits: &mut Bitstream<'_>, len: usize) -> Result<(), CodecError> {
    if bits.zero_pad_to_byte().is_err() || bits.num_read_bits() / 8 != len {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL gain map field padding".into(),
        ));
    }
    Ok(())
}

impl JpegXlGainMapBundle<'_> {
    /// Encode the alternate rendition's RGB or grayscale color fields.
    /// Borrow the returned buffer as `color_encoding`.
    #[cfg(feature = "jpeg-xl")]
    pub fn encode_alternate_color(
        color: &jxl_color::EnumColourEncoding,
    ) -> Result<Vec<u8>, CodecError> {
        super::modular::color_bytes(color)
    }

    /// Compress an alternate ICC profile for `compressed_icc`.
    /// Leave `color_encoding` empty when using the profile alone.
    #[cfg(feature = "jpeg-xl")]
    pub fn encode_alternate_icc(profile: &[u8]) -> Result<Vec<u8>, CodecError> {
        super::modular::icc_bytes(profile)
    }

    /// Read the alternate rendition's JPEG XL color declaration, if present.
    pub fn alternate_color(&self) -> Result<Option<JpegXlAlternateColor>, CodecError> {
        if self.color_encoding.is_empty() {
            return Ok(None);
        }
        let mut bits = Bitstream::new(self.color_encoding);
        let color =
            JpegXlAlternateColor::parse(&mut bits, ()).map_err(|e| super::backend(Box::new(e)))?;
        finish(&mut bits, self.color_encoding.len())?;
        Ok(Some(color))
    }

    /// Restore the alternate rendition's ICC bytes, if present. The JPEG XL
    /// ICC decoder caps both the intermediate and decoded profile at 256 MiB.
    pub fn alternate_icc(&self) -> Result<Option<Vec<u8>>, CodecError> {
        if self.compressed_icc.is_empty() {
            return Ok(None);
        }
        let mut bits = Bitstream::new(self.compressed_icc);
        let stream =
            jxl_color::icc::read_icc(&mut bits).map_err(|e| super::backend(Box::new(e)))?;
        finish(&mut bits, self.compressed_icc.len())?;
        let profile =
            jxl_color::icc::decode_icc(&stream).map_err(|e| super::backend(Box::new(e)))?;
        Ok(Some(profile))
    }

    /// Parse ISO 21496-1 metadata without rendering either image.
    #[cfg(feature = "jpeg-xl-encode")]
    pub fn iso_metadata(&self) -> Result<super::JpegXlGainMapMetadata, CodecError> {
        super::JpegXlGainMapMetadata::from_metadata(self.metadata)
            .map_err(|e| super::backend(Box::new(e)))
    }
}

#[cfg(all(test, feature = "jpeg-xl"))]
mod tests {
    use super::*;
    use jxl_color::{
        Customxy, EnumColourEncoding, Primaries, RenderingIntent, TransferFunction, WhitePoint,
    };

    #[test]
    fn custom_alternate_color() {
        let color = EnumColourEncoding {
            white_point: WhitePoint::Custom(Customxy {
                x: 312700,
                y: 329000,
            }),
            primaries: Primaries::Custom {
                red: Customxy {
                    x: 680000,
                    y: 320000,
                },
                green: Customxy {
                    x: 265000,
                    y: 690000,
                },
                blue: Customxy {
                    x: 150000,
                    y: 60000,
                },
            },
            ..EnumColourEncoding::bt2100_pq(RenderingIntent::Absolute)
        };
        let fields = JpegXlGainMapBundle::encode_alternate_color(&color).unwrap();
        let mut bundle = JpegXlGainMapBundle {
            metadata: &[],
            color_encoding: &fields,
            compressed_icc: &[],
            codestream: &[255, 10],
        };
        let payload = bundle.to_bytes().unwrap();
        let parsed = JpegXlGainMapBundle::parse(&payload).unwrap();
        let Some(JpegXlAlternateColor::Enum(decoded)) = parsed.alternate_color().unwrap() else {
            panic!("expected explicit color fields")
        };
        assert_eq!(decoded.primaries, color.primaries);
        assert_eq!(decoded.white_point, color.white_point);
        assert_eq!(decoded.tf, TransferFunction::Pq);
        assert_eq!(decoded.rendering_intent, RenderingIntent::Absolute);
        assert!(parsed.alternate_icc().unwrap().is_none());

        let profile = jxl_color::icc::colour_encoding_to_icc(&color);
        let compressed = JpegXlGainMapBundle::encode_alternate_icc(&profile).unwrap();
        bundle.color_encoding = &[];
        bundle.compressed_icc = &compressed;
        let payload = bundle.to_bytes().unwrap();
        let parsed = JpegXlGainMapBundle::parse(&payload).unwrap();
        assert_eq!(parsed.alternate_icc().unwrap().unwrap(), profile);
        assert!(parsed.alternate_color().unwrap().is_none());
        assert!(JpegXlGainMapBundle::encode_alternate_icc(&profile[..100]).is_err());
    }

    #[cfg(feature = "jpeg-xl-encode")]
    #[test]
    fn alternate_icc_round_trips_and_rejects_trailing_bytes() {
        use crate::{img::Image, jpeg_xl_gain_map, JpegXlGainMap, JpegXlPerceptual};

        let color = jxl_color::EnumColourEncoding::bt2100_pq(jxl_color::RenderingIntent::Relative);
        let profile = jxl_color::icc::colour_encoding_to_icc(&color);
        let map = JpegXlGainMap::gray8(vec![17; 8 * 8], 8, 8, Default::default())
            .with_alternate_icc_profile(profile.clone());
        let data = JpegXlPerceptual::new(90)
            .unwrap()
            .with_gain_map(map)
            .unwrap()
            .encode(&Image::new(32, 32, [99, 37, 88]), 8)
            .unwrap();
        let mut bundle = jpeg_xl_gain_map(&data).unwrap().unwrap();
        assert_eq!(bundle.alternate_icc().unwrap().unwrap(), profile);
        let mut bad = bundle.compressed_icc.to_vec();
        bad.push(0);
        bundle.compressed_icc = &bad;
        assert!(bundle.alternate_icc().is_err());
        bundle.compressed_icc = &bad[..1];
        assert!(bundle.alternate_icc().is_err());
        bundle.color_encoding = &[1, 0];
        assert!(bundle.alternate_color().is_err());
    }
}
