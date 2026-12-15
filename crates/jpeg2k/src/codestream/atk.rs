//! T.801 A.3.5 and Annexes G/H. Normalize symmetric filters to H.1.2
//! once, so synthesis uses the same boundary and update rules for both.
use super::{ByteReader, ByteWriter, CodecError};
use crate::WaveletParameterFormat;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG 2000 transformation kernel".into())
}

pub(crate) struct Kernel {
    scale: Option<f64>,
    symmetric: bool,
    steps: Vec<Step>,
    pub work: u64,
}

struct Step {
    parity: usize,
    offset: isize,
    shift: u8,
    residue: f64,
    taps: Vec<f64>,
}

// Binary128 has a 15-bit exponent and 112 explicit fraction bits. Convert
// directly to the target significand, including for binary64 subnormals.
// Going through a rounded normal first can round a subnormal twice.
fn narrow(bits: u128, exact: bool) -> Result<f64, CodecError> {
    let sign = ((bits >> 127) as u64) << 63;
    let exponent = ((bits >> 112) & 0x7fff) as i32;
    let fraction = bits & ((1u128 << 112) - 1);
    if exponent == 0x7fff {
        return Err(invalid());
    }
    if exponent == 0 && fraction == 0 {
        return Ok(f64::from_bits(sign));
    }
    let e = exponent - 16383;
    let out_of_range =
        || CodecError::Unsupported("binary128 ATK parameter outside binary64 range".into());
    if !(-1075..=1023).contains(&e) {
        return Err(out_of_range());
    }
    let mantissa = (1u128 << 112) | fraction;
    let shift = 60 + (-1022 - e).max(0);
    let mut rounded = (mantissa >> shift) as u64;
    let rest = mantissa & ((1u128 << shift) - 1);
    if exact && rest != 0 {
        return Err(CodecError::Unsupported(
            "inexact reversible binary128 ATK parameter".into(),
        ));
    }
    let half = 1u128 << (shift - 1);
    if rest > half || (rest == half && rounded & 1 != 0) {
        rounded += 1;
    }
    // Adding the implicit bit also handles carry into the next exponent.
    let magnitude = (((e + 1022).max(0) as u64) << 52) + rounded;
    if magnitude == 0 || magnitude >= f64::INFINITY.to_bits() {
        return Err(out_of_range());
    }
    Ok(f64::from_bits(sign | magnitude))
}

fn widen(value: f64) -> u128 {
    let bits = value.to_bits();
    let sign = u128::from(bits >> 63) << 127;
    let exponent = (bits >> 52) & 0x7ff;
    let fraction = bits & ((1u64 << 52) - 1);
    let (biased, fraction) = if exponent != 0 {
        (exponent + 16383 - 1023, fraction)
    } else if fraction != 0 {
        // Normalize binary64 subnormals before rebiasing.
        let shift = fraction.leading_zeros() - 11;
        (
            16383 - 1022 - u64::from(shift),
            (fraction << shift) ^ (1 << 52),
        )
    } else {
        return sign;
    };
    sign | (u128::from(biased) << 112) | (u128::from(fraction) << 60)
}

fn coefficient(br: &mut ByteReader, kind: u16, reversible: bool) -> Result<f64, CodecError> {
    let v = match kind {
        0 => f64::from(br.read_u8()? as i8),
        1 => f64::from(br.read_u16()? as i16),
        2 => f64::from(f32::from_bits(br.read_u32()?)),
        3 => f64::from_be_bytes(br.read_bytes(8)?.try_into().map_err(|_| invalid())?),
        4 => narrow(
            u128::from_be_bytes(br.read_bytes(16)?.try_into().map_err(|_| invalid())?),
            reversible,
        )?,
        _ => return Err(invalid()),
    };
    if !v.is_finite() {
        return Err(invalid());
    }
    if reversible && (v.fract() != 0. || v.abs() > (1u64 << 53) as f64) {
        return Err(CodecError::Unsupported(
            "non-integral or oversized reversible ATK parameters".into(),
        ));
    }
    Ok(v)
}

