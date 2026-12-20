use super::JpegXlPerceptual;
pub use jixel::Arbiter as JpegXlQualityMetric;
pub use jixel::DecodingSpeed as JpegXlDecodingSpeed;

impl JpegXlPerceptual {
    /// Tune perceptual coding decisions for SSIMULACRA2 (default) or
    /// ColorVideoVDP. This selects a preference without returning a score.
    pub fn with_quality_metric(mut self, metric: JpegXlQualityMetric) -> Self {
        self.config = self.config.with_arbiter(metric);
        self
    }

    /// Use image-specific coefficient statistics for VarDCT transform
    /// selection at MediumSlow and slower speeds (enabled by default).
    /// Disable to use a fixed rate model and reduce encoding work.
    pub fn with_learned_rate(mut self, enabled: bool) -> Self {
        self.config = self.config.with_learned_rate(enabled);
        self
    }

    /// Hint which coding tools to use when trading density for decoder speed.
    /// The default is [JpegXlDecodingSpeed::Slow]. This primarily controls
    /// Modular coding, including alpha. Perceptual color may be unchanged.
    /// No decode time or file size is guaranteed.
    pub fn with_decoding_speed(mut self, speed: JpegXlDecodingSpeed) -> Self {
        self.config = self.config.with_decoding_speed(speed);
        self
    }

    /// Smooth colors under fully transparent pixels before perceptual encoding
    /// (enabled by default). This preprocessing leaves alpha and partially
    /// transparent pixels alone and does not apply to CMYK. Disabling it does
    /// not make hidden colors lossless.
    pub fn with_fill_invisible(mut self, fill: bool) -> Self {
        self.config = self.config.with_fill_invisible(fill);
        self
    }
}
