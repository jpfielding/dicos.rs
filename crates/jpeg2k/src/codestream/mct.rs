//! T.801 A.3 and Annex J. Components within a stage all read the same input.
use super::{ByteReader, CodecError, ComponentInfo, Rect, Sample};
use crate::tile::Plane;
use crate::ComponentTransform;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid Part 2 component transform".into())
}

#[derive(Default)]
pub(super) struct Header {
    depths: Vec<u8>,
    order: Option<Vec<u8>>,
    main: Option<Arc<Header>>,
    arrays: BTreeMap<(u8, u8), Vec<f64>>,
    pub kernels: BTreeMap<u8, Arc<super::atk::Kernel>>,
    stages: BTreeMap<u8, Vec<Collection>>,
    pending: BTreeMap<(u16, u16), Series>,
    segmented_bytes: usize,
}

struct Definition<'a> {
    field: u16,
    data: Cow<'a, [u8]>,
}

struct Series {
    last: u16,
    next: u16,
    data: Vec<u8>,
}

struct Collection {
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    offset: u8,
    transform: Transform,
}

enum Transform {
    Matrix(u8),
    ReversibleMatrix(u8),
    Dependency(u8),
    ReversibleDependency(u8),
    Wavelet97(Vec<(usize, usize)>),
    Wavelet53(Vec<(usize, usize)>),
    Custom(u8, Vec<(usize, usize)>),
}

impl Transform {
    fn reversible(&self, header: &Header) -> Result<bool, CodecError> {
        if let Self::Custom(index, _) = self {
            return Ok(header.kernel(*index)?.reversible());
        }
        Ok(matches!(
            self,
            Self::ReversibleMatrix(_) | Self::ReversibleDependency(_) | Self::Wavelet53(_)
        ))
    }
}

fn exact(v: f64) -> bool {
    v.fract() == 0.0 && v.abs() <= 2f64.powi(53)
}

fn scaled(sum: i128, scale: i128) -> Result<i128, CodecError> {
    if scale <= 0 || !(scale as u128).is_power_of_two() {
        return Err(invalid());
    }
    Ok((sum + scale / 2).div_euclid(scale))
}

fn sample(value: i128) -> Result<i64, CodecError> {
    if value.abs() > 1 << 53 {
        return Err(invalid());
    }
    Ok(value as i64)
}

// J-4 through J-6. Each lifting step reads only the other components.
// The final step visits the last component again and may reverse its sign.
fn lift_matrix(values: &mut [i64], coefficients: &[f64], forward: bool) -> Result<(), CodecError> {
    let n = values.len();
    if coefficients.is_empty() {
        return Ok(());
    }
    for i in 0..=n {
        let step = if forward { n - i } else { i };
        let row = &coefficients[step * n..(step + 1) * n];
        let target = n - 1 - step % n;
        let scale = row[target] as i128;
        // At most 2^14 terms of at most 2^53 * 2^53 each.
        let sum = row
            .iter()
            .zip(values.iter())
            .enumerate()
            .filter(|(i, _)| *i != target)
            .map(|(_, (&k, &v))| k as i128 * i128::from(v))
            .sum();
        let divisor = if step == n { scale.abs() } else { scale };
        let delta = scaled(sum, divisor)?;
        let v = i128::from(values[target]);
        values[target] = sample(if forward {
            scale.signum() * v + delta
        } else {
            scale.signum() * (v - delta)
        })?;
    }
    Ok(())
}

// Previous-frame prediction stores a dense triangle with only one active
// coefficient per row. Find the first term once per array, before decoding.
fn prediction_starts(mut data: &[f64], n: usize, reversible: bool) -> Vec<usize> {
    let mut starts = vec![0; n];
    for (j, start) in starts.iter_mut().enumerate().skip(1) {
        let (row, rest) = data.split_at(j + usize::from(reversible));
        *start = row[..j].iter().position(|&v| v != 0.0).unwrap_or(j);
        data = rest;
    }
    starts
}

// J-14 and J-15. Each packed row ends with its divisor. Predictions
// use previously reconstructed samples, including their offsets.
fn inverse_dependency(
    values: &mut [i64],
    mut coefficients: &[f64],
    starts: &[usize],
    offsets: &[f64],
) -> Result<(), CodecError> {
    for j in 0..values.len() {
        let mut value = i128::from(values[j]) + offsets.get(j).copied().unwrap_or_default() as i128;
        if j > 0 && !coefficients.is_empty() {
            let (row, rest) = coefficients.split_at(j + 1);
            coefficients = rest;
            let start = starts[j];
            let sum = row[start..j]
                .iter()
                .zip(&values[start..j])
                .map(|(&k, &v)| k as i128 * i128::from(v))
                .sum();
            value += scaled(sum, row[j] as i128)?;
        }
        values[j] = sample(value)?;
    }
    Ok(())
}

fn indices(br: &mut ByteReader) -> Result<Vec<usize>, CodecError> {
    let field = br.read_u16()?;
    let count = field & 0x7fff;
    if count == 0 || count > 16384 {
        return Err(invalid());
    }
    (0..count)
        .map(|_| {
            let index = if field & 0x8000 == 0 {
                u16::from(br.read_u8()?)
            } else {
                br.read_u16()?
            };
            if index >= 16384 {
                return Err(invalid());
            }
            Ok(usize::from(index))
        })
        .collect()
}

fn wavelet_levels(x0: u32, frames: usize, count: u8) -> Result<Vec<(usize, usize)>, CodecError> {
    let bounds = Rect {
        x0,
        x1: x0.checked_add(frames as u32).ok_or_else(invalid)?,
        y0: 0,
        y1: 1,
    };
    Ok((0..count)
        .rev()
        .map(|level| {
            let r = bounds.reduced(level.into());
            (r.width() as usize, (r.x0 & 1) as usize)
        })
        .collect())
}

impl Collection {
    fn read(br: &mut ByteReader) -> Result<Self, CodecError> {
        let kind = br.read_u8()?;
        let inputs = indices(br)?;
        let outputs = indices(br)?;
        let flags = br.read_u8()?;
        let offset = br.read_u8()?;
        let index = br.read_u8()?;
        let transform = match kind {
            0 if flags == 0 && inputs.len() == outputs.len() => Transform::Dependency(index),
            0 if flags == 1 && inputs.len() == outputs.len() => {
                Transform::ReversibleDependency(index)
            }
            1 if flags == 1 && inputs.len() == outputs.len() => Transform::ReversibleMatrix(index),
            1 if flags == 0 => Transform::Matrix(index),
            3 if flags <= 32 && inputs.len() == outputs.len() => {
                let levels = wavelet_levels(br.read_u32()?, inputs.len(), flags)?;
                match index {
                    0 => Transform::Wavelet97(levels),
                    1 => Transform::Wavelet53(levels),
                    _ => Transform::Custom(index, levels),
                }
            }
            _ => {
                return Err(CodecError::Unsupported(
                    "Part 2 component collection type or kernel".into(),
                ))
            }
        };
        Ok(Self {
            inputs,
            outputs,
            offset,
            transform,
        })
    }
}

