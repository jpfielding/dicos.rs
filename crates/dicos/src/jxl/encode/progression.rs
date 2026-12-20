use super::{CodecError, JpegXlCodingTransform, JpegXlPerceptual};
pub use jixel::GroupOrder as JpegXlGroupOrder;
pub use jixel::LossyModular as JpegXlLossyModular;

impl JpegXlPerceptual {
    /// Select the internal transform for lossy color coding. Input stays RGB
    /// or gray. The default is XYB except for CMYK and extended linear float,
    /// which require direct RGB coding.
    /// Progressive DC, splines and dots require XYB.
    pub fn with_coding_transform(
        mut self,
        transform: JpegXlCodingTransform,
    ) -> Result<Self, CodecError> {
        if self.config.progressive_dc && transform != JpegXlCodingTransform::Xyb {
            return Err(CodecError::InvalidData(
                "progressive DC requires XYB coding".into(),
            ));
        }
        self.config = self.config.with_coding_transform(transform);
        self.explicit_transform = true;
        Ok(self)
    }

    pub(super) fn validate_direct_transform(&self) -> Result<(), CodecError> {
        if self.config.progressive_dc {
            return Err(CodecError::InvalidData(
                "progressive DC requires XYB coding".into(),
            ));
        }
        if self.explicit_transform && self.config.coding_transform != JpegXlCodingTransform::Rgb {
            return Err(CodecError::InvalidData(
                "CMYK and extended linear JPEG XL require direct RGB coding".into(),
            ));
        }
        Ok(())
    }

    /// Select lossy Modular coding for smooth content. The default is
    /// `Off` (VarDCT). `Auto` allows the encoder to compare sizes at
    /// supported effort levels. Even `Force` falls back to VarDCT for
    /// unsupported layouts, including tiny images and XYB with alpha.
    /// AC passes and group order apply only to VarDCT. Disable progressive
    /// DC when selecting either `Auto` or `Force`.
    pub fn with_lossy_modular(mut self, mode: JpegXlLossyModular) -> Self {
        self.config.lossy_modular = mode;
        self
    }

    /// Start the XYB Squeeze transform vertically when using
    /// [JpegXlLossyModular::Force]. The default starts along the longer
    /// dimension. Changing direction can change reconstructed pixels.
    /// Other coding modes ignore this setting.
    pub fn with_modular_vertical_first(mut self, enabled: bool) -> Self {
        self.config = self.config.with_modular_vertical_first(enabled);
        self
    }

    /// Select one to four VarDCT AC passes, replacing any custom shifts.
    /// A single pass disables progressive AC. The default is two passes.
    pub fn with_progressive_passes(mut self, passes: u8) -> Result<Self, CodecError> {
        if !(1..=4).contains(&passes) {
            return Err(CodecError::InvalidData(
                "expected 1 to 4 JPEG XL AC passes".into(),
            ));
        }
        self.config.progressive = passes > 1;
        self.config.progressive_passes = Some(passes.into());
        self.config.progressive_shifts = None;
        Ok(self)
    }

