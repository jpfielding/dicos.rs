//! JPEG-LS Part 2 Annexes A and C. The arithmetic process has no run mode.
use crate::{
    arithmetic::{Context, Decoder},
    context::ContextModel,
    predictor::predict_med,
    run_mode::*,
    CodecError, Plane,
};

#[cfg(feature = "encode")]
use crate::arithmetic::Encoder;
enum Stream<'a> {
    #[cfg(feature = "encode")]
    Write(Encoder, &'a [u16], u8),
    Read(Decoder<'a>, crate::decode::ScanOutput<'a>),
}
impl Stream<'_> {
    fn bit(&mut self, ctx: &mut Context, _value: bool) -> Result<bool, CodecError> {
        match self {
            #[cfg(feature = "encode")]
            Self::Write(coder, ..) => {
                coder.encode(ctx, _value)?;
                Ok(_value)
            }
            Self::Read(coder, ..) => coder.decode(ctx),
        }
    }
}

// Figures A.18 and A.19. A row owns the binary contexts of its subtrees
// up to the point where it merges with another activity class.
struct Tree {
    rows: Vec<Vec<Context>>,
    wide: bool,
    range: usize,
}
impl Tree {
    fn new(ctx: &ContextModel) -> Self {
        let wide = ctx.qbpp >= 10;
        let range = ctx.range as usize;
        let rows = (0..12usize)
            .map(|act| {
                let size = 1 << if wide { act.saturating_sub(1) } else { act / 2 };
                let groups = if act == 0 {
                    4
                } else if act == 11 {
                    range.div_ceil(size)
                } else if !wide && act % 2 == 0 {
                    6
                } else {
                    8
                };
                let mut row = vec![Context::new(4, 8); groups * size];
                for (g, nodes) in row.chunks_mut(size).enumerate() {
                    let remaining = range.saturating_sub(g * size);
                    nodes[0] = if remaining <= size {
                        Context::new(0, 1)
                    } else {
                        Context::new(2, 4)
                    };
                    for (i, node) in nodes.iter_mut().enumerate().skip(1) {
                        let level = 1 << i.ilog2();
                        let span = size / level;
                        if (i - level) * span + span / 2 >= remaining {
                            *node = Context::new(0, 1);
                        }
                    }
                }
                row
            })
            .collect();
        Self { rows, wide, range }
    }
    fn symbol(
        &mut self,
        stream: &mut Stream<'_>,
        mut act: usize,
        value: usize,
    ) -> Result<usize, CodecError> {
        let mut base = 0;
        loop {
            if base >= self.range {
                return Err(CodecError::InvalidData(
                    "arithmetic symbol exceeds range".into(),
                ));
            }
            while base >= self.rows[act].len() {
                act += if !self.wide && act % 2 == 1 { 2 } else { 1 };
            }
            let size = 1
                << if self.wide {
                    act.saturating_sub(1)
                } else {
                    act / 2
                };
            let nodes = &mut self.rows[act][base..base + size];
            if stream.bit(&mut nodes[0], value >= base + size)? {
                base += size;
                continue;
            }
            let mut i = 1;
            while i < size {
                let mask = size >> (i.ilog2() + 1);
                i = i * 2 + usize::from(stream.bit(&mut nodes[i], value & mask != 0)?);
            }
            return Ok(base + i - size);
        }
    }
}

#[derive(Clone, Copy)]
struct Stats {
    a: i64,
    b: i64,
    c: i32,
    n: i64,
}
impl Stats {
    fn activity(&self, wide: bool) -> usize {
        let threshold = self.a + self.n / 2;
        let mut k = 0;
        while self.n << k < threshold {
            k += 1;
        }
        // Follow the Annex I reference streams for the even/odd class
        // choice and the narrow-tree overflow class (T8A and T8AEP).
        if !wide && k > 5 {
            10
        } else if wide {
            (k + 1).min(11)
        } else if k == 0 {
            1
        } else {
            (2 * k + usize::from(5 * (self.n << k) > 7 * threshold)).min(11)
        }
    }
    fn update(&mut self, err: i32, near: i32, reset: i32) {
        let scaled = i64::from(err * (2 * near + 1));
        self.b += if self.b > 0 { -scaled } else { scaled };
        self.a += i64::from(err.abs() - i32::from(err < 0));
        if self.n == i64::from(reset) {
            self.a >>= 1;
            self.b >>= 1;
            self.n >>= 1;
        }
        self.n += 1;
        if 2 * self.b <= -self.n {
            self.b += self.n;
            self.c = (self.c - 1).max(-128);
            if 2 * self.b <= -self.n {
                self.b = 1 - (self.n >> 1);
            }
        } else if 2 * self.b > self.n {
            self.b -= self.n;
            self.c = (self.c + 1).min(127);
            self.b = self.b.min(self.n >> 1);
        }
    }
}

