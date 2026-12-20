//! ITU-T T.870 Annex F integer lifting transform.
use crate::{CodecError, Plane};
#[cfg(feature = "encode")]
use std::io::Write;

/// A row in a JPEG-LS Part 2 inverse colour transform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftingStep {
    /// Wire ID from `crate::EncodeOptions::component_ids`, defaulting to the one-based plane number.
    pub component: u8,
    /// CENTER flag. If set, subtract the prediction on decode.
    pub centered: bool,
    /// Divide the prediction by two to this power, rounding down (0–127).
    pub shift: u8,
    /// Weights in step order, omitting this component.
    pub weights: Vec<u16>,
}

/// Reversible integer transform over equally sized JPEG-LS components.
/// Near-lossless bounds apply to the transformed components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftingTransform {
    /// MAXTRANS, the inclusive upper bound of the modular sample range.
    pub maximum: u16,
    /// Steps in reconstruction order. The encoder runs them in reverse.
    pub steps: Vec<LiftingStep>,
}

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG-LS lifting transform".into())
}

impl LiftingTransform {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, CodecError> {
        let n = usize::from(*data.get(2).ok_or_else(invalid)?);
        if data.len() != 3 + 2 * n * n {
            return Err(invalid());
        }
        let maximum = u16::from_be_bytes([data[0], data[1]]);
        let mut offset = 3 + n;
        let mut steps = Vec::with_capacity(n);
        for &component in &data[3..offset] {
            let flags = data[offset];
            offset += 1;
            let mut weights = Vec::with_capacity(n - 1);
            for _ in 1..n {
                weights.push(u16::from_be_bytes([data[offset], data[offset + 1]]));
                offset += 2;
            }
            steps.push(LiftingStep {
                component,
                centered: flags & 128 != 0,
                shift: flags & 127,
                weights,
            });
        }
        Ok(Self { maximum, steps })
    }

    #[cfg(feature = "encode")]
    pub(crate) fn write(&self, w: &mut dyn Write) -> Result<(), CodecError> {
        let n = self.steps.len();
        let length = u16::try_from(6 + 2 * n * n).map_err(|_| invalid())?;
        w.write_all(&[0xff, 0xf8])?;
        w.write_all(&length.to_be_bytes())?;
        w.write_all(&[13])?;
        w.write_all(&self.maximum.to_be_bytes())?;
        w.write_all(&[n as u8])?;
        for step in &self.steps {
            w.write_all(&[step.component])?;
        }
        for step in &self.steps {
            w.write_all(&[step.shift | (u8::from(step.centered) << 7)])?;
            for weight in &step.weights {
                w.write_all(&weight.to_be_bytes())?;
            }
        }
        Ok(())
    }

    pub(crate) fn apply(
        &self,
        samples: &mut [u16],
        planes: &[Plane],
        ids: &[u8],
        maxima: &[i32],
        precision: u32,
        inverse: bool,
    ) -> Result<(), CodecError> {
        let n = self.steps.len();
        if n > 181 || self.maximum == 0 || u32::from(self.maximum) >= 1 << precision {
            return Err(invalid());
        }
        let mut selected: Vec<Plane> = Vec::with_capacity(n);
        let mut stored = Vec::with_capacity(n);
        for step in &self.steps {
            let index = ids
                .iter()
                .position(|&id| id == step.component)
                .ok_or_else(invalid)?;
            let plane = planes[index];
            if step.shift > 127
                || step.weights.len() + 1 != n
                || maxima[index] > i32::from(self.maximum)
                || selected.iter().any(|p| {
                    p.offset == plane.offset || p.width != plane.width || p.height != plane.height
                })
            {
                return Err(invalid());
            }
            selected.push(plane);
            stored.push((plane.offset, maxima[index]));
        }
        let Some(first) = selected.first() else {
            return Ok(());
        };
        // The Annex I T8C0CT stream stores the lifting results in step
        // order in the participating frame slots. The IDs identify the
        // original planes to restore, not the positions of the residuals.
        stored.sort_unstable();
        let modulus = i64::from(self.maximum) + 1;
        let half = modulus / 2;
        let mut values = vec![0i64; n];
        for pos in 0..first.width * first.height {
            for (i, (value, step)) in values.iter_mut().zip(&self.steps).enumerate() {
                let offset = if inverse {
                    stored[i].0
                } else {
                    selected[i].offset
                };
                *value = i64::from(samples[offset + pos]);
                if *value >= modulus {
                    return Err(invalid());
                }
                if inverse && !step.centered {
                    *value -= half;
                }
            }
            for j in 0..n {
                let i = if inverse { j } else { n - 1 - j };
                let step = &self.steps[i];
                // At most 180 products of 16-bit values. A larger shift
                // than 63 produces the same sign extension.
                let prediction = step
                    .weights
                    .iter()
                    .zip(values[..i].iter().chain(&values[i + 1..]))
                    .map(|(&w, &v)| i64::from(w) * v)
                    .sum::<i64>()
                    >> step.shift.min(63);
                let delta = if step.centered == inverse {
                    -prediction
                } else {
                    prediction
                };
                let bias = if !inverse && !step.centered { half } else { 0 };
                values[i] = (values[i] + delta + bias).rem_euclid(modulus) - bias;
                let result = (values[i] + bias) as u16;
                if !inverse && i32::from(result) > stored[i].1 {
                    return Err(invalid());
                }
                let offset = if inverse {
                    selected[i].offset
                } else {
                    stored[i].0
                };
                samples[offset + pos] = result;
            }
        }
        Ok(())
    }
}
