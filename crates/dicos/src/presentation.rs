//! Softcopy presentation transforms (PS3.3 C.11.6).
use crate::{
    dimensions::sequence,
    modality::{encode_lut, invalid, label, label_element, read_lut, single, LutKind},
    tag, Dataset, DicosError, GrayImage, ModalityTransform, VoiTransform, Vr,
};

/// Final grayscale transform to normalized P-Values. Explicit transforms
/// replace any polarity implied by Photometric Interpretation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentationTransform {
    Identity,
    Inverse,
    /// Unsigned P-Values with 8 to 16 bits of precision.
    Lut {
        bits: u16,
        entries: Vec<u16>,
        explanation: Option<String>,
    },
}

impl PresentationTransform {
    /// Apply to normalized samples in place. Clamp to the unit interval,
    /// preserve NaNs and use the lower table entry for fractional indices.
    pub fn apply(&self, values: &mut [f64]) -> Result<(), DicosError> {
        fn map(values: &mut [f64], f: impl Fn(f64) -> f64) {
            for x in values.iter_mut().filter(|x| !x.is_nan()) {
                *x = f(x.clamp(0., 1.));
            }
        }
        match self {
            Self::Identity => map(values, |x| x),
            Self::Inverse => map(values, |x| 1. - x),
            Self::Lut { bits, entries, .. } => {
                LutKind::Presentation.validate(0, *bits, entries.len())?;
                let max = (1u32 << bits) - 1;
                if entries.iter().any(|&x| u32::from(x) > max) {
                    return Err(invalid(tag::LUT_DATA, "entry exceeds LUT precision"));
                }
                let last = (entries.len() - 1) as f64;
                map(values, |x| {
                    f64::from(entries[(x * last) as usize]) / f64::from(max)
                });
            }
        }
        Ok(())
    }
}

impl Dataset {
    /// Read a softcopy shape or table. In its absence MONOCHROME1 implies
    /// inversion and MONOCHROME2 implies identity.
    pub fn presentation_transform(&self) -> Result<PresentationTransform, DicosError> {
        let shape = tag::PRESENTATION_LUT_SHAPE;
        let key = tag::PRESENTATION_LUT_SEQUENCE;
        if let Some(items) = sequence(self, key)? {
            if self.contains(shape) {
                return Err(invalid(key, "both shape and sequence specified"));
            }
            let [item] = items else {
                return Err(invalid(key, "expected one presentation table"));
            };
            let (_, bits, entries) = read_lut(item, LutKind::Presentation)?;
            return Ok(PresentationTransform::Lut {
                bits,
                entries,
                explanation: label(item, tag::LUT_EXPLANATION)?,
            });
        }
        if self.contains(shape) {
            return match single(self, shape, Vr::CS)? {
                "IDENTITY" => Ok(PresentationTransform::Identity),
                "INVERSE" => Ok(PresentationTransform::Inverse),
                _ => Err(invalid(shape, "unsupported softcopy shape")),
            };
        }
        let photo = tag::PHOTOMETRIC_INTERPRETATION;
        match single(self, photo, Vr::CS)? {
            "MONOCHROME1" => Ok(PresentationTransform::Inverse),
            "MONOCHROME2" => Ok(PresentationTransform::Identity),
            _ => Err(invalid(photo, "expected a monochrome image")),
        }
    }

    /// Replace the softcopy shape or table. Pass None to restore implicit polarity.
    pub fn set_presentation_transform(
        &mut self,
        transform: Option<&PresentationTransform>,
    ) -> Result<(), DicosError> {
        let shape = tag::PRESENTATION_LUT_SHAPE;
        let key = tag::PRESENTATION_LUT_SEQUENCE;
        match transform {
            Some(PresentationTransform::Lut {
                bits,
                entries,
                explanation,
            }) => {
                let mut item = encode_lut(0, *bits, entries, LutKind::Presentation)?;
                if let Some(text) = explanation {
                    item.insert(label_element(tag::LUT_EXPLANATION, text)?);
                }
                self.remove(shape);
                self.put_sequence(key, vec![item]);
            }
            Some(PresentationTransform::Inverse) => {
                self.remove(key);
                self.put_string(shape, Vr::CS, "INVERSE");
            }
            Some(PresentationTransform::Identity) => {
                self.remove(key);
                self.put_string(shape, Vr::CS, "IDENTITY");
            }
            None => {
                self.remove(key);
                self.remove(shape);
            }
        }
        Ok(())
    }

    /// Decode a monochrome frame as normalized P-Values, before device calibration.
    /// None bypasses VOI and scales the entire declared integer modality domain.
    /// Floating-point images require an explicit VOI transform.
    pub fn presentation_frame(
        &self,
        frame: usize,
        voi: Option<&VoiTransform>,
    ) -> Result<GrayImage<f64>, DicosError> {
        let presentation = self.presentation_transform()?;
        let mut image = if let Some(choice) = voi {
            self.voi_frame(frame, choice)?
        } else {
            if self.contains(tag::FLOAT_PIXEL_DATA) || self.contains(tag::DOUBLE_FLOAT_PIXEL_DATA) {
                return Err(invalid(
                    tag::WINDOW_CENTER,
                    "floating-point images require a VOI transform",
                ));
            }
            let modality = self.modality_transform(frame)?;
            let mut image = self.map_modality_frame(frame, &modality)?;
            self.normalize_modality(&modality, image.data_mut())?;
            image
        };
        presentation.apply(image.data_mut())?;
        Ok(image)
    }

    pub(crate) fn normalize_modality(
        &self,
        modality: &ModalityTransform,
        values: &mut [f64],
    ) -> Result<(), DicosError> {
        let (lo, hi) = match modality {
            ModalityTransform::Identity => self.stored_range()?,
            ModalityTransform::Lut(t) => (0., f64::from((1u32 << t.bits) - 1)),
            ModalityTransform::Rescale(t) => {
                let (a, b) = self.stored_range()?;
                let x = a * t.slope + t.intercept;
                let y = b * t.slope + t.intercept;
                (x.min(y), x.max(y))
            }
        };
        let span = hi - lo;
        if !span.is_finite() || span <= 0. {
            return Err(invalid(tag::RESCALE_SLOPE, "degenerate modality range"));
        }
        for value in values {
            *value = (*value - lo) / span;
        }
        Ok(())
    }
}