struct Model<'a> {
    ctx: &'a ContextModel,
    tree: Tree,
    stats: Vec<Stats>,
    flags: std::collections::BTreeSet<i32>,
    t4: i32,
}
impl<'a> Model<'a> {
    fn new(ctx: &'a ContextModel) -> Self {
        let max = ctx.max_val;
        // T8AVQ uses the unadjusted fourth threshold at eight bits.
        let t4 = if ctx.t4 != 0 {
            i32::from(ctx.t4)
        } else if max >= 128 {
            (max.min(4095) + 128) / 256 + 4
        } else {
            (5 / (256 / (max + 1)) + 3 * ctx.near).max(4)
        };
        let flags = std::collections::BTreeSet::from([0]);
        Self {
            ctx,
            tree: Tree::new(ctx),
            flags,
            t4: if t4 > max { ctx.near + 1 } else { t4 },
            stats: vec![
                Stats {
                    a: i64::from(((ctx.range + 32) / 64).max(2)),
                    b: 0,
                    c: 0,
                    n: 1
                };
                1093
            ],
        }
    }
    fn sample(
        &mut self,
        stream: &mut Stream<'_>,
        _position: usize,
        [a, b, c, d, e]: [i32; 5],
    ) -> Result<i32, CodecError> {
        let ctx = self.ctx;
        let (q, sign, near) = ctx.get_context_index(d - b, b - c, c - a);
        let fourth = if a - e <= -self.t4 {
            -1
        } else if a - e >= self.t4 {
            1
        } else {
            0
        };
        let flat = q == 0;
        let index = if flat {
            0
        } else {
            (3 * q as i32 - 1 + sign * fourth) as usize
        };
        let stats = &mut self.stats[index];
        let median = predict_med(a, b, c);
        let mut px = (median + sign * stats.c).clamp(0, ctx.max_val);
        if !flat && ctx.extended_prediction {
            px = if px < median {
                self.flags
                    .range(px..)
                    .next()
                    .copied()
                    .unwrap_or(ctx.max_val)
            } else {
                self.flags.range(..=px).next_back().copied().unwrap_or(0)
            };
        }
        let direction = if stats.b > 0 { -sign } else { sign };
        let mapped = match stream {
            #[cfg(feature = "encode")]
            Stream::Write(_, src, pt) => {
                let delta = (i32::from(src[_position] >> *pt) - px) * direction;
                map_error(modulo_range(quantize(delta, near), ctx.range), 0) as usize
            }
            Stream::Read(..) => 0,
        };
        let act = if flat {
            0
        } else {
            stats.activity(self.tree.wide)
        };
        let err = unmap_error(self.tree.symbol(stream, act, mapped)? as u32, 0);
        check_errval(err, ctx.range)?;
        let rx = fix_reconstructed(
            px + direction * err * (2 * near + 1),
            near,
            ctx.range,
            ctx.max_val,
        );
        if !flat {
            stats.update(err, near, ctx.reset);
        }
        if ctx.extended_prediction {
            self.flags.insert(rx);
        }
        Ok(rx)
    }
}

