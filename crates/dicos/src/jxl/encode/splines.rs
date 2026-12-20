use super::JpegXlPerceptual;

impl JpegXlPerceptual {
    /// Search for thin lines to represent with JPEG XL splines. This experimental
    /// VarDCT search requires Slow or ExtraSlow speed, at least 64 pixels per
    /// axis, and distance at most 16. Palette-like images are skipped.
    /// Enabling the search does not guarantee a spline in the output.
    pub fn with_splines(mut self, enabled: bool) -> Self {
        self.config = self.config.with_splines(enabled);
        self
    }

    /// Search for edges to represent with pairs of splines, independently of
    /// [`Self::with_splines`]. This experimental search requires Slow or
    /// ExtraSlow speed, XYB VarDCT, at least 64 pixels per axis, distance
    /// above 1 and at most 16, one AC pass, and no DC preview or synthesized
    /// noise. Use [`Self::with_progressive_passes`] to select one pass.
    /// ExtraSlow may search even when disabled, with a stricter size threshold.
    pub fn with_edge_splines(mut self, enabled: bool) -> Self {
        self.config = self.config.with_edge_splines(enabled);
        self
    }

    /// Search for isolated bright or dark dots to code as additive patches.
    /// This experimental optimization uses the same speed, size and distance
    /// limits as [`Self::with_splines`]. The encoder may keep ordinary VarDCT
    /// coding when a dot template would cost more.
    pub fn with_dots(mut self, enabled: bool) -> Self {
        self.config = self.config.with_dots(enabled);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_are_independent() {
        let encoder = JpegXlPerceptual::new(85)
            .unwrap()
            .with_splines(true)
            .with_dots(true)
            .with_edge_splines(true);
        assert!(encoder.config.splines && encoder.config.dots && encoder.config.edge_splines);
        let encoder = encoder.with_splines(false).with_dots(false);
        assert!(!encoder.config.splines && !encoder.config.dots && encoder.config.edge_splines);
        assert!(!encoder.with_edge_splines(false).config.edge_splines);
    }
}
