use super::{Bits, CodecError};
use crate::JpegXlToneMapping;
use half::f16;

pub(in crate::jxl) fn checked(tone: &JpegXlToneMapping) -> Result<[f16; 3], CodecError> {
    let [peak, minimum, threshold] =
        [tone.intensity_target, tone.min_nits, tone.linear_below].map(f16::from_f32);
    // Check both the requested values and the binary16 wire representation.
    // A positive target can round to zero, which a decoder must reject.
    if !peak.is_finite()
        || peak <= f16::ZERO
        || !(0.0..=tone.intensity_target).contains(&tone.min_nits)
        || !threshold.is_finite()
        || tone.linear_below < 0.0
        || (tone.relative_to_max_display && tone.linear_below > 1.0)
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL tone mapping".into(),
        ));
    }
    Ok([peak, minimum, threshold])
}

impl Bits {
    pub(super) fn tone(&mut self, tone: Option<&JpegXlToneMapping>) -> Result<(), CodecError> {
        let Some(tone) = tone else {
            self.put(1, 1);
            return Ok(());
        };
        let [peak, minimum, threshold] = checked(tone)?;
        self.put(1, 0);
        self.put(16, peak.to_bits().into());
        self.put(16, minimum.to_bits().into());
        self.put(1, tone.relative_to_max_display.into());
        self.put(16, threshold.to_bits().into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jxl_bitstream::Bitstream;
    use jxl_oxide_common::{Bundle, BundleDefault};

    #[test]
    fn tone_mapping_wire_fields() {
        let mut tone = JpegXlToneMapping::default_with_context(());
        tone.intensity_target = 1000.;
        tone.min_nits = 0.1;
        tone.relative_to_max_display = true;
        tone.linear_below = 0.25;
        let mut out = Bits::default();
        out.tone(None).unwrap();
        out.tone(Some(&tone)).unwrap();
        out.align();
        let mut input = Bitstream::new(&out.bytes);
        let default = JpegXlToneMapping::parse(&mut input, ()).unwrap();
        assert_eq!(default.intensity_target, 255.);
        let parsed = JpegXlToneMapping::parse(&mut input, ()).unwrap();
        assert_eq!(parsed.intensity_target, 1000.);
        assert_eq!(parsed.min_nits, f16::from_f32(0.1).to_f32());
        assert!(parsed.relative_to_max_display);
        assert_eq!(parsed.linear_below, 0.25);
    }

    #[test]
    fn invalid_tone_mapping_is_rejected_before_writing() {
        let mut tone = JpegXlToneMapping::default_with_context(());
        let mut out = Bits::default();
        for peak in [0., -1., 1e-10, 70000., f32::NAN, f32::INFINITY] {
            tone.intensity_target = peak;
            assert!(out.tone(Some(&tone)).is_err());
        }
        tone.intensity_target = 255.;
        for min in [-1e-10, 255.001, f32::NAN] {
            tone.min_nits = min;
            assert!(out.tone(Some(&tone)).is_err());
        }
        tone.min_nits = 0.;
        tone.relative_to_max_display = true;
        for threshold in [-0.1, 1.0001, f32::NAN] {
            tone.linear_below = threshold;
            assert!(out.tone(Some(&tone)).is_err());
        }
        assert!(out.bytes.is_empty());
        assert_eq!(out.used, 0);
        tone.relative_to_max_display = false;
        tone.linear_below = 2.;
        out.tone(Some(&tone)).unwrap();
    }
}
