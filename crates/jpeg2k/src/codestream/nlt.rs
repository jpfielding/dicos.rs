//! T.801 A.3.10 and Annex K. Point transforms apply to reconstructed
//! components, whose layout comes from CBD when Annex J is active.
use super::{ByteReader, ByteWriter, CodecError, ComponentInfo, Overrides, SizMarker, Tile};
use crate::{dwt::Coefficient, Jpeg2kOptions, PointTransform};
use std::collections::BTreeMap;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG 2000 non-linearity marker".into())
}

pub(super) struct Nlt {
    precision: u8,
    signed: bool,
    curve: Curve,
}

enum Curve {
    Identity,
    SignMagnitude,
    Gamma {
        exponent: f64,
        slope: f64,
        threshold: f64,
        scale: f64,
        offset: f64,
    },
    Lut {
        min: f64,
        max: f64,
        values: Vec<f64>,
    },
}

impl Overrides {
    pub(super) fn read_nlt(
        &mut self,
        src: &mut ByteReader,
        siz: &SizMarker,
    ) -> Result<(), CodecError> {
        if siz.rsiz & 0x8200 != 0x8200 {
            return Err(invalid());
        }
        let len = src.read_u16()?.checked_sub(2).ok_or_else(invalid)?;
        let mut br = ByteReader::new(src.read_bytes(len.into())?);
        let index = usize::from(br.read_u16()?);
        let depth = br.read_u8()?;
        let precision = (depth & 127) + 1;
        if precision > 38 || self.nlt.contains_key(&index) {
            return Err(invalid());
        }
        let curve = Curve::read(&mut br)?;
        self.nlt.insert(
            index,
            Nlt {
                precision,
                signed: depth & 128 != 0,
                curve,
            },
        );
        Ok(())
    }

    fn point(&self, c: usize) -> Option<&Nlt> {
        self.nlt
            .get(&c)
            .or_else(|| self.nlt.get(&usize::from(u16::MAX)))
    }

    fn check_indices(&self, count: usize) -> Result<(), CodecError> {
        if self
            .nlt
            .keys()
            .any(|&i| i != usize::from(u16::MAX) && i >= count)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Tile<'_> {
    pub(super) fn point<'a>(&'a self, main: &'a Overrides, c: usize) -> Option<&'a Nlt> {
        // A type-zero marker masks a lower-priority curve.
        self.components
            .point(c)
            .or_else(|| main.point(c))
            .filter(|p| !matches!(p.curve, Curve::Identity))
    }
}

pub(super) fn outputs(
    inputs: &[ComponentInfo],
    main: &Overrides,
    tiles: &[Tile],
) -> Result<Option<Vec<ComponentInfo>>, CodecError> {
    if main.nlt.is_empty() && tiles.iter().all(|t| t.components.nlt.is_empty()) {
        return Ok(None);
    }
    main.check_indices(inputs.len())?;
    let mut outputs = inputs.to_vec();
    let mut first = true;
    let mut inherited = false;
    for tile in tiles.iter().filter(|t| t.parts != 0) {
        if tile.components.nlt.is_empty() {
            if inherited {
                continue;
            }
            inherited = true;
        }
        tile.components.check_indices(inputs.len())?;
        for (c, (src, dst)) in inputs.iter().zip(&mut outputs).enumerate() {
            let layout = (src.precision, src.signed);
            let depth = if let Some(nlt) = tile.components.point(c).or_else(|| main.point(c)) {
                match &nlt.curve {
                    Curve::Lut { values, .. } if values.len() as u64 > 1u64 << src.precision => {
                        return Err(invalid())
                    }
                    Curve::Identity | Curve::SignMagnitude
                        if layout != (nlt.precision, nlt.signed) =>
                    {
                        return Err(invalid())
                    }
                    _ => {}
                }
                (nlt.precision, nlt.signed)
            } else {
                layout
            };
            if !first && depth != (dst.precision, dst.signed) {
                return Err(CodecError::Unsupported(
                    "inconsistent tile output depths".into(),
                ));
            }
            (dst.precision, dst.signed) = depth;
        }
        first = false;
    }
    Ok(Some(outputs))
}

impl Nlt {
    pub(super) fn reversible(&self) -> bool {
        matches!(self.curve, Curve::Identity | Curve::SignMagnitude)
    }