impl Header {
    // T.801 Tables A.32 and A.34. Only the first segment carries the
    // final index. Different series may be interleaved in the header.
    fn segment<'a>(
        &mut self,
        marker: u16,
        br: &mut ByteReader<'a>,
    ) -> Result<Option<Definition<'a>>, CodecError> {
        let part = br.read_u16()?;
        let field = if marker == 0xff74 {
            br.read_u16()?
        } else {
            u16::from(br.read_u8()?)
        };
        let key = (marker, field);
        if part == 0 {
            let last = br.read_u16()?;
            if self.pending.contains_key(&key) {
                return Err(invalid());
            }
            if last == 0 {
                return Ok(Some(Definition {
                    field,
                    data: Cow::Borrowed(br.read_bytes(br.remaining())?),
                }));
            }
            self.pending.insert(
                key,
                Series {
                    last,
                    next: 0,
                    data: Vec::new(),
                },
            );
        }
        let series = self.pending.get_mut(&key).ok_or_else(invalid)?;
        if part != series.next {
            return Err(invalid());
        }
        self.segmented_bytes += br.remaining();
        if self.segmented_bytes > 32 * 1024 * 1024 {
            return Err(CodecError::Unsupported(
                "segmented component transform size limit".into(),
            ));
        }
        series
            .data
            .extend_from_slice(br.read_bytes(br.remaining())?);
        if part < series.last {
            series.next += 1;
            return Ok(None);
        }
        let series = self.pending.remove(&key).ok_or_else(invalid)?;
        Ok(Some(Definition {
            field,
            data: Cow::Owned(series.data),
        }))
    }

    pub(super) fn read(&mut self, marker: u16, src: &mut ByteReader) -> Result<(), CodecError> {
        let len = src.read_u16()?.checked_sub(2).ok_or_else(invalid)?;
        let mut br = ByteReader::new(src.read_bytes(len.into())?);
        match marker {
            0xff78 if self.depths.is_empty() => {
                let field = br.read_u16()?;
                let n = usize::from(field & 0x7fff);
                if !(1..=16384).contains(&n) {
                    return Err(invalid());
                }
                self.depths = if field & 0x8000 != 0 {
                    vec![br.read_u8()?; n]
                } else {
                    br.read_bytes(n)?.to_vec()
                };
            }
            0xff77 if self.order.is_none() => {
                let n = br.read_u8()?;
                self.order = Some(br.read_bytes(n.into())?.to_vec());
            }
            0xff74 => {
                let Some(Definition { field, data }) = self.segment(marker, &mut br)? else {
                    return Ok(());
                };
                let mut br = ByteReader::new(&data);
                let index = field as u8;
                let kind = ((field >> 8) & 3) as u8;
                if index == 0 || kind == 3 || field >> 12 != 0 {
                    return Err(invalid());
                }
                let mut values = Vec::new();
                while br.remaining() != 0 {
                    let value = match field >> 10 {
                        0 => f64::from(br.read_u16()? as i16),
                        1 => f64::from(br.read_u32()? as i32),
                        2 => f64::from(f32::from_bits(br.read_u32()?)),
                        _ => {
                            f64::from_be_bytes(br.read_bytes(8)?.try_into().map_err(|_| invalid())?)
                        }
                    };
                    if !value.is_finite() {
                        return Err(invalid());
                    }
                    values.push(value);
                }
                if self.arrays.len() >= 255 || self.arrays.insert((kind, index), values).is_some() {
                    return Err(invalid());
                }
            }
            0xff75 => {
                let Some(Definition { field, data }) = self.segment(marker, &mut br)? else {
                    return Ok(());
                };
                let mut br = ByteReader::new(&data);
                let id = field as u8;
                let count = br.read_u16()?;
                let mut stage = Vec::new();
                for _ in 0..count {
                    stage.push(Collection::read(&mut br)?);
                }
                if br.remaining() != 0
                    || stage.is_empty()
                    || self.stages.insert(id, stage).is_some()
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        if br.remaining() != 0 {
            return Err(invalid());
        }
        Ok(())
    }

    // T.801 A.3.7–9. Resolve each array and collection independently.
    // A local series is complete in its own header, never across headers.
    fn values(&self, kind: u8, index: u8) -> &[f64] {
        let key = (kind, index);
        self.arrays
            .get(&key)
            .or_else(|| self.main.as_ref()?.arrays.get(&key))
            .map_or(&[], Vec::as_slice)
    }

    fn kernel(&self, index: u8) -> Result<&super::atk::Kernel, CodecError> {
        self.kernels
            .get(&index)
            .or_else(|| self.main.as_ref()?.kernels.get(&index))
            .map(Arc::as_ref)
            .ok_or_else(invalid)
    }

    fn stage(&self, id: &u8) -> Result<&[Collection], CodecError> {
        self.stages
            .get(id)
            .or_else(|| self.main.as_ref()?.stages.get(id))
            .map(Vec::as_slice)
            .ok_or_else(invalid)
    }

    fn array(&self, index: u8, kind: u8, len: usize) -> Result<(), CodecError> {
        if index != 0 && (len == 0 || self.values(kind, index).len() != len) {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn outputs(
        &self,
        inputs: &[ComponentInfo],
    ) -> Result<Vec<ComponentInfo>, CodecError> {
        let first = &inputs[0];
        if !self.pending.is_empty()
            || self.depths.is_empty()
            || inputs.iter().any(|c| c.step() != first.step())
        {
            return Err(invalid());
        }
        let mut outputs = Vec::new();
        for &depth in &self.depths {
            let info = ComponentInfo {
                precision: (depth & 127) + 1,
                signed: depth & 128 != 0,
                ..first.clone()
            };
            info.validate()?;
            outputs.push(info);
        }
        Ok(outputs)
    }

    pub(super) fn finish(
        mut self,
        main: &Arc<Header>,
        inputs: usize,
        outputs: usize,
        flags: u8,
    ) -> Result<Option<Arc<Pipeline>>, CodecError> {
        if !self.pending.is_empty() || flags == 1 {
            return Err(invalid());
        }
        let order = self.order.take().or_else(|| main.order.clone());
        // An explicit zero stage count cancels inherited ordering (J.2).
        // The ordinary tile path restores the DC shift using CBD.
        if order.as_ref().is_some_and(Vec::is_empty) || (flags == 0 && order.is_none()) {
            if inputs != outputs {
                return Err(invalid());
            }
            return Ok(None);
        }
        let order = order.ok_or_else(invalid)?;
        self.main = Some(Arc::clone(main));
        let mut width = inputs;
        let mut scratch = width.max(outputs);
        let mut used = 0;
        let mut reversible = true;
        let mut work = 0u64;
        let mut starts = BTreeMap::new();
        for (stage_number, id) in order.iter().enumerate() {
            let stage = self.stage(id)?;
            let mut seen = vec![false; width];
            let mut written = Vec::new();
            for collection in stage {
                let n = collection.inputs.len();
                let m = collection.outputs.len();
                scratch = scratch.max(n);
                for &i in &collection.inputs {
                    if i >= seen.len() {
                        // Only intermediate stages can supply implicit zero planes.
                        if stage_number == 0 {
                            return Err(invalid());
                        }
                        seen.resize(i + 1, false);
                    }
                    seen[i] = true;
                }
                for &i in &collection.outputs {
                    if i >= written.len() {
                        written.resize(i + 1, false);
                    }
                    if written[i] {
                        return Err(invalid());
                    }
                    written[i] = true;
                }
                self.array(collection.offset, 2, m)?;
                work += (n + m) as u64;
                let integral = collection.transform.reversible(&self)?;
                reversible &= integral;
                if integral && !self.values(2, collection.offset).iter().copied().all(exact) {
                    return Err(invalid());
                }
                let (index, kind, len) = match collection.transform {
                    Transform::Matrix(index) => (index, 1, n * m),
                    Transform::ReversibleMatrix(index) => (index, 1, n * (n + 1)),
                    Transform::Dependency(index) => (index, 0, n * (n - 1) / 2),
                    Transform::ReversibleDependency(index) => (index, 0, n * (n + 1) / 2 - 1),
                    Transform::Custom(index, ref levels) => {
                        used |= 4;
                        work += self.kernel(index)?.work
                            * levels.iter().map(|&(n, _)| n as u64).sum::<u64>();
                        continue;
                    }
                    Transform::Wavelet97(_) | Transform::Wavelet53(_) => {
                        used |= 4;
                        continue;
                    }
                };
                used |= 2;
                self.array(index, kind, len)?;
                if index != 0 {
                    let skipped = if kind == 0 {
                        let rows = starts.entry((index, integral)).or_insert_with(|| {
                            prediction_starts(self.values(kind, index), n, integral)
                        });
                        rows.iter().sum::<usize>()
                    } else {
                        0
                    };
                    work += (len - skipped) as u64;
                    if integral && !self.values(kind, index).iter().copied().all(exact) {
                        return Err(invalid());
                    }
                }
            }
            if seen.contains(&false) {
                return Err(invalid());
            }
            width = written.len();
            scratch = scratch.max(width).max(seen.len());
        }
        if width > outputs || used != flags {
            return Err(invalid());
        }
        work += scratch as u64 * (order.len() as u64 + 1);
        Ok(Some(Arc::new(Pipeline {
            reversible,
            order,
            header: self,
            starts,
            scratch,
            work,
        })))
    }
}

pub(super) struct Pipeline {
    order: Vec<u8>,
    pub reversible: bool,
    header: Header,
    starts: BTreeMap<(u8, bool), Vec<usize>>,
    scratch: usize,
    work: u64,
}

pub(super) fn check_work(work: u64, area: u64) -> Result<(), CodecError> {
    if work.saturating_mul(area) > 1 << 32 {
        return Err(CodecError::Unsupported(
            "component transform work limit".into(),
        ));
    }
    Ok(())
}

impl Pipeline {
    pub(super) fn inverse<S: Sample, C: super::Coefficient>(
        &self,
        planes: &[Plane<C>],
        infos: &[ComponentInfo],
        tile: &super::Tile,
        main: &super::Overrides,
    ) -> Result<Vec<Vec<S>>, CodecError> {
        let points: Vec<_> = (0..infos.len()).map(|c| tile.point(main, c)).collect();
        let size = match &planes[0] {
            Plane::Integer(p) => p.len(),
            Plane::Float(p) => p.len(),
        };
        check_work(self.work, size as u64)?;
        let mut result = vec![vec![S::default(); size]; infos.len()];
        let mut current = vec![0.0; self.scratch];
        let mut next = current.clone();
        let mut wave = vec![0f32; self.scratch];
        let mut line = wave.clone();
        let mut integers = vec![0i64; self.scratch];
        let mut temp = integers.clone();
        let mut custom = Vec::new();
        let mut scratch = Vec::new();
        let h = &self.header;
        for pixel in 0..size {
            current.fill(0.0);
            for (dst, plane) in current.iter_mut().zip(planes) {
                *dst = match plane {
                    Plane::Float(p) => f64::from(p[pixel]),
                    Plane::Integer(p) => Into::<i64>::into(p[pixel]) as f64,
                };
            }
            for id in &self.order {
                next.fill(0.0);
                for c in h.stage(id)? {
                    let offsets = h.values(2, c.offset);
                    if let Transform::Custom(index, levels) = &c.transform {
                        let kernel = h.kernel(*index)?;
                        custom.clear();
                        custom.extend(c.inputs.iter().map(|&i| current[i]));
                        if kernel.reversible() && !custom.iter().copied().all(exact) {
                            return Err(invalid());
                        }
                        scratch.resize(custom.len(), 0.);
                        for &(n, phase) in levels {
                            kernel.inverse(&mut custom[..n], &mut scratch, phase)?;
                        }
                    } else if c.transform.reversible(h)? {
                        for (v, &i) in integers.iter_mut().zip(&c.inputs) {
                            if !exact(current[i]) {
                                return Err(invalid());
                            }
                            *v = current[i] as i64;
                        }
                        let values = &mut integers[..c.inputs.len()];
                        match c.transform {
                            Transform::ReversibleMatrix(index) => {
                                lift_matrix(values, h.values(1, index), false)?
                            }
                            Transform::ReversibleDependency(index) => {
                                let starts = self
                                    .starts
                                    .get(&(index, true))
                                    .map_or(&[][..], Vec::as_slice);
                                inverse_dependency(values, h.values(0, index), starts, offsets)?
                            }
                            _ => {}
                        }
                    }
                    if let Transform::Wavelet53(levels) = &c.transform {
                        for &(n, phase) in levels {
                            crate::dwt::transform_53_line(
                                &mut integers,
                                1,
                                &mut temp[..n],
                                phase,
                                true,
                            );
                            if integers[..n].iter().any(|v| v.unsigned_abs() > 1 << 53) {
                                return Err(invalid());
                            }
                        }
                    }
                    if let Transform::Wavelet97(levels) = &c.transform {
                        for (v, &i) in wave.iter_mut().zip(&c.inputs) {
                            *v = current[i] as f32;
                        }
                        for &(n, phase) in levels {
                            // Spatial synthesis folds the high-pass gain of two
                            // into the lifting kernel. Component coefficients
                            // already include that gain (T.801 J.3.2.1).
                            for v in &mut wave[(n + 1 - phase) / 2..n] {
                                *v *= 0.5;
                            }
                            crate::dwt::inverse_97_line(&mut wave, 1, &mut line[..n], phase);
                        }
                    }
                    for (row, &out) in c.outputs.iter().enumerate() {
                        let offset = offsets.get(row).copied().unwrap_or_default();
                        next[out] = match c.transform {
                            Transform::Custom(_, _) => custom[row] + offset,
                            Transform::Wavelet97(_) => f64::from(wave[row]) + offset,
                            Transform::Wavelet53(_) | Transform::ReversibleMatrix(_) => {
                                sample(i128::from(integers[row]) + offset as i128)? as f64
                            }
                            Transform::ReversibleDependency(_) => integers[row] as f64,
                            Transform::Dependency(index) => {
                                let start = row * (row + 1) / 2 - row;
                                let prediction = if index == 0 {
                                    0.0
                                } else {
                                    let skip = self.starts[&(index, false)][row];
                                    h.values(0, index)[start + skip..start + row]
                                        .iter()
                                        .zip(&c.outputs[skip..row])
                                        .map(|(&k, &i)| k * next[i])
                                        .sum()
                                };
                                // J.3.1.2.1 specifies unity for absent offsets.
                                current[c.inputs[row]]
                                    + offsets.get(row).copied().unwrap_or(1.0)
                                    + prediction
                            }
                            Transform::Matrix(0) => {
                                c.inputs.get(row).map_or(0.0, |&i| current[i]) + offset
                            }
                            Transform::Matrix(index) => {
                                let start = row * c.inputs.len();
                                h.values(1, index)[start..]
                                    .iter()
                                    .zip(&c.inputs)
                                    .map(|(&k, &i)| k * current[i])
                                    .sum::<f64>()
                                    + offset
                            }
                        };
                        if !next[out].is_finite() {
                            return Err(invalid());
                        }
                    }
                }
                std::mem::swap(&mut current, &mut next);
            }
            for (c, ((dst, info), &v)) in result.iter_mut().zip(infos).zip(&current).enumerate() {
                if let Some(point) = points[c] {
                    dst[pixel] = S::word(point.inverse(v, info));
                    continue;
                }
                let half = 1i64 << (info.precision - 1);
                let min = if info.signed { -half } else { 0 };
                dst[pixel] = S::word((v as i64).clamp(min, min + 2 * half - 1));
            }
        }
        Ok(result)
    }
}

// Apply the component wavelet after converting the tile to float so the
// spatial transform sees the full fractional coefficients (T.801 J.3.2).
#[cfg(any(feature = "encode", test))]
fn forward_97<T>(planes: &mut [Plane<T>], channels: usize, levels: &[(usize, usize)]) {
    let mut samples: Vec<_> = planes
        .iter_mut()
        .map(|p| match p {
            Plane::Float(values) => values,
            Plane::Integer(_) => unreachable!("irreversible coding uses floating-point planes"),
        })
        .collect();
    let frames = samples.len() / channels;
    let mut line = vec![0f32; frames];
    let mut scratch = line.clone();
    for c in 0..channels {
        for i in 0..samples[0].len() {
            for (v, p) in line.iter_mut().zip(samples[c..].iter().step_by(channels)) {
                *v = p[i];
            }
            for &(n, phase) in levels.iter().rev() {
                crate::dwt::forward_97_line(&mut line, 1, &mut scratch[..n], phase);
                // Undo spatial normalization on this level's high-pass band.
                for high in &mut line[(n + 1 - phase) / 2..n] {
                    *high *= 2.0;
                }
            }
            for (&v, p) in line.iter().zip(samples[c..].iter_mut().step_by(channels)) {
                p[i] = v;
            }
        }
    }
}

/// Encode one Annex J level across frames. Reversible quantization selects
/// 5/3. Scalar quantization selects 9/7 for both component and spatial coding.
/// Planes are frame-major with `channels` adjacent planes per frame. Each
/// channel is transformed independently. Pass actual signed or unsigned
/// values, with the reconstructed precision and sign in `options`.
#[cfg(any(feature = "encode", test))]
pub fn encode_component_wavelet(
    planes: Vec<Vec<i64>>,
    width: u32,
    height: u32,
    channels: usize,
    options: &super::Jpeg2kOptions,
    out: &mut dyn std::io::Write,
) -> Result<(), CodecError> {
    let mut wavelet = options.clone();
    wavelet.part2_transform = ComponentTransform::Wavelet;
    wavelet.part2_tile_transforms.clear();
    encode_component_planes(planes, width, height, channels, &wavelet, out)
}

// J-13 and J-15 with unit prediction from the previous frame. Traverse
// backwards so the predictor always reads the original sample.
#[cfg(any(feature = "encode", test))]
fn differences(planes: &mut [Vec<i64>], channels: usize) {
    for i in (channels..planes.len()).rev() {
        let (before, after) = planes.split_at_mut(i);
        for (value, previous) in after[0].iter_mut().zip(&before[i - channels]) {
            *value -= previous;
        }
    }
}

fn write_prediction(header: &mut super::ByteWriter, frames: usize, reversible: bool) {
    // Each packed row has a single nonzero predictor and, in reversible
    // mode, a unit divisor. A 256-frame reversible array needs two markers.
    let mut array = super::ByteWriter::new();
    for row in 1..frames {
        for _ in 1..row {
            array.write_u16(0);
        }
        array.write_u16(1);
        if reversible {
            array.write_u16(1);
        }
    }
    write_array(header, 0, &array.into_bytes());
}

// Array 2 is shared by all channels. Keep 64-bit elements intact across segments.
fn write_array(header: &mut super::ByteWriter, field: u16, data: &[u8]) {
    write_segments(header, 0xff74, field | 2, data);
}

fn write_segments(header: &mut super::ByteWriter, marker: u16, field: u16, data: &[u8]) {
    let chunks = data.chunks(65520);
    let last = chunks.len() - 1;
    for (part, chunk) in chunks.enumerate() {
        header.write_u16(marker);
        let array = marker == 0xff74;
        header.write_u16(chunk.len() as u16 + 5 + u16::from(array) + if part == 0 { 2 } else { 0 });
        header.write_u16(part as u16);
        if array {
            header.write_u16(field);
        } else {
            header.write_u8(field as u8);
        }
        if part == 0 {
            header.write_u16(last as u16);
        }
        header.write_bytes(chunk);
    }
}

// Undo J-15 from last to first, preserving the original predictors.
fn forward_dependency(
    line: &mut [i64],
    coefficients: &[i32],
    offset: i64,
) -> Result<(), CodecError> {
    for j in (1..line.len()).rev() {
        let start = j * (j + 1) / 2 - 1;
        let row = &coefficients[start..=start + j];
        let sum = row
            .iter()
            .zip(&line[..j])
            .map(|(&k, &v)| i128::from(k) * i128::from(v))
            .sum();
        let prediction = scaled(sum, i128::from(row[j]))?;
        line[j] = sample(i128::from(line[j] - offset) - prediction)?;
    }
    line[0] -= offset;
    Ok(())
}

fn account_float(value: f32, precision: &mut u8) -> Result<(), CodecError> {
    if !value.is_finite() {
        return Err(invalid());
    }
    while *precision <= 38 {
        let half = (1i64 << (*precision - 1)) as f32;
        if (-half..half).contains(&value) {
            break;
        }
        *precision += 1;
    }
    Ok(())
}

// T.801 J-3 and J-13. Apply the forward array before converting to
// spatial f32 planes. A prediction reads original, uncentered samples.
fn forward_array(
    planes: &[Vec<i64>],
    channels: usize,
    transform: &ComponentTransform,
    offset: i64,
    precision: &mut u8,
) -> Result<Vec<Plane<i64>>, CodecError> {
    let frames = planes.len() / channels;
    let (rows, coefficients, prediction) = match transform {
        ComponentTransform::IrreversibleMatrix { analysis, .. } => {
            (analysis.len() / frames, analysis, false)
        }
        ComponentTransform::IrreversibleDependency(a) => (frames, a, true),
        _ => return Err(invalid()),
    };
    let mut result = Vec::with_capacity(rows * channels);
    let mut start = 0;
    for row in 0..rows {
        let len = if prediction { row } else { frames };
        let weights = &coefficients[start..start + len];
        start += len;
        for c in 0..channels {
            let mut values = Vec::with_capacity(planes[0].len());
            for i in 0..planes[0].len() {
                let sum: f64 = weights
                    .iter()
                    .zip(planes[c..].iter().step_by(channels))
                    .map(|(&k, p)| k * p[i] as f64)
                    .sum();
                let value = if prediction {
                    (planes[row * channels + c][i] - offset) as f64 - sum
                } else {
                    sum
                } as f32;
                account_float(value, precision)?;
                values.push(value);
            }
            result.push(Plane::Float(values));
        }
    }
    Ok(result)
}

// Index 2 is reserved by our spatial encoder. A tile may redefine the
// component kernel without changing its inherited spatial transform.
const COMPONENT_KERNEL: u8 = 3;

struct ComponentKernel {
    kernel: super::atk::Kernel,
    marker: Vec<u8>,
    levels: Vec<(usize, usize)>,
}

impl ComponentKernel {
    fn analyze(
        &self,
        mut planes: Vec<Vec<i64>>,
        channels: usize,
        precision: &mut u8,
    ) -> Result<Vec<Plane<i64>>, CodecError> {
        let frames = planes.len() / channels;
        let area = planes[0].len();
        let samples = self.levels.iter().map(|&(n, _)| n as u64).sum::<u64>();
        check_work(
            channels as u64 * (4 * frames as u64 + self.kernel.work * samples),
            area as u64,
        )?;
        let mut floats = if self.kernel.reversible() {
            Vec::new()
        } else {
            vec![vec![0f32; area]; planes.len()]
        };
        let mut line = vec![0.; frames];
        let mut scratch = line.clone();
        for c in 0..channels {
            for i in 0..area {
                for (x, p) in line.iter_mut().zip(planes[c..].iter().step_by(channels)) {
                    *x = p[i] as f64;
                }
                for &(n, phase) in self.levels.iter().rev() {
                    self.kernel
                        .transform(&mut line[..n], &mut scratch, phase, false)?;
                }
                for (j, &value) in line.iter().enumerate() {
                    let index = j * channels + c;
                    if self.kernel.reversible() {
                        let v = value as i64;
                        let magnitude = if v < 0 { !v } else { v };
                        *precision = (*precision).max(65 - magnitude.leading_zeros() as u8);
                        planes[index][i] = v;
                    } else {
                        let value = value as f32;
                        account_float(value, precision)?;
                        floats[index][i] = value;
                    }
                }
            }
        }
        Ok(if self.kernel.reversible() {
            planes.into_iter().map(Plane::Integer).collect()
        } else {
            floats.into_iter().map(Plane::Float).collect()
        })
    }
}

// CBD and SIZ are shared by all tiles. Only the collection and its
// transform arrays may vary in the tile-part headers.
pub(super) struct Encoding {
    pub points: super::nlt::Encoding,
    channels: usize,
    pub capabilities: u16,
    kernels: BTreeMap<Option<u16>, ComponentKernel>,
    frames: usize,
    coded_frames: usize,
    bits: u8,
    offsets: BTreeMap<u16, Vec<i64>>,
    signed: bool,
    reversible: bool,
}

pub(super) fn flags(transform: &ComponentTransform) -> u8 {
    if kind(transform) == 3 {
        4
    } else {
        2
    }
}

impl Encoding {
    pub fn check_work(&self, transform: &ComponentTransform, area: u64) -> Result<(), CodecError> {
        use ComponentTransform::*;
        if self.tree_prediction(transform) {
            // Each stage reads and writes all planes, with at most one
            // coefficient and one divisor per pair, plus pipeline scratch.
            let stages = self.prefix_stages().len() as u64;
            return check_work(
                (4 * stages + 1) * (self.channels * self.frames) as u64,
                area,
            );
        }
        let len = match transform {
            ReversibleMatrix(a) | ReversibleDependency(a) => a.len(),
            IrreversibleMatrix { synthesis, .. } | IrreversibleDependency(synthesis) => {
                synthesis.len()
            }
            _ => return Ok(()),
        };
        let work = self.channels
            * (self.coded_frames + self.frames + 2 * self.frames.max(self.coded_frames) + len);
        check_work(work as u64, area)
    }

    pub fn write_main(&self, header: &mut super::ByteWriter, transform: &ComponentTransform) {
        if !self.tree_prediction(transform) {
            header.write_bytes(&[0xff, 0x77, 0, 4, 1, 1]); // MCO, one stage
        }
        header.write_u16(0xff78);
        header.write_u16(5);
        header.write_u16(0x8000 | (self.channels * self.frames) as u16);
        header.write_u8((self.bits - 1) | (u8::from(self.signed) << 7));
        self.write_definition(header, transform, None);
    }
}

#[cfg(any(feature = "encode", test))]
fn coded_frames(
    transform: &ComponentTransform,
    frames: usize,
    reversible: bool,
) -> Result<usize, CodecError> {
    let fixed = transform.frames_per_collection()?;
    let fractional = matches!(
        transform,
        ComponentTransform::IrreversibleMatrix { .. }
            | ComponentTransform::IrreversibleDependency(_)
    );
    if fixed.is_some_and(|n| fractional == reversible || n != frames) {
        return Err(CodecError::InvalidData(
            "Part 2 array does not match frame count or quantization mode".into(),
        ));
    }
    let coded_frames = match transform {
        ComponentTransform::IrreversibleMatrix { analysis, .. } => analysis.len() / frames,
        _ => frames,
    };
    Ok(coded_frames)
}

fn kind(transform: &ComponentTransform) -> u8 {
    match transform {
        ComponentTransform::Wavelet
        | ComponentTransform::MultilevelWavelet { .. }
        | ComponentTransform::CustomWavelet { .. } => 3,
        ComponentTransform::ReversibleMatrix(_) | ComponentTransform::IrreversibleMatrix { .. } => {
            1
        }
        _ => 0,
    }
}

#[cfg(any(feature = "encode", test))]
fn analyze(
    mut planes: Vec<Vec<i64>>,
    channels: usize,
    transform: &ComponentTransform,
    options: &super::Jpeg2kOptions,
    precision: &mut u8,
    kernel: Option<&ComponentKernel>,
    offsets: &[i64],
) -> Result<Vec<Plane<i64>>, CodecError> {
    let frames = planes.len() / channels;
    let area = planes[0].len();
    let half = 1i64 << (options.precision - 1);
    let min = if options.signed { -half } else { 0 };
    let reversible = !options.quantization.is_lossy();
    let kind = kind(transform);
    let prediction = matches!(transform, ComponentTransform::PreviousFrame);
    let fractional = kind != 3 && !prediction && !reversible;
    for (plane, &offset) in planes.iter_mut().zip(offsets.iter().cycle()) {
        for sample in plane {
            if !(min..min + 2 * half).contains(sample) {
                return Err(invalid());
            }
            if kind != 0 {
                *sample -= offset;
            }
        }
    }

    if let Some(kernel) = kernel {
        return kernel.analyze(planes, channels, precision);
    }
    let levels = match transform {
        ComponentTransform::Wavelet => vec![(frames, 0)],
        ComponentTransform::MultilevelWavelet { levels, origin } => {
            wavelet_levels(*origin, frames, *levels)?
        }
        _ => Vec::new(),
    };
    if !reversible && kind == 3 {
        let mut values: Vec<_> = planes
            .into_iter()
            .map(|plane| Plane::<i64>::Float(plane.into_iter().map(|x| x as f32).collect()))
            .collect();
        forward_97(&mut values, channels, &levels);
        return Ok(values);
    }
    if prediction {
        differences(&mut planes, channels);
        for (plane, &offset) in planes[..channels].iter_mut().zip(offsets) {
            for sample in plane {
                *sample -= offset;
            }
        }
    } else if reversible {
        let matrix: Vec<f64> = match transform {
            ComponentTransform::ReversibleMatrix(a) => a.iter().copied().map(f64::from).collect(),
            _ => Vec::new(),
        };
        let mut line = vec![0i64; frames];
        let mut scratch = line.clone();
        for channel in 0..channels {
            for i in 0..area {
                for (v, p) in line
                    .iter_mut()
                    .zip(planes[channel..].iter().step_by(channels))
                {
                    *v = p[i];
                }
                match transform {
                    ComponentTransform::ReversibleMatrix(_) => {
                        lift_matrix(&mut line, &matrix, true)?
                    }
                    ComponentTransform::ReversibleDependency(a) => {
                        forward_dependency(&mut line, a, offsets[channel])?
                    }
                    ComponentTransform::Wavelet | ComponentTransform::MultilevelWavelet { .. } => {
                        for &(n, phase) in levels.iter().rev() {
                            crate::dwt::transform_53_line(
                                &mut line,
                                1,
                                &mut scratch[..n],
                                phase,
                                false,
                            );
                        }
                    }
                    _ => unreachable!(),
                }
                for (&v, p) in line
                    .iter()
                    .zip(planes[channel..].iter_mut().step_by(channels))
                {
                    if kind != 3
                        || matches!(transform, ComponentTransform::MultilevelWavelet { .. })
                    {
                        let magnitude = if v < 0 { !v } else { v };
                        *precision = (*precision).max(65 - magnitude.leading_zeros() as u8);
                    }
                    p[i] = v;
                }
            }
        }
    }
    let planes = if fractional {
        forward_array(&planes, channels, transform, offsets[0], precision)?
    } else {
        planes.into_iter().map(Plane::Integer).collect()
    };
    Ok(planes)
}

impl Encoding {
    pub fn has_tile_offsets(&self) -> bool {
        self.offsets.len() > 1
    }

    pub fn overrides_offsets(&self, tile: u16) -> bool {
        tile != 0 && self.offsets.contains_key(&tile)
    }

    fn tree_prediction(&self, transform: &ComponentTransform) -> bool {
        self.frames > 256 && matches!(transform, ComponentTransform::PreviousFrame)
    }

    // Brent-Kung inclusive scan over the differences. Each stage adds
    // frame j-stride to j for disjoint pairs, first accumulating subtree
    // totals and then distributing the prefixes. No padding is needed.
    fn prefix_stages(&self) -> Vec<(usize, usize)> {
        let strides = (0..self.frames.ilog2()).map(|i| 1usize << i);
        strides
            .clone()
            .map(|d| (d, 2 * d - 1))
            .chain(
                strides
                    .rev()
                    .filter(|d| 3 * d <= self.frames)
                    .map(|d| (d, 3 * d - 1)),
            )
            .collect()
    }

    fn write_prefix(&self, header: &mut super::ByteWriter, tile: Option<u16>) {
        let stages = self.prefix_stages();
        header.write_u16(0xff77);
        header.write_u16(3 + stages.len() as u16);
        header.write_u8(stages.len() as u8);
        for id in 1..=stages.len() {
            header.write_u8(id as u8);
        }
        // All pairs share one two-frame J-13/J-15 dependency. The first
        // pair of each channel restores the initial level shift exactly once.
        write_prediction(header, 2, self.reversible);
        let base = if self.signed {
            0
        } else {
            1i64 << (self.bits - 1)
        };
        let shifts = tile
            .and_then(|t| self.offsets.get(&t))
            .or_else(|| self.offsets.get(&0));
        for (id, shift) in [(1, base), (3, base - 1)] {
            if id == 3 && !shifts.is_some_and(|values| values.contains(&shift)) {
                continue;
            }
            let mut offsets = [0; 16];
            offsets[..8].copy_from_slice(&(shift as f64).to_be_bytes());
            write_segments(header, 0xff74, 0x0e00 | id, &offsets);
        }
        if !self.reversible {
            // J-13 defaults to unity for an absent offset array.
            write_segments(header, 0xff74, 0x0203, &[0; 4]);
        }
        let count = self.frames * self.channels;
        for (stage, (stride, first)) in stages.into_iter().enumerate() {
            let mut used = vec![false; count];
            let mut data = super::ByteWriter::new();
            let targets = (first..self.frames).step_by(2 * stride);
            let pairs = targets.len() * self.channels;
            data.write_u16((pairs + usize::from(2 * pairs < count)) as u16);
            for j in targets {
                for c in 0..self.channels {
                    let left = (j - stride) * self.channels + c;
                    let right = j * self.channels + c;
                    used[left] = true;
                    used[right] = true;
                    data.write_u8(0);
                    for _ in 0..2 {
                        data.write_u16(0x8002);
                        data.write_u16(left as u16);
                        data.write_u16(right as u16);
                    }
                    let offset = if stage == 0 && j == 1 {
                        if shifts.is_some_and(|values| values[c] != base) {
                            3
                        } else {
                            1
                        }
                    } else if self.reversible {
                        0
                    } else {
                        3
                    };
                    data.write_bytes(&[u8::from(self.reversible), offset, 2]);
                }
            }
            if 2 * pairs < count {
                // Identity for the remaining components: reversible
                // dependency with no predictors, or irreversible identity.
                data.write_u8(u8::from(!self.reversible));
                for _ in 0..2 {
                    data.write_u16(0x8000 | (count - 2 * pairs) as u16);
                    for (index, &taken) in used.iter().enumerate() {
                        if !taken {
                            data.write_u16(index as u16);
                        }
                    }
                }
                data.write_bytes(&[u8::from(self.reversible), 0, 0]);
            }
            write_segments(header, 0xff75, stage as u16 + 1, &data.into_bytes());
        }
    }

    pub fn write_definition(
        &self,
        header: &mut super::ByteWriter,
        transform: &ComponentTransform,
        tile: Option<u16>,
    ) {
        if self.tree_prediction(transform) {
            self.write_prefix(header, tile);
            return;
        }
        if tile.is_some() && self.frames > 256 {
            // Override any multi-stage prediction inherited from the main header.
            header.write_bytes(&[0xff, 0x77, 0, 4, 1, 1]);
        }
        if let Some(custom) = self.kernels.get(&tile) {
            header.write_bytes(&custom.marker);
        }
        let Self {
            channels,
            frames,
            coded_frames,
            bits,
            signed,
            reversible,
            ..
        } = *self;
        let prediction = matches!(transform, ComponentTransform::PreviousFrame);
        let kind = kind(transform);
        let mut collections = super::ByteWriter::new();
        collections.write_u16(channels as u16);
        // Irreversible dependency defaults to an offset of one, so signal
        // explicit zero offsets even for signed samples.
        // A reversible 38-bit transform can use either of two adjacent
        // offsets per channel. Index 2 is reserved for the transform array.
        let local = tile
            .and_then(|t| self.offsets.get(&t))
            .or_else(|| self.offsets.get(&0));
        let base = if signed { 0 } else { 1i64 << (bits - 1) };
        let offset = |c: usize| local.map_or(base, |values| values[c]);
        let offset_id = |c| {
            if offset(c) == 0 && (kind != 0 || reversible) {
                0
            } else if offset(c) == offset(0) {
                1
            } else {
                3
            }
        };
        for c in 0..channels {
            collections.write_u8(kind);
            for n in [coded_frames, frames] {
                let wide = n * channels > 256;
                collections.write_u16(n as u16 | if wide { 0x8000 } else { 0 });
                for index in (c..n * channels).step_by(channels) {
                    if wide {
                        collections.write_u16(index as u16);
                    } else {
                        collections.write_u8(index as u8);
                    }
                }
            }
            if kind != 3 {
                collections.write_bytes(&[
                    u8::from(reversible),
                    offset_id(c),
                    if kind == 1 || frames > 1 { 2 } else { 0 },
                ]);
            } else if let ComponentTransform::CustomWavelet { levels, origin, .. } = transform {
                collections.write_bytes(&[*levels, offset_id(c), COMPONENT_KERNEL]);
                collections.write_u32(*origin);
            } else {
                let (levels, origin) = match transform {
                    ComponentTransform::MultilevelWavelet { levels, origin } => (*levels, *origin),
                    _ => (1, 0),
                };
                collections.write_bytes(&[levels, offset_id(c), u8::from(reversible)]);
                collections.write_u32(origin);
            }
        }
        write_segments(header, 0xff75, 1, &collections.into_bytes());
        match transform {
            ComponentTransform::PreviousFrame if frames > 1 => {
                write_prediction(header, frames, reversible)
            }
            ComponentTransform::ReversibleMatrix(a)
            | ComponentTransform::ReversibleDependency(a) => {
                let data: Vec<_> = a.iter().flat_map(|v| v.to_be_bytes()).collect();
                write_array(header, 0x0400 | (u16::from(kind) << 8), &data);
            }
            ComponentTransform::IrreversibleMatrix { synthesis: a, .. }
            | ComponentTransform::IrreversibleDependency(a) => {
                let data: Vec<_> = a.iter().flat_map(|v| v.to_be_bytes()).collect();
                write_array(header, 0x0c00 | (u16::from(kind) << 8), &data);
            }
            _ => {}
        }
        for id in [1, 3] {
            let Some(c) = (0..channels).find(|&c| offset_id(c) == id) else {
                continue;
            };
            let offset = offset(c);
            let wide = bits >= 32;
            let field = (if wide { 0x0e00 } else { 0x0600 }) | u16::from(id);
            let mut data = super::ByteWriter::new();
            for frame in 0..frames {
                let offset = if prediction && frame != 0 { 0 } else { offset };
                if wide {
                    data.write_bytes(&(offset as f64).to_be_bytes());
                } else {
                    data.write_u32(offset as u32);
                }
            }
            write_segments(header, 0xff74, field, &data.into_bytes());
        }
    }
}

// Assemble the transformed tiles before writing SIZ. The largest coefficient
// across all selected transforms determines the shared coded precision.
#[cfg(any(feature = "encode", test))]
fn place_tile<T: Copy>(output: &mut [T], input: &[T], bounds: Rect, tile: Rect) {
    let width = bounds.width() as usize;
    let x = (tile.x0 - bounds.x0) as usize;
    for (y, row) in input.chunks_exact(tile.width() as usize).enumerate() {
        let start = ((tile.y0 - bounds.y0) as usize + y) * width + x;
        output[start..start + row.len()].copy_from_slice(row);
    }
}

#[cfg(any(feature = "encode", test))]
fn adjust_wavelet_offsets(
    coded: &mut [Plane<i64>],
    transform: &ComponentTransform,
    options: &super::Jpeg2kOptions,
    offsets: &mut [i64],
) -> Result<(), CodecError> {
    let channels = offsets.len();
    let frames = coded.len() / channels;
    // A uniform integer shift passes through the reversible 5/3
    // transform only in its lowest band. Adjust that band after
    // analysis so detail coefficients and already valid tiles stay intact.
    let low = match transform {
        ComponentTransform::Wavelet => frames.div_ceil(2),
        ComponentTransform::MultilevelWavelet { levels, origin } => {
            let (n, phase) = wavelet_levels(*origin, frames, *levels)?[0];
            (n + 1 - phase) / 2
        }
        _ => 0,
    };
    if frames > 1 && low > 0 {
        for (c, value) in offsets.iter_mut().enumerate() {
            let band = &mut coded[c..low * channels];
            let mut needs_shift = false;
            let mut fits = true;
            for (i, plane) in band.iter().step_by(channels).enumerate() {
                let Plane::Integer(samples) = plane else {
                    return Err(invalid());
                };
                let levels = options
                    .component_style(c + i * channels)
                    .map_or(options.num_decomp_levels, |style| style.num_decomp_levels);
                needs_shift |= levels == 0 && samples.contains(&-(1i64 << 37));
                fits &= !samples.contains(&((1i64 << 37) - 1));
            }
            if needs_shift && fits {
                *value -= 1;
                for plane in band.iter_mut().step_by(channels) {
                    let Plane::Integer(samples) = plane else {
                        return Err(invalid());
                    };
                    for sample in samples {
                        *sample += 1;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Encode 1–16384 frame-major planes with `options.part2_transform`.
/// Each frame contains `channels` adjacent planes. Supply actual sample
/// values using the precision and signedness specified in `options`.
/// Scalar quantization uses floating-point coefficients, including above 32 bits.
/// At 38 bits the final reversible subband coefficients must fit 37 magnitude planes.
#[cfg(any(feature = "encode", test))]
pub fn encode_component_planes(
    planes: Vec<Vec<i64>>,
    width: u32,
    height: u32,
    channels: usize,
    options: &super::Jpeg2kOptions,
    out: &mut dyn std::io::Write,
) -> Result<(), CodecError> {
    options.validate()?;
    let count = planes.len();
    let bits = options.precision;
    let area = u64::from(width) * u64::from(height);
    if !(1..=16384).contains(&count)
        || channels == 0
        || count % channels != 0
        || !(1..=38).contains(&bits)
        || area == 0
        || area > super::MAX_IMAGE_AREA / count as u64
        || options.multi_component_transform
    {
        return Err(invalid());
    }
    let frames = count / channels;
    let reversible = !options.quantization.is_lossy();
    let transform = &options.part2_transform;
    let n = coded_frames(transform, frames, reversible)?;
    let coded_count = n * channels;
    if coded_count > 16384
        || area > super::MAX_IMAGE_AREA / coded_count as u64
        || options
            .component_styles()
            .skip(coded_count)
            .any(Option::is_some)
    {
        return Err(invalid());
    }
    if planes.iter().any(|p| p.len() != area as usize) {
        return Err(invalid());
    }
    let mut kernels = BTreeMap::new();
    let mut capabilities = 0;
    for (tile, selected) in std::iter::once((None, transform)).chain(
        options
            .part2_tile_transforms
            .iter()
            .map(|(&t, v)| (Some(t), v)),
    ) {
        if let ComponentTransform::CustomWavelet {
            kernel,
            levels,
            origin,
        } = selected
        {
            let levels = wavelet_levels(*origin, frames, *levels)?;
            let mut marker = super::ByteWriter::default();
            let compiled = kernel.write_atk(
                COMPONENT_KERNEL,
                options.wavelet_parameter_format,
                &mut marker,
            )?;
            capabilities |= kernel.capability();
            kernels.insert(
                tile,
                ComponentKernel {
                    kernel: compiled,
                    marker: marker.into_bytes(),
                    levels,
                },
            );
        }
    }
    let offset = if options.signed {
        0
    } else {
        1i64 << (bits - 1)
    };
    let wide = reversible && bits == 38;
    let mut encoding = Encoding {
        capabilities,
        kernels,
        points: super::nlt::Encoding::new(options, count, |_| (bits, options.signed))?,
        channels,
        frames,
        coded_frames: n,
        bits,
        offsets: BTreeMap::new(),
        signed: options.signed,
        reversible,
    };
    // At 38 bits there is no spare sign/magnitude headroom. Check the
    // actual component transform before applying any spatial decomposition.
    let mut precision = (bits + 1).min(38);
    let mut offsets = vec![offset; channels];
    let mut analyze_tile = |tile, mut input: Vec<Vec<i64>>| {
        for (c, plane) in input.iter_mut().enumerate() {
            encoding.points.apply(tile, c as u16, plane, false)?;
        }
        let (key, selected) = match options.part2_tile_transforms.get(&tile) {
            Some(local) => (Some(tile), local),
            None => (None, transform),
        };
        if wide {
            offsets.fill(offset);
            // Only the first frame is centered for previous-frame prediction.
            // Keep the ordinary center when both endpoints occur: spatial
            // lifting may still bring the negative endpoint into range.
            if frames == 1 || matches!(selected, ComponentTransform::PreviousFrame) {
                let minimum = offset - (1 << 37);
                let maximum = offset + (1 << 37) - 1;
                for (value, samples) in offsets.iter_mut().zip(&input) {
                    if samples.contains(&minimum) && !samples.contains(&maximum) {
                        *value -= 1;
                    }
                }
            }
        }
        let mut coded = analyze(
            input,
            channels,
            selected,
            options,
            &mut precision,
            encoding.kernels.get(&key),
            &offsets,
        )?;
        if wide {
            adjust_wavelet_offsets(&mut coded, selected, options, &mut offsets)?;
            if encoding.offsets.get(&0) != Some(&offsets) {
                encoding.offsets.insert(tile, offsets.clone());
            }
            for (index, plane) in coded.iter().enumerate() {
                let Plane::Integer(samples) = plane else {
                    return Err(invalid());
                };
                // A signed sample may be -2^37 before spatial lifting. Only
                // the resulting subbands must fit 37 magnitude planes (gather).
                let levels = options
                    .component_style(index)
                    .map_or(options.num_decomp_levels, |style| style.num_decomp_levels);
                let min = -(1i64 << 37) + i64::from(levels == 0);
                if samples.iter().any(|&v| !(min..1 << 37).contains(&v)) {
                    return Err(CodecError::CoefficientOverflow);
                }
            }
        }
        Ok(coded)
    };
    let planes = if !(wide && (options.tile_width != 0 || options.tile_height != 0))
        && options.part2_tile_transforms.is_empty()
        && options.tile_point_transforms.is_empty()
    {
        analyze_tile(0, planes)?
    } else {
        let siz = super::encoding_siz(width, height, Vec::new(), options)?;
        let grid = super::tile_grid(&siz)?;
        let bounds = Rect {
            x0: siz.x_osiz,
            y0: siz.y_osiz,
            x1: siz.x_siz,
            y1: siz.y_siz,
        };
        for (&index, local) in &options.part2_tile_transforms {
            if usize::from(index) >= grid.len() || coded_frames(local, frames, reversible)? != n {
                return Err(CodecError::InvalidData(
                    "invalid Part 2 tile index or coded plane count".into(),
                ));
            }
        }
        let mut result: Vec<_> = (0..coded_count)
            .map(|_| {
                if reversible {
                    Plane::Integer(vec![0; area as usize])
                } else {
                    Plane::Float(vec![0.; area as usize])
                }
            })
            .collect();
        for (index, tile) in grid.into_iter().enumerate() {
            let input = planes
                .iter()
                .map(|p| super::crop_plane(p, bounds, tile))
                .collect();
            let output = analyze_tile(index as u16, input)?;
            for (dst, src) in result.iter_mut().zip(output) {
                match (dst, src) {
                    (Plane::Integer(d), Plane::Integer(s)) => place_tile(d, &s, bounds, tile),
                    (Plane::Float(d), Plane::Float(s)) => place_tile(d, &s, bounds, tile),
                    (Plane::Float(d), Plane::Integer(s)) => {
                        let values: Vec<_> = s.into_iter().map(|v| v as f32).collect();
                        place_tile(d, &values, bounds, tile);
                    }
                    _ => return Err(invalid()),
                }
            }
        }
        result
    };
    if precision > 38 {
        return Err(CodecError::Unsupported(
            "Part 2 coefficients exceed transform headroom".into(),
        ));
    }
    let mut coded = options.clone();
    coded.precision = precision;
    coded.signed = true;
    let info = ComponentInfo {
        precision: coded.precision,
        signed: true,
        x_rsiz: 1,
        y_rsiz: 1,
    };
    super::encode_planes(
        planes,
        vec![info; coded_count],
        width,
        height,
        &coded,
        Some(&encoding),
        out,
    )
}