struct Line {
    previous: Vec<i32>,
    current: Vec<i32>,
    plane: Plane,
    y: usize,
}
impl Line {
    fn start(&mut self) {
        let w = self.plane.width;
        self.previous[w + 1] = self.previous[w];
        self.current[0] = self.previous[1];
    }
    fn pixel(
        &mut self,
        x: usize,
        model: &mut Model<'_>,
        stream: &mut Stream<'_>,
    ) -> Result<(), CodecError> {
        let p = self.plane;
        let position = p.offset + self.y.min(p.height - 1) * p.width + x;
        let rx = model.sample(
            stream,
            position,
            [
                self.current[x],
                self.previous[x + 1],
                self.previous[x],
                self.previous[x + 2],
                self.current[x.saturating_sub(1)],
            ],
        )?;
        self.current[x + 1] = rx;
        Ok(())
    }
    fn end(&mut self, stream: &mut Stream<'_>) {
        let p = self.plane;
        if self.y < p.height {
            match stream {
                #[cfg(feature = "encode")]
                Stream::Write(..) => (),
                Stream::Read(_, dst) => {
                    dst.write_row(p.offset + self.y * p.width, &self.current[1..=p.width])
                }
            }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        self.y += 1;
    }
}

fn process(
    stream: &mut Stream<'_>,
    planes: &[Plane],
    mut ctx: ContextModel,
    ilv: u8,
    restart: usize,
    mut metadata: Option<&mut crate::ScanExtensions>,
) -> Result<crate::scan::ScanBounds, CodecError> {
    if ctx.t4 != 0 && !(ctx.near + 1..=ctx.max_val).contains(&i32::from(ctx.t4)) {
        return Err(CodecError::InvalidData(
            "invalid JPEG-LS arithmetic threshold".into(),
        ));
    }
    let mut bound = crate::scan::ScanBounds::new(&ctx)?;
    if ctx.fixed_start {
        return Err(CodecError::Unsupported(
            "arithmetic JPEG-LS fixed-length coding".into(),
        ));
    }

    let mut lines: Vec<_> = planes
        .iter()
        .map(|&plane| Line {
            previous: vec![0; plane.width + 2],
            current: vec![0; plane.width + 2],
            plane,
            y: 0,
        })
        .collect();
    let rows = |p: Plane| {
        if ilv == 1 {
            usize::from(p.sampling.1)
        } else {
            1
        }
    };
    let mut previous = 0;
    #[cfg(feature = "encode")]
    let mut changes = std::mem::take(&mut ctx.near_changes).into_iter().peekable();
    let mut model = Model::new(&ctx);
    for mcu in 0..planes[0].height.div_ceil(rows(planes[0])) {
        let count = mcu - previous;
        let change = match stream {
            #[cfg(feature = "encode")]
            Stream::Write(coder, ..) => changes.next_if(|c| c.row as usize == mcu).map(|c| {
                let mut marker = [0xff, 0xf8, 0, 9, 6, c.near, c.near_run, 0, 0, 0, 0];
                marker[7..].copy_from_slice(&(count as u32).to_be_bytes());
                if let Some((params, t4)) = c.presets {
                    let mut bytes = marker.to_vec();
                    bytes.extend(crate::encode::preset_marker(params, t4));
                    coder.restart(&bytes);
                } else {
                    coder.restart(&marker);
                }
                (c.near, c.presets)
            }),
            Stream::Read(coder, ..) => {
                if let Some(bytes) = coder.near_marker(count) {
                    let mut reader = crate::bitstream::BitReader::new(bytes);
                    let (near, near_run) = reader.near_marker(count)?.ok_or_else(|| {
                        CodecError::InvalidData("invalid arithmetic NEAR change".into())
                    })?;
                    let preset = reader.near_presets()?;
                    coder.resume(reader.pos())?;
                    // Arithmetic ignores NEARRUN, but preserve its wire value.
                    if let Some(ext) = metadata.as_deref_mut() {
                        ext.near_changes.push(crate::NearChange {
                            row: mcu as u32,
                            near,
                            near_run,
                            presets: preset,
                        });
                    }
                    Some((near, preset))
                } else {
                    None
                }
            }
        };
        if let Some((near, preset)) = change {
            crate::scan::apply_near_change(&mut ctx, (near, near), preset)?;
            bound.include(&ctx)?;
            previous = mcu;
            model = Model::new(&ctx);
        }
        if restart != 0 && mcu != 0 && mcu % restart == 0 {
            let marker = [0xff, 0xd0 + ((mcu / restart - 1) % 8) as u8];
            match stream {
                #[cfg(feature = "encode")]
                Stream::Write(coder, ..) => coder.restart(&marker),
                Stream::Read(coder, ..) => coder.restart(marker)?,
            }
            model = Model::new(&ctx);
            for line in &mut lines {
                line.previous.fill(0);
                line.current.fill(0);
            }
        }
        if ilv == 2 {
            for line in &mut lines {
                line.start();
            }
            for x in 0..planes[0].width {
                for line in &mut lines {
                    line.pixel(x, &mut model, stream)?;
                }
            }
            for line in &mut lines {
                line.end(stream);
            }
        } else {
            for line in &mut lines {
                for _ in 0..rows(line.plane) {
                    line.start();
                    for x in 0..line.plane.width {
                        line.pixel(x, &mut model, stream)?;
                    }
                    line.end(stream);
                }
            }
        }
    }
    Ok(bound)
}

#[cfg(feature = "encode")]
pub(crate) fn encode(
    src: &[u16],
    planes: &[Plane],
    ctx: ContextModel,
    ilv: u8,
    pt: u8,
    restart: usize,
) -> Result<Vec<u8>, CodecError> {
    let mut stream = Stream::Write(Encoder::new(), src, pt);
    process(&mut stream, planes, ctx, ilv, restart, None)?;
    let Stream::Write(coder, ..) = stream else {
        unreachable!()
    };
    Ok(coder.finish())
}
pub(crate) fn decode(
    data: &[u8],
    dst: crate::decode::ScanOutput<'_>,
    planes: &[Plane],
    ctx: ContextModel,
    ilv: u8,
    restart: usize,
    metadata: Option<&mut crate::ScanExtensions>,
) -> Result<(usize, crate::scan::ScanBounds), CodecError> {
    let mut stream = Stream::Read(Decoder::new(data)?, dst);
    let bound = process(&mut stream, planes, ctx, ilv, restart, metadata)?;
    match stream {
        #[cfg(feature = "encode")]
        Stream::Write(..) => unreachable!(),
        Stream::Read(coder, ..) => Ok((coder.consumed(), bound)),
    }
}
