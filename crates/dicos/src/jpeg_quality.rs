//! Independent Annex K scaling for luminance and chrominance.
use crate::CodecError;
use oxiarc_jpeg::QuantTable;

fn tables(luma: u8, chroma: u8, baseline: bool) -> Result<[[u16; 64]; 2], CodecError> {
    if luma > 100 || chroma > 100 {
        return Err(CodecError::InvalidData(
            "JPEG quality must be in 0..=100".into(),
        ));
    }
    Ok([
        *QuantTable::annex_k_luma()
            .scaled_for_quality(luma, baseline)
            .natural(),
        *QuantTable::annex_k_chroma()
            .scaled_for_quality(chroma, baseline)
            .natural(),
    ])
}

#[cfg(feature = "color-jpeg")]
impl crate::JpegBaselineOptions {
    /// Replace both quantization tables using separate luma and chroma qualities
    /// as in `cjpeg -baseline -quality N,M`. Zero is equivalent to one.
    /// The quality field records the normalized luma quality. Explicit tables
    /// remain active until cleared, even if the quality field changes.
    pub fn set_qualities(&mut self, luma: u8, chroma: u8) -> Result<(), CodecError> {
        self.quant_tables = Some(tables(luma, chroma, true)?.map(|t| t.map(|v| v as u8)));
        self.quality = luma.max(1);
        Ok(())
    }
}

#[cfg(feature = "jpeg-extended")]
impl crate::jpeg_extended::DctOptions {
    /// Replace both quantization tables as in `cjpeg -quality N,M`.
    /// Zero is equivalent to one. Set `baseline` to clamp entries to 255
    /// for Baseline output. This does not change the coding process.
    /// The quality field records the normalized luma quality. Explicit tables
    /// remain active until cleared, even if the quality field changes.
    pub fn set_qualities(
        &mut self,
        luma: u8,
        chroma: u8,
        baseline: bool,
    ) -> Result<(), CodecError> {
        self.quant_tables = Some(tables(luma, chroma, baseline)?);
        self.quality = luma.max(1);
        Ok(())
    }
}
