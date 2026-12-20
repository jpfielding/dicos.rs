//! T.87 scan traversal. Both directions predict from reconstructed samples.
#[cfg(feature = "encode")]
use crate::bitstream::BitWriter;
use crate::{
    bitstream::BitReader,
    context::ContextModel,
    predictor::{clamp, predict_med},
    run_mode::*,
    CodecError, Plane,
};
#[cfg(feature = "encode")]
use std::io::Write;

pub(crate) enum Scan<'a, 'b> {
    #[cfg(feature = "encode")]
    Encode(&'a mut BitWriter<&'b mut dyn Write>, &'a [u16], u8),
    Decode(&'a mut BitReader<'b>, crate::decode::ScanOutput<'a>),
}

/// Capture all strips, including those decoded before a later LSE 13.
pub(crate) struct ScanBounds {
    pub near: u8,
    pub max_val: i32,
}

impl ScanBounds {
    pub fn new(ctx: &ContextModel) -> Result<Self, CodecError> {
        Ok(Self {
            near: ctx.effective_near()?,
            max_val: ctx.max_val,
        })
    }

    pub fn include(&mut self, ctx: &ContextModel) -> Result<(), CodecError> {
        self.near = self.near.max(ctx.effective_near()?);
        self.max_val = self.max_val.max(ctx.max_val);
        Ok(())
    }
}

/// T.870 D.1.2. Resolve MAXVAL before checking either new bound. A preset
/// following LSE 6 can override the default thresholds after the reset.
pub(crate) fn apply_near_change(
    ctx: &mut ContextModel,
    bounds: (u8, u8),
    preset: Option<(crate::PresetParameters, u16)>,
) -> Result<(), CodecError> {
    let Some((params, t4)) = preset else {
        return ctx.reset_stats(Some(bounds));
    };
    let near = i32::from(bounds.0);
    ctx.max_val = params.validate(ctx.precision, near)?;
    if t4 != 0 && !(near + 1..=ctx.max_val).contains(&i32::from(t4)) {
        return Err(CodecError::InvalidData("invalid JPEG-LS T4".into()));
    }
    ctx.reset = params.reset_interval();
    ctx.reset_stats(Some(bounds))?;
    ctx.t4 = t4;
    for (field, value) in [&mut ctx.t1, &mut ctx.t2, &mut ctx.t3]
        .into_iter()
        .zip(params.thresholds)
    {
        if value != 0 {
            *field = i32::from(value);
        }
    }
    Ok(())
}

struct Line {
    prev: Vec<i32>,
    cur: Vec<i32>,
    offset: usize,
    end: usize,
    rows_per_mcu: usize,
    run_index: usize,
}
impl Line {
    #[cfg(feature = "encode")]
    fn source(&self, x: usize) -> usize {
        self.offset.min(self.end - (self.cur.len() - 2)) + x
    }
    fn gradients(&self, x: usize) -> [i32; 3] {
        [
            self.prev[x + 2] - self.prev[x + 1],
            self.prev[x + 1] - self.prev[x],
            self.prev[x] - self.cur[x],
        ]
    }
}

impl Scan<'_, '_> {
    pub fn process(
        &mut self,
        planes: &[Plane],
        mut ctx: ContextModel,
        ilv: u8,
        restart_rows: usize,
        mut metadata: Option<&mut crate::ScanExtensions>,
    ) -> Result<ScanBounds, CodecError> {
        match self {
            Self::Decode(br, _) => br.extended_golomb = ctx.extended_golomb,
            #[cfg(feature = "encode")]
            Self::Encode(bw, ..) => bw.extended_golomb = ctx.extended_golomb,
        }
        // T.87 B.4: only line interleave groups Vi lines per component.
        let rows_per_mcu = |p: &Plane| {
            if ilv == 1 {
                usize::from(p.sampling.1)
            } else {
                1
            }
        };
        let mcus = planes[0].height.div_ceil(rows_per_mcu(&planes[0]));
        let mut lines: Vec<_> = planes
            .iter()
            .map(|p| Line {
                prev: vec![0; p.width + 2],
                cur: vec![0; p.width + 2],
                offset: p.offset,
                end: p.end(),
                rows_per_mcu: rows_per_mcu(p),
                run_index: 0,
            })
            .collect();
        let group = if ilv == 2 { planes.len() } else { 1 };
        let mut fixed = ctx.fixed_start;
        let mut start = 0;
        #[cfg(feature = "encode")]
        let mut range = 0;
        let mut near_start = 0;
        #[cfg(feature = "encode")]
        let mut change_index = 0;
        let mut limits = ScanBounds::new(&ctx)?;
        for y in 0..=mcus {
            if ctx.extended {
                let change = match self {
                    #[cfg(feature = "encode")]
                    Self::Encode(bw, ..) => {
                        if let Some(c) = ctx
                            .near_changes
                            .get(change_index)
                            .filter(|c| c.row as usize == y)
                        {
                            bw.flush()?;
                            bw.write_bytes(&[0xff, 0xf8, 0, 9, 6, c.near, c.near_run])?;
                            bw.write_bytes(&((y - near_start) as u32).to_be_bytes())?;
                            change_index += 1;
                            Some((c.near, c.near_run))
                        } else {
                            None
                        }
                    }
                    Self::Decode(br, _) => br.near_marker(y - near_start)?,
                };
                if let Some(bounds) = change {
                    if y == mcus {
                        return Err(CodecError::InvalidData(
                            "NEAR change past end of scan".into(),
                        ));
                    }
                    let preset = match self {
                        Self::Decode(br, _) => br.near_presets()?,
                        #[cfg(feature = "encode")]
                        Self::Encode(bw, ..) => {
                            let preset = ctx.near_changes[change_index - 1].presets;
                            if let Some((params, t4)) = preset {
                                bw.write_bytes(&crate::encode::preset_marker(params, t4))?;
                            }
                            preset
                        }
                    };
                    apply_near_change(&mut ctx, bounds, preset)?;
                    if let Some(ext) = metadata.as_deref_mut() {
                        ext.near_changes.push(crate::NearChange {
                            row: y as u32,
                            near: bounds.0,
                            near_run: bounds.1,
                            presets: preset,
                        });
                    }
                    near_start = y;
                    limits.include(&ctx)?;
                    for row in &mut lines {
                        row.run_index = 0;
                    }
                }
                let marker = match self {
                    #[cfg(feature = "encode")]
                    Self::Encode(bw, ..) => {
                        let ranges = &ctx.fixed_length_rows;
                        if ranges.get(range).is_some_and(|r| y == r.end as usize) {
                            range += 1;
                        }
                        // After a MAXVAL reduction the previous row may no
                        // longer be a valid run predictor. Signal Annex E for
                        // this MCU row until the history is in range again.
                        let transition = change.is_some()
                            && (restart_rows == 0 || y % restart_rows != 0)
                            && lines.iter().any(|line| {
                                line.prev[1..line.prev.len() - 1]
                                    .iter()
                                    .any(|&v| v > ctx.max_val)
                            });
                        let next = transition
                            || ranges.get(range).is_some_and(|r| r.contains(&(y as u32)));
                        if next != fixed {
                            bw.flush()?;
                            bw.write_bytes(&[0xff, 0xf8, 0, 7, if fixed { 10 } else { 9 }])?;
                            bw.write_bytes(&((y - start) as u32).to_be_bytes())?;
                            Some(next)
                        } else {
                            None
                        }
                    }
                    Self::Decode(br, _) => br.fixed_marker(y - start)?,
                };
                if let Some(next) = marker {
                    if next == fixed || (next && y == mcus) {
                        return Err(CodecError::InvalidData(
                            "misplaced fixed-length marker".into(),
                        ));
                    }
                    if fixed {
                        if let Some(ext) = metadata.as_deref_mut() {
                            ext.fixed_length_rows.push(start as u32..y as u32);
                        }
                    }
                    fixed = next;
                    start = y;
                }
            }
            if y == mcus {
                break;
            }
            if restart_rows != 0 && y > 0 && y % restart_rows == 0 {
                let marker = 0xffd0 + ((y / restart_rows - 1) % 8) as u16;
                match self {
                    #[cfg(feature = "encode")]
                    Self::Encode(bw, ..) => {
                        bw.flush()?;
                        bw.write_u16be(marker)?;
                    }
                    Self::Decode(br, _) => br.restart(marker)?,
                }
                ctx.reset_stats(None)?;
                for row in &mut lines {
                    row.prev.fill(0);
                    row.cur.fill(0);
                    row.run_index = 0;
                }
            }
            for rows in lines.chunks_mut(group) {
                let width = rows[0].cur.len() - 2;
                for _ in 0..rows[0].rows_per_mcu {
                    for row in &mut *rows {
                        row.cur[0] = row.prev[1];
                        row.prev[width + 1] = row.prev[width];
                    }
                    ctx.run_index = rows[0].run_index;
                    let mut x = 0;
                    while x < width {
                        if fixed {
                            let step = 2 * ctx.near + 1;
                            let limit = ((ctx.max_val + ctx.near) / step) as u32;
                            let bits = (u32::BITS - limit.leading_zeros()) as i32;
                            for row in &mut *rows {
                                let value = match self {
                                    #[cfg(feature = "encode")]
                                    Self::Encode(bw, src, pt) => {
                                        let q = (i32::from(src[row.source(x)] >> *pt) + ctx.near)
                                            / step;
                                        bw.write_bits(q as u32, bits)?;
                                        q
                                    }
                                    Self::Decode(br, _) => {
                                        let q = br.read_bits(bits)?;
                                        if q > limit {
                                            return Err(CodecError::InvalidData(
                                                "invalid fixed-length sample".into(),
                                            ));
                                        }
                                        q as i32
                                    }
                                };
                                row.cur[x + 1] = (value * step).min(ctx.max_val);
                            }
                            x += 1;
                        } else if rows
                            .iter()
                            .all(|r| r.gradients(x).iter().all(|v| v.abs() <= ctx.near_run))
                        {
                            x = self.run(rows, &mut ctx, x, width)?;
                        } else {
                            for row in &mut *rows {
                                self.regular(row, &mut ctx, x)?;
                            }
                            x += 1;
                        }
                    }
                    rows[0].run_index = ctx.run_index;
                    for row in &mut *rows {
                        // Complete a partial final MCU by repeating the last
                        // source line. Decode the padding but never expose it.
                        if row.offset < row.end {
                            match self {
                                #[cfg(feature = "encode")]
                                Self::Encode(..) => (),
                                Self::Decode(_, output) => {
                                    output.write_row(row.offset, &row.cur[1..=width])
                                }
                            }
                            row.offset += width;
                        }
                        std::mem::swap(&mut row.prev, &mut row.cur);
                    }
                }
            }
        }
        if fixed {
            if let Some(ext) = metadata {
                ext.fixed_length_rows.push(start as u32..mcus as u32);
            }
        }
        Ok(limits)
    }

    fn regular(
        &mut self,
        row: &mut Line,
        ctx: &mut ContextModel,
        x: usize,
    ) -> Result<(), CodecError> {
        let [d1, d2, d3] = row.gradients(x);
        let (q, sign, near) = ctx.get_context_index(d1, d2, d3);
        let k = ctx.compute_k(q);
        let median = predict_med(row.cur[x], row.prev[x + 1], row.prev[x]);
        let mut px = clamp(median + sign * ctx.c[q], 0, ctx.max_val);
        if let Some(packing) = &ctx.packing {
            px = packing.correct(median, px);
        }
        let correction = if k == 0 && near == 0 && 2 * ctx.b[q] <= -ctx.n[q] {
            -1
        } else {
            0
        };
        let (err, mapped, packed) = match self {
            #[cfg(feature = "encode")]
            Self::Encode(bw, src, pt) => {
                let delta = (i32::from(src[row.source(x)] >> *pt) - px) * sign;
                let err = modulo_range(quantize(delta, near), ctx.range);
                let mapped = map_error(err, correction);
                let packed = ctx.packing.as_ref().map_or(mapped, |p| {
                    p.pack(
                        mapped,
                        crate::packing::max_symbol(ctx.range, ctx.extended_golomb),
                    )
                });
                bw.write_limited_golomb(k, packed, ctx.limit, ctx.qbpp)?;
                (err, mapped, packed)
            }
            Self::Decode(br, _) => {
                let packed = br.read_limited_golomb(k, ctx.limit, ctx.qbpp)?;
                let mapped = match &ctx.packing {
                    Some(p) => p.unpack(
                        packed,
                        crate::packing::max_symbol(ctx.range, ctx.extended_golomb),
                    )?,
                    None => packed,
                };
                let err = unmap_error(mapped, correction);
                check_errval(err, ctx.range)?;
                (err, mapped, packed)
            }
        };
        ctx.update_regular(q, err, packed, near);
        row.cur[x + 1] = fix_reconstructed(
            px + sign * err * (2 * near + 1),
            near,
            ctx.range,
            ctx.max_val,
        );
        if let Some(p) = &mut ctx.packing {
            p.record(row.cur[x + 1], mapped);
        }
        Ok(())
    }

    fn run(
        &mut self,
        rows: &mut [Line],
        ctx: &mut ContextModel,
        x: usize,
        width: usize,
    ) -> Result<usize, CodecError> {
        let len = match self {
            #[cfg(feature = "encode")]
            Self::Encode(bw, src, pt) => {
                let len = (x..width)
                    .take_while(|&i| {
                        rows.iter().all(|r| {
                            (i32::from(src[r.source(i)] >> *pt) - r.cur[x]).abs() <= ctx.near_run
                        })
                    })
                    .count();
                encode_run_pixels(bw, ctx, len, x + len == width)?;
                len
            }
            Self::Decode(br, _) => decode_run_pixels(br, ctx, width - x)?,
        };
        let end = x + len;
        let sample_interleaved = rows.len() > 1;
        for row in rows {
            let ra = row.cur[x];
            row.cur[x + 1..end + 1].fill(ra);
            if end < width {
                // T.870 D.3.2. The only other binary value is implicit.
                if ctx.extended_golomb && ctx.run_qbpp == 1 && !sample_interleaved {
                    row.cur[end + 1] = ctx.max_val - ra;
                    continue;
                }
                let rb = row.prev[end + 1];
                row.cur[end + 1] = match self {
                    #[cfg(feature = "encode")]
                    Self::Encode(bw, src, pt) => encode_run_interruption(
                        bw,
                        ctx,
                        i32::from(src[row.source(end)] >> *pt),
                        ra,
                        rb,
                        sample_interleaved,
                    )?,
                    Self::Decode(br, _) => {
                        decode_run_interruption(br, ctx, ra, rb, sample_interleaved)?
                    }
                };
            }
        }
        if end == width {
            return Ok(end);
        }
        ctx.decrement_run_index();
        Ok(end + 1)
    }
}
