use super::JpegXlPerceptual;

impl JpegXlPerceptual {
    /// Search for repeated glyphs and tiles to encode as JPEG XL patches.
    /// Enabling the search does not guarantee a patch dictionary.
    ///
    /// The default Fast preset leaves patches off. Medium and MediumSlow
    /// enable a reduced search, while Slow and ExtraSlow enable full search.
    /// Call this after [Self::with_speed] to request full search or turn it off.
    pub fn with_patches(mut self, enabled: bool) -> Self {
        self.config = self.config.with_patches(enabled);
        self
    }

    /// Fit the edge-preserving filter with patch content taken into account.
    /// This does not enable patch search. For glyph patches, use MediumSlow
    /// or slower, [Self::with_patches] enabled, and single-pass XYB VarDCT
    /// ([Self::with_progressive_passes] set to one, no progressive DC).
    /// The backend also considers eligible ink and crop base frames.
    ///
    /// Off by default. Slow and ExtraSlow enable it, so apply this override
    /// after [Self::with_speed]. Other filter decisions remain automatic.
    pub fn with_patch_epf(mut self, enabled: bool) -> Self {
        self.config = self.config.with_patch_epf(enabled);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::super::JpegXlSpeed::*;
    use super::*;

    #[test]
    fn presets_and_explicit_overrides() {
        let writer = || JpegXlPerceptual::new(90).unwrap();
        let config = writer().config;
        assert!(!config.patches && !config.patch_epf);
        for speed in [Medium, MediumSlow, Slow, ExtraSlow] {
            let preset = writer()
                .with_patches(false)
                .with_patch_epf(false)
                .with_speed(speed);
            assert!(preset.config.patches);
            assert_eq!(preset.config.patch_epf, matches!(speed, Slow | ExtraSlow));
            let config = preset.with_patches(false).with_patch_epf(false).config;
            assert!(!config.patches && !config.patch_epf);
        }
        let config = writer().with_patch_epf(true).config;
        assert!(config.patch_epf && !config.patches);
    }
}
