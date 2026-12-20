use super::{CodecError, JpegXlCodingTransform, JpegXlPerceptual};

impl JpegXlPerceptual {
    /// Embed the source RGB or grayscale ICC profile. Input samples must
    /// already use this profile. Checks header size, signature and channel
    /// layout, leaving ICC tag validation to the caller.
    ///
    /// This selects direct coding to avoid assuming sRGB during conversion to
    /// XYB. RGB input also supports explicit YCbCr coding. Incompatible with
    /// progressive DC, HLG, PQ, extended linear input and CMYK.
    pub fn with_icc_profile(mut self, profile: &[u8]) -> Result<Self, CodecError> {
        super::super::modular::validate_icc_header(profile)?;
        if !matches!(&profile[16..20], b"RGB " | b"GRAY") || self.hdr_transfer() {
            return Err(CodecError::InvalidData(
                "expected an RGB or grayscale ICC profile without HLG or PQ".into(),
            ));
        }
        if !self.explicit_transform {
            self.config.coding_transform = JpegXlCodingTransform::Rgb;
        }
        self.config.icc_profile = Some(profile.to_vec());
        Ok(self)
    }

    pub(super) fn require_no_icc(&self) -> Result<(), CodecError> {
        if self.config.icc_profile.is_some() {
            return Err(CodecError::InvalidData(
                "conflicting JPEG XL color declarations".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn validate_icc(&self, channels: usize) -> Result<(), CodecError> {
        if let Some(profile) = &self.config.icc_profile {
            let gray = channels <= 2;
            if gray != (&profile[16..20] == b"GRAY")
                || self.config.coding_transform == JpegXlCodingTransform::Xyb
                || (gray && self.config.coding_transform == JpegXlCodingTransform::YCbCr)
            {
                return Err(CodecError::InvalidData(
                    "incompatible JPEG XL ICC profile or coding transform".into(),
                ));
            }
        }
        Ok(())
    }
}