impl Kernel {
    pub fn read(br: &mut ByteReader, rsiz: u16) -> Result<(u8, Self), CodecError> {
        let flags = br.read_u16()?;
        let index = flags as u8;
        let kind = (flags >> 8) & 7;
        let ws = flags & 0x800 != 0;
        let reversible = flags & 0x1000 != 0;
        let first = usize::from(flags >> 13 & 1);
        let symmetric = flags & 0x4000 != 0;
        let capability = if ws { 0x80 } else { 0x40 };
        if index < 2
            || flags & 0x8000 != 0
            || kind > 4
            || (ws && !symmetric)
            || rsiz & capability == 0
        {
            return Err(invalid());
        }
        let read = |br: &mut ByteReader| coefficient(br, kind, reversible);
        let scale = if reversible {
            None
        } else {
            let k = read(br)?;
            if k == 0. {
                return Err(invalid());
            }
            Some(k)
        };
        let count = usize::from(br.read_u8()?);
        let mut steps = Vec::with_capacity(count);
        let mut work = 1;
        for s in 0..count {
            // Markers carry analysis order. minit describes synthesis.
            let parity = first ^ ((count - 1 - s) & 1);
            let mut offset = if ws { 0 } else { br.read_u8()? as i8 as isize };
            let (shift, residue) = if reversible {
                (br.read_u8()?, read(br)?)
            } else {
                (0, 0.)
            };
            let len = usize::from(br.read_u8()?);
            let mut taps = (0..len).map(|_| read(br)).collect::<Result<Vec<_>, _>>()?;
            if ws {
                offset = parity as isize - len as isize;
                taps.extend_from_within(..);
                taps[..len].reverse();
            }
            work += 1 + taps.len() as u64;
            steps.push(Step {
                parity,
                offset,
                shift,
                residue,
                taps,
            });
        }
        steps.reverse();
        Ok((
            index,
            Self {
                scale,
                symmetric,
                steps,
                work,
            },
        ))
    }

    fn source(&self, step: &Step, n: usize, i: usize, j: usize) -> usize {
        let pos = i as isize + 1 + 2 * (step.offset - step.parity as isize + j as isize);
        let last = n as isize - 1;
        if self.symmetric {
            let p = pos.rem_euclid(2 * last);
            p.min(2 * last - p) as usize
        } else {
            pos.clamp(pos & 1, last - ((last ^ pos) & 1)) as usize
        }
    }

    pub(crate) fn mask(&self, mask: &mut [bool], rect: super::Rect, levels: u8) {
        crate::dwt::transform_lines(mask, rect, levels, false, |data, stride, line, phase| {
            let n = line.len();
            if n < 2 {
                return;
            }
            for (i, v) in line.iter_mut().enumerate() {
                *v = data[i * stride];
            }
            for step in self.steps.iter().rev() {
                for i in (step.parity ^ phase..n).step_by(2) {
                    if line[i] {
                        for (j, &tap) in step.taps.iter().enumerate() {
                            if tap != 0. {
                                line[self.source(step, n, i, j)] = true;
                            }
                        }
                    }
                }
            }
            let low = (n + 1 - phase) / 2;
            for (i, &v) in line.iter().enumerate() {
                let dst = if i % 2 == phase { i / 2 } else { low + i / 2 };
                data[dst * stride] = v;
            }
        });
    }

    pub fn reversible(&self) -> bool {
        self.scale.is_none()
    }

    pub fn inverse(
        &self,
        data: &mut [f64],
        tmp: &mut [f64],
        phase: usize,
    ) -> Result<(), CodecError> {
        self.transform(data, tmp, phase, true)
    }

