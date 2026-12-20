use super::{
    dct_options, forward, jpeg_dimensions, standalone_dct, validate_dct, CodecError, Color,
    DctOptions, GrayImage,
};

impl DctOptions {
    /// Encode full-range Y, Cb and Cr planes without an RGB conversion.
    /// The chroma dimensions are the luma dimensions divided by the selected
    /// sampling ratios, rounded up. Supply unpadded rows and disable smoothing.
    pub fn encode_ycbcr_planes(
        &self,
        planes: [&GrayImage<u16>; 3],
        uid: &str,
        color: Color,
    ) -> Result<Vec<u8>, CodecError> {
        let process = standalone_dct(uid)?;
        let y = planes[0];
        let (w, h) = jpeg_dimensions(y.width(), y.height())?;
        if color == Color::Rgb || self.smoothing != 0 {
            return Err(CodecError::InvalidData(
                "native YCbCr requires YCbCr sampling and no smoothing".into(),
            ));
        }
        for plane in planes {
            validate_dct(process, self.precision, self.quality, plane.data())?;
        }
        let (_, options) = dct_options(process, self.precision, self.quality, Some(color));
        let options = self.configure(process, options)?;
        forward::encode(
            self,
            forward::Source::Ycbcr(planes),
            (w, h),
            &options,
            process,
        )
    }
}