    /// Set AC coefficient shifts in transmission order, replacing the pass count.
    /// Use 1–11 nonincreasing shifts in 0–3 ending in zero, e.g. `&[3, 1, 0]`.
    pub fn with_progressive_shifts(mut self, shifts: &[u8]) -> Result<Self, CodecError> {
        if shifts.len() > 11
            || shifts.last() != Some(&0)
            || shifts[0] > 3
            || shifts.windows(2).any(|w| w[0] < w[1])
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG XL progressive shifts".into(),
            ));
        }
        self.config.progressive = shifts.len() > 1;
        self.config.progressive_passes = None;
        self.config.progressive_shifts = Some(shifts.iter().copied().map(u32::from).collect());
        Ok(self)
    }

    /// Request a separate low-frequency preview before AC data. None uses
    /// all available squeeze levels. Smaller images (both sides at most 64)
    /// have no levels. Only lossy XYB frames without alpha support this.
    pub fn with_progressive_dc(
        mut self,
        levels: Option<std::num::NonZeroU32>,
    ) -> Result<Self, CodecError> {
        if self.config.lossless || self.config.distance == 0. {
            return Err(CodecError::InvalidData(
                "progressive DC requires lossy JPEG XL".into(),
            ));
        }
        self.config.progressive_dc = true;
        self.config.progressive_dc_levels = levels.map(std::num::NonZeroU32::get);
        Ok(self)
    }

    /// Set the transmission order of the VarDCT groups within each pass.
    pub fn with_group_order(mut self, order: JpegXlGroupOrder) -> Self {
        self.config.group_order = order;
        self
    }

    pub(super) fn validate_progression(&self, channels: usize) -> Result<(), CodecError> {
        self.validate_grain()?;
        if self.config.progressive_dc && self.config.coding_transform != JpegXlCodingTransform::Xyb
        {
            return Err(CodecError::InvalidData(
                "progressive DC requires XYB coding".into(),
            ));
        }
        if self.config.progressive_dc && self.config.lossy_modular != JpegXlLossyModular::Off {
            return Err(CodecError::InvalidData(
                "progressive DC conflicts with lossy Modular encoding".into(),
            ));
        }
        if self.config.progressive_dc
            && (channels == 2 || channels == 4 || self.config.distance == 0.)
        {
            return Err(CodecError::InvalidData(
                "progressive DC requires lossy gray or RGB without alpha".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{img::Image, jxl::read_image};

    fn rgb(w: u32, h: u32) -> Image<[u16; 3]> {
        Image::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| {
                    [
                        (i % 251) as u16,
                        (i * 17 % 251) as u16,
                        (i * 31 % 251) as u16,
                    ]
                })
                .collect(),
        )
        .unwrap()
    }
    fn writer() -> JpegXlPerceptual {
        JpegXlPerceptual::new(81).unwrap()
    }

    #[test]
    fn progressive_headers() {
        for shifts in [&[][..], &[4, 0], &[1], &[1, 2, 0], &[0; 12]] {
            assert!(writer().with_progressive_shifts(shifts).is_err());
        }
        for passes in [0, 5] {
            assert!(writer().with_progressive_passes(passes).is_err());
        }
        let input = rgb(31, 17);
        for (writer, shifts) in [
            (
                writer()
                    .with_progressive_shifts(&[2, 0])
                    .unwrap()
                    .with_progressive_passes(1)
                    .unwrap(),
                vec![],
            ),
            (writer().with_progressive_passes(4).unwrap(), vec![3, 2, 1]),
            (
                writer().with_progressive_shifts(&[3, 1, 0]).unwrap(),
                vec![3, 1],
            ),
        ] {
            let data = writer.encode(&input, 8).unwrap();
            let image = read_image(&data).unwrap();
            let header = image.frame_header(0).unwrap();
            assert_eq!(header.passes.shift, shifts);
            image.render_frame(0).unwrap();
        }
    }

    #[test]
    fn dc_preview() {
        let dc = || writer().with_progressive_dc(None).unwrap();
        assert!(dc().encode(&Image::new(100, 90, [1, 2, 3, 4]), 8).is_err());
        for bytes in [
            dc().encode(&rgb(160, 96), 8).unwrap(),
            dc().with_hlg(1000.)
                .unwrap()
                .encode(&rgb(160, 96), 8)
                .unwrap(),
            dc().encode(
                &Image::from_data(
                    160,
                    96,
                    rgb(160, 96).data().iter().map(|p| [p[0]]).collect(),
                )
                .unwrap(),
                8,
            )
            .unwrap(),
            dc().encode(&rgb(21, 7), 8).unwrap(),
        ] {
            let image = read_image(&bytes).unwrap();
            assert_eq!(
                image.num_loaded_frames(),
                if image.width() > 64 { 2 } else { 1 }
            );
            image.render_frame(0).unwrap();
        }
    }

    #[test]
    fn lossy_modular_gradient() {
        use jxl_oxide::frame::Encoding;
        use JpegXlLossyModular::{Auto, Force, Off};
        let input = Image::from_data(
            128,
            96,
            (0..128 * 96u16)
                .map(|i| {
                    let (x, y) = (i % 128, i / 128);
                    [2 * x, 2 * y, x + y]
                })
                .collect(),
        )
        .unwrap();
        for (mode, encoding) in [(Off, Encoding::VarDct), (Force, Encoding::Modular)] {
            let bytes = writer().with_lossy_modular(mode).encode(&input, 8).unwrap();
            let image = read_image(&bytes).unwrap();
            assert_eq!(image.frame_header(0).unwrap().encoding, encoding);
            let rendered = crate::JpegXlDecoder::new(&bytes)
                .unwrap()
                .rgba_frame(0)
                .unwrap();
            assert_eq!((rendered.width(), rendered.height()), (128, 96));
            assert!(rendered.data()[0][0] < 0.1);
            assert!(rendered.data()[127][0] > 0.9);
        }
        for mode in [Auto, Force] {
            assert!(writer()
                .with_lossy_modular(mode)
                .with_progressive_dc(None)
                .unwrap()
                .encode(&input, 8)
                .is_err());
        }
    }

    #[test]
    fn direct_coding_conflicts() {
        use JpegXlCodingTransform::{Rgb, Xyb, YCbCr};
        let linear = Image::new(1, 1, [0.25; 3]);
        for transform in [Xyb, YCbCr] {
            assert!(writer()
                .with_coding_transform(transform)
                .unwrap()
                .encode_linear_float(&linear, 16)
                .is_err());
        }
        let preview = writer().with_progressive_dc(None).unwrap();
        assert!(preview.encode_linear_float(&linear, 16).is_err());
        assert!(preview.with_coding_transform(Rgb).is_err());
        assert!(writer()
            .with_coding_transform(Rgb)
            .unwrap()
            .with_progressive_dc(None)
            .unwrap()
            .encode(&rgb(128, 128), 8)
            .is_err());
    }

    #[test]
    fn group_order_preserves_pixels() {
        let input = rgb(513, 23);
        let encode = |order| writer().with_group_order(order).encode(&input, 8).unwrap();
        let scan = encode(JpegXlGroupOrder::Scanline);
        let decode = |data: &[u8]| {
            crate::JpegXlDecoder::new(data)
                .unwrap()
                .rgba_frame(0)
                .unwrap()
        };
        let reference = decode(&scan);
        for order in [JpegXlGroupOrder::CenterFirst, JpegXlGroupOrder::Diagonals] {
            let permuted = encode(order);
            assert!(scan != permuted);
            assert_eq!(decode(&permuted), reference);
        }
    }
}