    pub(super) fn transform(
        &self,
        data: &mut [f64],
        tmp: &mut [f64],
        phase: usize,
        inverse: bool,
    ) -> Result<(), CodecError> {
        let n = data.len();
        if n < 2 {
            if n == 1 && phase == 1 {
                data[0] *= if inverse { 0.5 } else { 2. };
                if self.reversible() && data[0].fract() != 0. {
                    return Err(invalid());
                }
            }
            return Ok(());
        }
        let low = (n + 1 - phase) / 2;
        let k = self.scale.unwrap_or(1.);
        let line = &mut tmp[..n];
        if !inverse {
            line.copy_from_slice(data);
        } else {
            for (i, v) in line.iter_mut().enumerate() {
                *v = if i % 2 == phase {
                    data[i / 2] * k
                } else {
                    data[low + i / 2] / k
                };
            }
        }
        for s in 0..self.steps.len() {
            let step = &self.steps[if inverse { s } else { self.steps.len() - 1 - s }];
            let start = step.parity ^ phase;
            for i in (start..n).step_by(2) {
                let terms = step
                    .taps
                    .iter()
                    .enumerate()
                    .map(|(j, &tap)| (tap, line[self.source(step, n, i, j)]));
                line[i] = if self.reversible() {
                    // At most 510 products of two exact 53-bit integers.
                    let sum =
                        terms.fold(step.residue as i128, |a, (t, v)| a + t as i128 * v as i128);
                    let delta = sum >> step.shift.min(127);
                    let value = line[i] as i128 + if inverse { -delta } else { delta };
                    if value.abs() > 1 << 53 {
                        return Err(invalid());
                    }
                    value as f64
                } else {
                    let delta = terms.map(|(t, v)| t * v).sum::<f64>();
                    line[i] + if inverse { -delta } else { delta }
                };
            }
        }
        if inverse {
            data.copy_from_slice(line);
        } else {
            for (i, &v) in line.iter().enumerate() {
                if i % 2 == phase {
                    data[i / 2] = v / k;
                } else {
                    data[low + i / 2] = v * k;
                }
            }
        }
        Ok(())
    }
}

impl super::Overrides {
    pub fn read_atk(&mut self, src: &mut ByteReader, rsiz: u16) -> Result<(), CodecError> {
        let length = src.read_u16()?;
        if length < 9 || rsiz & 0x8000 == 0 {
            return Err(invalid());
        }
        let mut br = ByteReader::new(src.read_bytes(usize::from(length - 2))?);
        let (index, kernel) = Kernel::read(&mut br, rsiz)?;
        if br.remaining() != 0
            || self
                .kernels
                .insert(index, std::sync::Arc::new(kernel))
                .is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl super::Tile<'_> {
    pub fn kernel<'a>(
        &'a self,
        main: &'a super::Parsed,
        index: u8,
    ) -> Result<&'a Kernel, CodecError> {
        self.components
            .kernels
            .get(&index)
            .or_else(|| main.components.kernels.get(&index))
            .map(std::sync::Arc::as_ref)
            .ok_or_else(invalid)
    }

    pub fn reversible(&self, main: &super::Parsed, c: usize) -> Result<bool, CodecError> {
        use super::TransformType::*;
        match self.coding(main, c).transform {
            Reversible53 => Ok(true),
            Irreversible97 => Ok(false),
            Custom(index) => Ok(self.kernel(main, index)?.reversible()),
        }
    }
}

impl Kernel {
    pub fn spatial<T: super::Coefficient>(
        &self,
        plane: &mut super::Plane<T>,
        rect: super::Rect,
        levels: u8,
        inverse: bool,
    ) -> Result<(), CodecError> {
        let area: u64 = (0..levels)
            .map(|level| rect.reduced(level.into()).area())
            .sum();
        if area.saturating_mul(2 * self.work) > 1 << 32 {
            return Err(CodecError::Unsupported("spatial kernel work limit".into()));
        }
        match plane {
            super::Plane::Integer(p) => self.lines(
                p,
                rect,
                levels,
                inverse,
                |v| v.into() as f64,
                |v| {
                    let x = T::from_i64(v as i64);
                    if x.into() as f64 != v {
                        return Err(invalid());
                    }
                    Ok(x)
                },
            ),
            super::Plane::Float(p) => self.lines(p, rect, levels, inverse, f64::from, |v| {
                let x = v as f32;
                if !x.is_finite() {
                    return Err(invalid());
                }
                Ok(x)
            }),
        }
    }

