use super::{CodecError, JpegXlPerceptual};

impl JpegXlPerceptual {
    /// Replace the quality setting with a Butteraugli distance from 0.05 to 25 inclusive.
    /// Lower values favor fidelity. For exact
    /// color samples use a lossless Modular encoder instead.
    pub fn with_distance(mut self, distance: f32) -> Result<Self, CodecError> {
        if !(0.05..=25.0).contains(&distance) {
            return Err(CodecError::InvalidData(
                "JPEG XL color distance must be between 0.05 and 25".into(),
            ));
        }
        self.config = self.config.with_distance(distance);
        Ok(self)
    }

    /// Set a separate alpha distance from 0 to 25 inclusive. Zero preserves integer
    /// alpha exactly. Floating alpha is first quantized to 16 bits.
    /// By default alpha follows the color distance except in [Self::encode_linear_float],
    /// which defaults to zero. A positive value permits
    /// lossy alpha when it saves space. Has no effect without an alpha channel.
    pub fn with_alpha_distance(mut self, distance: f32) -> Result<Self, CodecError> {
        if !(0.0..=25.0).contains(&distance) {
            return Err(CodecError::InvalidData(
                "JPEG XL alpha distance must be between 0 and 25".into(),
            ));
        }
        self.config = self.config.with_alpha_distance(distance);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{img::Image, JpegXlDecoder};

    fn encoder() -> JpegXlPerceptual {
        JpegXlPerceptual::new(80).unwrap()
    }

    #[test]
    fn distances_reject_invalid_values() {
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1, 25.01] {
            assert!(encoder().with_distance(v).is_err());
            assert!(encoder().with_alpha_distance(v).is_err());
        }
        assert!(encoder().with_distance(0.).is_err());
        assert!(encoder().with_distance(0.049).is_err());
        assert!(encoder().with_distance(0.05).is_ok());
        assert!(encoder()
            .with_distance(25.)
            .unwrap()
            .with_alpha_distance(25.)
            .is_ok());
    }

    #[test]
    fn color_and_alpha_distances_are_independent() {
        let pixels = (0..96 * 80u32)
            .map(|i| {
                let (x, y) = (i % 96, i / 96);
                [
                    (i * 71) % 256,
                    (x * y) % 256,
                    (i * 29) % 256,
                    (x * 2 + y * 3) % 256,
                ]
                .map(|s| s as u16)
            })
            .collect();
        let image = Image::from_data(96, 80, pixels).unwrap();
        let encode = |color, alpha| {
            encoder()
                .with_alpha_distance(alpha)
                .unwrap()
                .with_distance(color)
                .unwrap()
                .encode(&image, 8)
                .unwrap()
        };
        let fine = encode(0.5, 0.);
        let coarse = encode(10., 0.);
        assert_ne!(fine, coarse);
        let alpha_errors = |stream: &[u8]| {
            let decoded = JpegXlDecoder::new(stream).unwrap().rgba_frame(0).unwrap();
            decoded
                .data()
                .iter()
                .zip(image.data())
                .filter(|(a, b)| (a[3] * 255.).round() as u16 != b[3])
                .count()
        };
        assert_eq!(alpha_errors(&fine), 0);
        assert_eq!(alpha_errors(&coarse), 0);
        assert!(alpha_errors(&encode(10., 20.)) > 0);
    }
}