    pub(super) fn inverse(&self, value: f64, input: &ComponentInfo) -> i64 {
        let input_half = 1i64 << (input.precision - 1);
        let input_max = (2 * input_half - 1) as f64;
        let input_shift = if input.signed { input_half as f64 } else { 0.0 };
        let half = 1i64 << (self.precision - 1);
        let max = (2 * half - 1) as f64;
        let shift = if self.signed { half } else { 0 };
        let result = match &self.curve {
            Curve::Identity => unreachable!("identity is resolved before reconstruction"),
            Curve::SignMagnitude => {
                // K.2.3 is an involution on the signed negative range.
                // Keep the integer bit pattern, including negative zero.
                let v = (value.round_ties_even() as i64).clamp(-shift, 2 * half - 1 - shift);
                return sign_magnitude(v, half);
            }
            Curve::Gamma {
                exponent,
                slope,
                threshold,
                scale,
                offset,
            } => {
                // K-2 and K-3 preserve the sign of the gamma input.
                let y = value.clamp(-input_shift, input_max - input_shift) / input_max;
                let z = if y.abs() <= *threshold {
                    y / slope
                } else {
                    ((y.abs() + offset) / scale)
                        .powf(1.0 / exponent)
                        .copysign(y)
                };
                z * max
            }
            Curve::Lut {
                min,
                max: end,
                values,
            } => {
                // K-6 through K-9. Signed LUT samples use a shifted unit interval.
                let y = (value + input_shift) / input_max;
                let last = values.len() - 1;
                let pos = ((y - min) / (end - min)).clamp(0.0, 1.0) * last as f64;
                let k = (pos as usize).min(last - 1);
                let z = values[k] + (pos - k as f64) * (values[k + 1] - values[k]);
                (z * max - shift as f64).round_ties_even()
            }
        };
        (result as i64).clamp(-shift, 2 * half - 1 - shift)
    }
}

impl Curve {
    fn read(br: &mut ByteReader) -> Result<Self, CodecError> {
        let curve = match br.read_u8()? {
            0 => Curve::Identity,
            1 => {
                let mut parameter = || -> Result<f64, CodecError> {
                    Ok(f64::from(br.read_u8()?) + f64::from(br.read_u16()?) / 65535.0)
                };
                let exponent = parameter()?;
                let slope = parameter()?;
                let threshold = parameter()?;
                let scale = parameter()?;
                let offset = parameter()?;
                if exponent == 0.0 || slope == 0.0 || scale == 0.0 {
                    return Err(invalid());
                }
                Curve::Gamma {
                    exponent,
                    slope,
                    threshold,
                    scale,
                    offset,
                }
            }
            2 => {
                let count = usize::from(br.read_u16()?) + 1;
                let min = f64::from(br.read_u32()?) / f64::from(u32::MAX);
                let max = f64::from(br.read_u32()?) / f64::from(u32::MAX);
                let bits = br.read_u8()?;
                if !(2..=8192).contains(&count) || min >= max || !(1..=32).contains(&bits) {
                    return Err(invalid());
                }
                let limit = u32::MAX >> (32 - bits);
                let mut values = Vec::with_capacity(count);
                for _ in 0..count {
                    let raw = match bits {
                        1..=8 => u32::from(br.read_u8()?),
                        9..=16 => u32::from(br.read_u16()?),
                        _ => br.read_u32()?,
                    };
                    if raw > limit {
                        return Err(invalid());
                    }
                    values.push(f64::from(raw) / f64::from(limit));
                }
                Curve::Lut { min, max, values }
            }
            3 => Curve::SignMagnitude,
            _ => {
                return Err(CodecError::Unsupported(
                    "JPEG 2000 non-linearity type".into(),
                ))
            }
        };
        if br.remaining() != 0 {
            return Err(invalid());
        }
        Ok(curve)
    }
}

// Build the marker payload first so analysis uses exactly the quantized
// parameters that synthesis will read.
fn parameters(transform: &PointTransform, depth: u8) -> Result<Vec<u8>, CodecError> {
    let mut data = ByteWriter::default();
    match transform {
        PointTransform::Identity => data.write_u8(0),
        PointTransform::SignMagnitude => data.write_u8(3),
        PointTransform::Gamma {
            exponent,
            slope,
            threshold,
            scale,
            offset,
        } => {
            data.write_u8(1);
            for &v in [exponent, slope, threshold, scale, offset] {
                if !(0.0..=256.0).contains(&v) {
                    return Err(invalid());
                }
                let integer = v as u8;
                data.write_u8(integer);
                data.write_u16(((v - f64::from(integer)) * 65535.).round() as u16);
            }
        }
        PointTransform::Lookup {
            min,
            max,
            precision,
            values,
        } => {
            if !(2..=8192).contains(&values.len())
                || values.len() as u64 > 1u64 << depth
                || !(1..=32).contains(precision)
                || !(0.0..=1.0).contains(min)
                || !(0.0..=1.0).contains(max)
                || values.first() == values.last()
                || !(values.is_sorted() || values.is_sorted_by(|a, b| a >= b))
            {
                return Err(invalid());
            }
            data.write_u8(2);
            data.write_u16((values.len() - 1) as u16);
            for &v in [min, max] {
                data.write_u32((v * f64::from(u32::MAX)).round() as u32);
            }
            data.write_u8(*precision);
            for &v in values {
                if v > u32::MAX >> (32 - precision) {
                    return Err(invalid());
                }
                match precision {
                    1..=8 => data.write_u8(v as u8),
                    9..=16 => data.write_u16(v as u16),
                    _ => data.write_u32(v),
                }
            }
        }
    }
    Ok(data.into_bytes())
}

impl Curve {
    fn forward(&self, sample: i64, half: i64, signed: bool) -> i64 {
        let range = (2 * half - 1) as f64;
        let bias = if signed { half } else { 0 };
        let result = match self {
            Self::Identity => return sample,
            Self::SignMagnitude => return sign_magnitude(sample, half),
            Self::Gamma {
                exponent,
                slope,
                threshold,
                scale,
                offset,
            } => {
                let z = sample as f64 / range;
                let y = if z.abs() <= threshold / slope {
                    z * slope
                } else {
                    z.signum() * (scale * z.abs().powf(*exponent) - offset)
                };
                y * range
            }
            Self::Lut { min, max, values } => {
                // Invert K-8. For a plateau choose the first matching entry.
                let z = (sample + bias) as f64 / range;
                let last = values.len() - 1;
                let rising = values[0] < values[last];
                let end = values.partition_point(|&v| if rising { v < z } else { v > z });
                let pos = if end == 0 {
                    0.0
                } else if end > last {
                    1.0
                } else {
                    let start = values[end - 1];
                    ((end - 1) as f64 + (z - start) / (values[end] - start)) / last as f64
                };
                (min + pos * (max - min)) * range - bias as f64
            }
        };
        (result.round_ties_even() as i64).clamp(-bias, 2 * half - 1 - bias)
    }
}

fn sign_magnitude(value: i64, half: i64) -> i64 {
    if value < 0 {
        -half - value - 1
    } else {
        value
    }
}

struct Prepared {
    curve: Curve,
    depth: u8,
    data: Vec<u8>,
}

impl Prepared {
    fn new(transform: &PointTransform, precision: u8, signed: bool) -> Result<Self, CodecError> {
        let data = parameters(transform, precision)?;
        let curve = Curve::read(&mut ByteReader::new(&data))?;
        Ok(Self {
            curve,
            depth: (precision - 1) | (u8::from(signed) << 7),
            data,
        })
    }

