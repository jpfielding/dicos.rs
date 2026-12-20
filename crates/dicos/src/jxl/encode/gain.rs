use super::{backend, CodecError, JpegXlPerceptual, LIMIT};

pub use jixel::{
    ColorEncoding as JpegXlColorEncoding, GainMap as JpegXlGainMap,
    GainMapFloats as JpegXlGainMapFloats, GainMapPixels as JpegXlGainMapPixels,
    IsoGainMap as JpegXlGainMapMetadata,
};

impl JpegXlPerceptual {
    /// Attach an independently sized grayscale or RGB gain map and its
    /// ISO 21496-1 metadata. Replaces a previously attached map.
    /// The alternate ICC profile, if supplied, is treated as opaque bytes.
    pub fn with_gain_map(mut self, map: JpegXlGainMap) -> Result<Self, CodecError> {
        let invalid =
            || CodecError::InvalidData("invalid JPEG XL gain map dimensions or layout".into());
        let expected = super::super::sample_count(
            map.width.try_into().map_err(|_| invalid())?,
            map.height.try_into().map_err(|_| invalid())?,
            map.pixels.channels(),
        )?;
        if map.pixels.len() != expected {
            return Err(invalid());
        }
        if let JpegXlGainMapPixels::Gray16 { data, bits }
        | JpegXlGainMapPixels::Rgb16 { data, bits } = &map.pixels
        {
            if !matches!(bits, 10 | 12 | 16) || data.iter().any(|&v| u32::from(v) >= 1 << bits) {
                return Err(CodecError::InvalidData(
                    "invalid JPEG XL gain map depth or sample".into(),
                ));
            }
        }
        if map.distance.is_some_and(|v| !(0.05..=25.).contains(&v)) {
            return Err(CodecError::InvalidData(
                "JPEG XL gain map distance must be between 0.05 and 25".into(),
            ));
        }
        if map
            .alternate_icc_profile
            .as_ref()
            .is_some_and(|p| p.is_empty() || p.len() > LIMIT / 2)
        {
            return Err(CodecError::InvalidData(
                "empty or oversized alternate ICC profile".into(),
            ));
        }
        let md = &map.metadata;
        md.to_metadata().map_err(|e| backend(Box::new(e)))?;
        for c in 0..3 {
            // Compare the rational endpoints without rounding them to floats.
            if i64::from(md.gain_map_min_n[c]) * i64::from(md.gain_map_max_d[c])
                > i64::from(md.gain_map_max_n[c]) * i64::from(md.gain_map_min_d[c])
            {
                return Err(CodecError::InvalidData(
                    "JPEG XL gain map minimum exceeds maximum".into(),
                ));
            }
        }
        self.config = self.config.with_gain_map(map);
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_invalid_gain_maps_before_encoding() {
        let valid = JpegXlGainMap::gray8(vec![1, 2], 2, 1, JpegXlGainMapMetadata::default());
        let attach = |map| JpegXlPerceptual::new(90).unwrap().with_gain_map(map);
        for (width, height) in [(0, 1), (2, 2), (usize::MAX, usize::MAX)] {
            let mut map = valid.clone();
            map.width = width;
            map.height = height;
            assert!(attach(map).is_err());
        }
        for (depth, value) in [(8, 1), (10, 1024), (12, 4096), (255, 1)] {
            let map = JpegXlGainMap::rgb16(vec![value; 3], depth, 1, 1, valid.metadata);
            assert!(attach(map).is_err());
        }
        for distance in [0., f32::INFINITY, f32::NAN, 26.] {
            assert!(attach(valid.clone().with_distance(distance)).is_err());
        }
        assert!(attach(valid.clone().with_alternate_icc_profile(Vec::new())).is_err());
        let mut map = valid.clone();
        map.metadata.gain_map_gamma_d[2] = 0;
        assert!(attach(map).is_err());
        let mut map = valid;
        map.metadata.gain_map_min_n[0] = 1;
        map.metadata.gain_map_min_d[0] = 2;
        map.metadata.gain_map_max_n[0] = 1;
        map.metadata.gain_map_max_d[0] = 3;
        assert!(attach(map.clone()).is_err());
        map.metadata.gain_map_max_d[0] = 1;
        assert!(attach(map).is_ok());
    }
}
