use super::CodecError;

/// Component table assignments corresponding to cjpeg's qtables and qslots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentQuantization {
    /// One to four positive quantization tables in natural order.
    pub tables: Vec<[u16; 64]>,
    /// Zero-based table number per encoded component, in frame order.
    pub slots: Vec<u8>,
}

impl ComponentQuantization {
    /// Scale custom tables by table number, as in `cjpeg -quality ... -qtables`.
    /// Supply one quality per table or repeat the last quality for remaining
    /// tables by providing a shorter list. Zero is equivalent to one.
    /// Set `baseline` to cap entries at 255. Component assignments are unchanged.
    pub fn scaled_for_qualities(
        &self,
        qualities: &[u8],
        baseline: bool,
    ) -> Result<Self, CodecError> {
        self.validate(self.slots.len(), false)?;
        if qualities.is_empty()
            || qualities.len() > self.tables.len()
            || qualities.iter().any(|&q| q > 100)
        {
            return Err(CodecError::InvalidData(
                "expected 1 quality per JPEG table or fewer, each in 0..=100".into(),
            ));
        }
        let mut result = self.clone();
        for (i, table) in result.tables.iter_mut().enumerate() {
            let quality = qualities[i.min(qualities.len() - 1)];
            *table = *oxiarc_jpeg::QuantTable::from_natural(*table)
                .scaled_for_quality(quality, baseline)
                .natural();
        }
        Ok(result)
    }

    pub(super) fn validate(&self, count: usize, baseline: bool) -> Result<(), CodecError> {
        if !(1..=4).contains(&self.tables.len())
            || self.slots.len() != count
            || self
                .slots
                .iter()
                .any(|&s| usize::from(s) >= self.tables.len())
            || self
                .tables
                .iter()
                .flatten()
                .any(|&q| q == 0 || (baseline && q > 255))
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG quantization layout".into(),
            ));
        }
        Ok(())
    }
}