    fn lines<T: Copy>(
        &self,
        data: &mut [T],
        rect: super::Rect,
        levels: u8,
        inverse: bool,
        load: impl Fn(T) -> f64,
        store: impl Fn(f64) -> Result<T, CodecError>,
    ) -> Result<(), CodecError> {
        let mut tmp = Vec::new();
        crate::dwt::try_transform_lines(
            data,
            rect,
            levels,
            inverse,
            |data, stride, line: &mut [f64], phase| {
                for (i, v) in line.iter_mut().enumerate() {
                    *v = load(data[i * stride]);
                }
                tmp.resize(line.len(), 0.);
                self.transform(line, &mut tmp, phase, inverse)?;
                for (i, &v) in line.iter().enumerate() {
                    data[i * stride] = store(v)?;
                }
                Ok(())
            },
        )
    }
}

impl WaveletParameterFormat {
    fn accepts(self, v: f64, lossy: bool) -> bool {
        if !v.is_finite() || (!lossy && (v.fract() != 0. || v.abs() > (1u64 << 53) as f64)) {
            return false;
        }
        match self {
            Self::Int8 => v as i8 as f64 == v,
            Self::Int16 => v as i16 as f64 == v,
            Self::Binary32 if lossy => (v as f32).is_finite() && (v == 0. || v as f32 != 0.),
            Self::Binary32 => v as f32 as f64 == v,
            Self::Binary64 | Self::Binary128 => true,
        }
    }

    fn write(self, body: &mut ByteWriter, v: f64) {
        match self {
            Self::Int8 => body.write_u8(v as i8 as u8),
            Self::Int16 => body.write_u16(v as i16 as u16),
            Self::Binary32 => body.write_u32((v as f32).to_bits()),
            Self::Binary64 => body.write_bytes(&v.to_be_bytes()),
            Self::Binary128 => body.write_bytes(&widen(v).to_be_bytes()),
        }
    }
}

impl crate::WaveletKernel {
    fn format(&self, selected: Option<WaveletParameterFormat>) -> WaveletParameterFormat {
        selected.unwrap_or(if self.scale.is_some() {
            WaveletParameterFormat::Binary64
        } else {
            WaveletParameterFormat::Int16
        })
    }

    pub(crate) fn validate(
        &self,
        lossy: bool,
        selected: Option<WaveletParameterFormat>,
    ) -> Result<(), CodecError> {
        let format = self.format(selected);
        if lossy != self.scale.is_some()
            || self
                .scale
                .is_some_and(|v| !format.accepts(v, lossy) || v == 0.)
            || self.steps.len() > 255
        {
            return Err(invalid());
        }
        let ws = self.extension == crate::WaveletExtension::WholeSample;
        let width = 1usize << format as u8;
        let mut length = 5 + usize::from(lossy) * width;
        for step in &self.steps {
            if step.taps.len() > 255
                || (ws && step.offset != 0)
                || (lossy && (step.shift != 0 || step.residue != 0))
                || !format.accepts(f64::from(step.residue), lossy)
                || step.taps.iter().any(|&x| !format.accepts(x, lossy))
            {
                return Err(invalid());
            }
            length +=
                usize::from(!ws) + 1 + step.taps.len() * width + usize::from(!lossy) * (1 + width);
        }
        // T.801 Table A.27 permits zero lifting steps if Latk still reaches 9.
        if !(9..=u16::MAX as usize).contains(&length) {
            return Err(invalid());
        }
        Ok(())
    }

    pub(crate) fn capability(&self) -> u16 {
        if self.extension == crate::WaveletExtension::WholeSample {
            0x8080
        } else {
            0x8040
        }
    }

