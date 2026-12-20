use super::{CodecError, JpegXlLossyModular, JpegXlPerceptual};

pub use jixel::Grain as JpegXlGrain;

impl JpegXlPerceptual {
    /// Set decoder-side grain synthesis for lossy VarDCT. The default is
    /// [JpegXlGrain::Off]. ISO and measured strength must be positive and
    /// finite. Explicit LUT values must be in 0..1 and use 10-bit precision.
    /// Automatic or measured grain may be omitted depending on the source,
    /// as may strengths too small to represent. Grain changes decoded colors.
    ///
    /// Automatic measurement needs a single reconstruction pass. Set
    /// [`Self::with_progressive_passes`] to 1 and leave progressive DC off
    /// when using [`JpegXlGrain::Auto`].
    pub fn with_grain(mut self, grain: JpegXlGrain) -> Result<Self, CodecError> {
        let valid = match grain {
            JpegXlGrain::Off | JpegXlGrain::Auto => true,
            JpegXlGrain::PhotonIso(v) | JpegXlGrain::Measured(v) => v.is_finite() && v > 0.0,
            JpegXlGrain::Lut(lut) => lut.iter().all(|v| (0.0..1.0).contains(v)),
        };
        if !valid {
            return Err(CodecError::InvalidData(
                "invalid JPEG XL grain strength".into(),
            ));
        }
        self.config = self.config.with_grain(grain);
        self.validate_grain_coding()?;
        Ok(self)
    }

    pub(super) fn validate_grain(&self) -> Result<(), CodecError> {
        // The automatic probe needs a reconstruction to measure how much
        // noise survived coding. Progressive frames skip that reconstruction.
        if self.config.grain == JpegXlGrain::Auto
            && (self.config.progressive || self.config.progressive_dc)
        {
            return Err(CodecError::InvalidData(
                "automatic JPEG XL grain requires one AC pass and no progressive DC".into(),
            ));
        }
        self.validate_grain_coding()
    }

    fn validate_grain_coding(&self) -> Result<(), CodecError> {
        if self.config.grain != JpegXlGrain::Off
            && (self.config.lossless
                || self.config.distance == 0.
                || self.config.lossy_modular != JpegXlLossyModular::Off)
        {
            return Err(CodecError::InvalidData(
                "JPEG XL grain requires lossy VarDCT".into(),
            ));
        }
        Ok(())
    }
}