    fn write(&self, markers: &mut ByteWriter, index: u16) {
        markers.write_u16(super::MARKER_NLT);
        markers.write_u16(5 + self.data.len() as u16);
        markers.write_u16(index);
        markers.write_u8(self.depth);
        markers.write_bytes(&self.data);
    }

    fn apply<T: Coefficient>(&self, samples: &mut [T], centered: bool) -> Result<(), CodecError> {
        let half = 1i64 << (self.depth & 127);
        let signed = self.depth & 128 != 0;
        let offset = if !signed && centered { half } else { 0 };
        let min = if signed { -half } else { 0 };
        for word in samples {
            let sample = (*word).into() + offset;
            if !(min..min + 2 * half).contains(&sample) {
                return Err(invalid());
            }
            *word = T::from_i64(self.curve.forward(sample, half, signed) - offset);
        }
        Ok(())
    }
}

// Prepare curves once per marker, including lookup tables shared by many tiles.
// The same selection drives analysis and header emission.
#[derive(Default)]
pub(super) struct Encoding {
    main: BTreeMap<u16, Prepared>,
    tiles: BTreeMap<u16, BTreeMap<u16, Prepared>>,
}

impl Encoding {
    pub fn new(
        options: &Jpeg2kOptions,
        count: usize,
        layout: impl Fn(usize) -> (u8, bool),
    ) -> Result<Self, CodecError> {
        let mut result = Self::default();
        let prepare = |c: u16, transform: &PointTransform| {
            if usize::from(c) >= count {
                return Err(invalid());
            }
            let (bits, signed) = layout(usize::from(c));
            Prepared::new(transform, bits, signed)
        };
        for (&c, transform) in &options.point_transforms {
            result.main.insert(c, prepare(c, transform)?);
        }
        for (&(tile, c), transform) in &options.tile_point_transforms {
            result
                .tiles
                .entry(tile)
                .or_default()
                .insert(c, prepare(c, transform)?);
        }
        Ok(result)
    }

    pub fn write_main(&self, header: &mut ByteWriter, tile_count: usize) -> Result<(), CodecError> {
        if self
            .tiles
            .keys()
            .next_back()
            .is_some_and(|&t| usize::from(t) >= tile_count)
        {
            return Err(CodecError::InvalidData(
                "NLT tile index outside grid".into(),
            ));
        }
        for (&c, point) in &self.main {
            point.write(header, c);
        }
        Ok(())
    }

    pub fn write_tile(&self, header: &mut ByteWriter, tile: u16) {
        if let Some(local) = self.tiles.get(&tile) {
            for (&c, point) in local {
                point.write(header, c);
            }
        }
    }

    pub fn apply<T: Coefficient>(
        &self,
        tile: u16,
        c: u16,
        samples: &mut [T],
        centered: bool,
    ) -> Result<(), CodecError> {
        if let Some(point) = self
            .tiles
            .get(&tile)
            .and_then(|m| m.get(&c))
            .or_else(|| self.main.get(&c))
        {
            point.apply(samples, centered)?;
        }
        Ok(())
    }
}