    // Use the marker representation for analysis so the encoder and decoder
    // share exactly the same tap expansion and parameter widths.
    pub(crate) fn write_atk(
        &self,
        index: u8,
        selected: Option<WaveletParameterFormat>,
        header: &mut ByteWriter,
    ) -> Result<Kernel, CodecError> {
        use crate::WaveletExtension::*;
        let mut body = ByteWriter::default();
        let format = self.format(selected);
        let flags = match self.extension {
            WholeSample => 0x4800,
            Reflect => 0x4000,
            Constant => 0,
        } | if self.first_odd { 0x2000 } else { 0 }
            | if self.scale.is_some() { 0 } else { 0x1000 }
            | ((format as u16) << 8);
        body.write_u16(flags | u16::from(index));
        if let Some(k) = self.scale {
            format.write(&mut body, k);
        }
        body.write_u8(self.steps.len() as u8);
        for step in &self.steps {
            if self.extension != WholeSample {
                body.write_u8(step.offset as u8);
            }
            if self.scale.is_none() {
                body.write_u8(step.shift);
                format.write(&mut body, f64::from(step.residue));
            }
            body.write_u8(step.taps.len() as u8);
            for &tap in &step.taps {
                format.write(&mut body, tap);
            }
        }
        let bytes = body.into_bytes();
        let (_, kernel) = Kernel::read(&mut ByteReader::new(&bytes), self.capability())?;
        header.write_u16(0xff79);
        header.write_u16((bytes.len() + 2) as u16);
        header.write_bytes(&bytes);
        Ok(kernel)
    }
}

#[cfg(test)]
mod tests {
    use super::{narrow, widen};
    use proptest::prelude::*;

    const ONE: u128 = 0x3fff << 112;

    #[test]
    fn binary128_boundaries() {
        for (quad, double) in [
            (0, 0.0),
            (1 << 127, -0.0),
            (ONE, 1.0),
            ((1 << 127) | ONE, -1.0),
            (0x3bcd << 112, f64::from_bits(1)),
            (0x3c01 << 112, f64::MIN_POSITIVE),
            ((0x43fe << 112) | (((1 << 52) - 1) << 60), f64::MAX),
        ] {
            assert_eq!(widen(double), quad);
            assert_eq!(narrow(quad, true).unwrap().to_bits(), double.to_bits());
        }
        for bits in [
            1,
            0x7fff << 112,
            (0x7fff << 112) | 1,
            0x43ff << 112,
            widen(f64::MAX) + (1 << 59),
        ] {
            assert!(narrow(bits, false).is_err());
        }
    }

    #[test]
    fn binary128_rounds_once_to_nearest_even() {
        let half = 1u128 << 59;
        for (delta, offset) in [(half - 1, 0), (half, 0), (half + 1, 1), (3 * half, 2)] {
            assert_eq!(
                narrow(ONE + delta, false).unwrap().to_bits(),
                1f64.to_bits() + offset
            );
            assert!(narrow(ONE + delta, true).is_err());
        }
        assert_eq!(narrow((0x4000 << 112) - 1, false).unwrap(), 2.);
        // Halfway between the first two positive binary64 subnormals.
        let tie = (0x3bcd << 112) | (1 << 111);
        assert_eq!(narrow(tie - 1, false).unwrap().to_bits(), 1);
        assert_eq!(narrow(tie, false).unwrap().to_bits(), 2);
        assert_eq!(
            narrow((0x3c01 << 112) - (1 << 60), false).unwrap(),
            f64::MIN_POSITIVE
        );
    }

    proptest! {
        #[test]
        fn binary128_preserves_finite_binary64_words(bits in any::<u64>()) {
            let v = f64::from_bits(bits);
            prop_assume!(v.is_finite());
            prop_assert_eq!(narrow(widen(v), true).unwrap().to_bits(), bits);
        }
    }
}
