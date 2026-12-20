//! T.81 Annex J DCT hierarchies, including interleaved and planar component scans.
pub(in crate::jpeg_extended) mod arithmetic;
mod coefficients;
pub use coefficients::{read_coefficients, read_coefficients_with_scan_limit, DctPlane};
pub(crate) use coefficients::{
    read_coefficients_impl, read_cropped_coefficients, read_skipped_coefficients,
    visit_sequential_blocks,
};
mod huffman;
#[cfg(feature = "jpeg-extended")]
use super::super::{backend, dct_options, encode_frame, read_samples, Color};
use super::super::{Process, PROCESSES};
#[cfg(feature = "jpeg-extended")]
use super::put;
use super::{invalid, next, Grid, Level, Result, Segment, Size};
use oxiarc_jpeg::tables::ZIGZAG_TO_NATURAL;
#[cfg(feature = "jpeg-extended")]
use oxiarc_jpeg::RestartInterval;

#[cfg(feature = "jpeg-extended")]
fn ordinary(p: &Process) -> Result<&'static Process> {
    PROCESSES
        .iter()
        .find(|q| q.sof == p.sof - 4 && q.spectral() == p.spectral())
        .ok_or_else(invalid)
}

pub(super) fn identify(data: &[u8]) -> Option<&'static Process> {
    let mut rest = data.strip_prefix(&[255, 216])?;
    let mut progressive = false;
    let mut refined = false;
    let mut arithmetic = None;
    let mut seen = false;
    let mut scanned = false;
    let mut final_correction = false;
    loop {
        let seg = next(&mut rest).ok()?;
        match seg.code {
            0xc0..=0xc2 | 0xc9 | 0xca | 0xc5 | 0xc6 | 0xcd | 0xce => {
                if (!seen && matches!(seg.code, 0xc5 | 0xc6 | 0xcd | 0xce)) || (seen && !scanned) {
                    return None;
                }
                final_correction = false;
                seen = true;
                scanned = false;
                if seg.code != 0xc0 {
                    let a = seg.code >= 0xc9;
                    if arithmetic.replace(a).is_some_and(|prev| prev != a) {
                        return None;
                    }
                }
                progressive |= matches!(seg.code, 0xc2 | 0xca | 0xc6 | 0xce);
            }
            0xc7 | 0xcf if scanned => {
                let a = seg.code == 0xcf;
                if arithmetic.replace(a).is_some_and(|prev| prev != a) {
                    return None;
                }
                final_correction = true;
                scanned = false;
            }
            0xda if seen => {
                if seg.body.len() < 6 || seg.body.len() != 4 + 2 * usize::from(seg.body[0]) {
                    return None;
                }
                scanned = true;
                refined |= !final_correction && *seg.body.last()? != 0;
            }
            0xd9 if scanned => break,
            0xdb | 0xc4 | 0xcc | 0xdd | 0xde | 0xdf | 0xe0..=0xef | 0xfe => (),
            _ => return None,
        }
    }
    let sof = 0xc5 + u8::from(progressive) + 8 * u8::from(arithmetic.unwrap_or(false));
    PROCESSES
        .iter()
        .find(|p| p.sof == sof && p.spectral() == (progressive && !refined))
}

#[cfg(feature = "jpeg-extended")]
pub(in crate::jpeg_extended) fn encode(
    p: &Process,
    pixels: &[u16],
    w: u16,
    h: u16,
    bits: u8,
    quality: u8,
    color: Option<Color>,
) -> Result<Vec<u8>> {
    let size = Size {
        w: w.into(),
        h: h.into(),
    };
    encode_levels(
        p,
        pixels,
        size,
        bits,
        quality,
        color,
        (&[size.expansion()], false, false),
    )
}

#[cfg(feature = "jpeg-extended")]
pub(super) fn encode_levels(
    p: &Process,
    pixels: &[u16],
    size: Size,
    bits: u8,
    quality: u8,
    color: Option<Color>,
    (expansions, correction, compact): (&[u8], bool, bool),
) -> Result<Vec<u8>> {
    let base = ordinary(p)?;
    let n = if color.is_some() { 3 } else { 1 };
    if size.w.div_ceil(8) * size.h.div_ceil(8) > (1 << 21) / n {
        return Err(invalid());
    }
    if let Some(mode) = color.filter(|c| *c != Color::Rgb) {
        return encode_ybr(p, pixels, size, bits, quality, mode);
    }
    if expansions.is_empty() {
        return encode_frame(
            base,
            pixels,
            size.w as u32,
            size.h as u32,
            bits,
            quality,
            color,
        );
    }
    let mut reduced = Level::pyramid(size, pixels, n, expansions, true);
    let coarse = reduced.pop().ok_or_else(invalid)?;
    let low = coarse.size;
    let first = encode_frame(
        base,
        &coarse.pixels,
        low.w as u32,
        low.h as u32,
        bits,
        quality,
        color,
    )?;
    let mut out = vec![255, 216];
    let mut rest = &first[2..];
    let mut dimensions = None;
    loop {
        let seg = next(&mut rest)?;
        if seg.code == 0xd9 {
            break;
        }
        if seg.code == base.sof {
            let mut dhp = seg.body.to_vec();
            dimensions = Some(out.len() + 5);
            for c in dhp[6..].chunks_exact_mut(3) {
                c[2] = 0;
            }
            put(&mut out, 0xde, &dhp);
        }
        put(&mut out, seg.code, seg.body);
        out.extend(seg.entropy);
    }
    let dimensions = dimensions.ok_or_else(invalid)?;
    let mut reference = Level {
        size: low,
        pixels: if correction && reduced.is_empty() {
            // Match the hierarchy IDCT rounding for the terminal residual.
            out.extend([255, 217]);
            let samples =
                super::decode(p, &out, low.w as u16, low.h as u16, 1, None)?.interleave()?;
            out.truncate(out.len() - 2);
            samples
        } else {
            read_samples(
                base,
                &first,
                low.w as u32,
                low.h as u32,
                n as u8,
                None,
                None,
            )?
        },
    };
    let targets = reduced
        .iter()
        .rev()
        .map(Level::samples)
        .chain([(size, pixels)]);
    for (level, (size, pixels)) in targets.enumerate() {
        let (w, h) = (size.w as u16, size.h as u16);
        out[dimensions..dimensions + 2].copy_from_slice(&h.to_be_bytes());
        out[dimensions + 2..dimensions + 4].copy_from_slice(&w.to_be_bytes());
        let exp = expansions[level];
        if correction && level == reduced.len() {
            append_correction(&mut out, p, &reference, pixels, size, exp)?;
            break;
        }
        // A restart at every MCU makes each DC predictor zero. Half-scale
        // residuals fit the original precision. Doubling the quantizers cancels
        // the scaling without a level shift in the differential IDCT.
        let midpoint = 1i32 << (bits - 1);
        let residual: Vec<_> = pixels
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let diff = i32::from(x) - i32::from(reference.predict(i, size, n, exp));
                (midpoint + diff / 2) as u16
            })
            .collect();
        let (input, mut opts) = dct_options(base, bits, quality, color);
        if compact {
            use oxiarc_jpeg::ScanSpec;
            // Keep successive DC approximation and send AC in one pass.
            opts.progressive_script = Some(vec![
                ScanSpec::dc(vec![0], 0, 1),
                ScanSpec::ac(0, 1, 63, 0, 0),
                ScanSpec::dc(vec![0], 1, 0),
            ]);
        }
        opts.restart_interval = RestartInterval::Mcus(1);
        let second = oxiarc_jpeg::encode_u16_to_vec_with_options(&residual, w, h, input, &opts)
            .map_err(backend(p.name))?;
        let mut rest = &second[2..];
        put(&mut out, 0xdf, &[exp]);
        loop {
            let seg = next(&mut rest)?;
            match seg.code {
                0xd9 => break,
                0xe0..=0xef | 0xfe => (),
                0xdb => quantizers(seg.body, |slot, table| {
                    let mut body = vec![slot as u8 | 16];
                    for q in table {
                        body.extend(q.checked_mul(2).ok_or_else(invalid)?.to_be_bytes());
                    }
                    put(&mut out, 0xdb, &body);
                    Ok(())
                })?,
                0xc0..=0xc2 | 0xc9 | 0xca => put(&mut out, p.sof, seg.body),
                _ => {
                    put(&mut out, seg.code, seg.body);
                    out.extend(seg.entropy);
                }
            }
        }
        if level < reduced.len() {
            // Predict from the quantized reconstruction, including the exact
            // differential IDCT rounding used by the decoder. Only the smaller
            // resolutions need decoding while building the hierarchy.
            out.extend([255, 217]);
            reference = Level {
                size,
                pixels: super::decode(p, &out, w, h, n as u8, None)?.interleave()?,
            };
            out.truncate(out.len() - 2);
        }
    }
    out.extend([255, 217]);
    Ok(out)
}

// The component combiner supplies the final SOF and precision. As for
// predictive hierarchies, predictor 1 on these sums codes the residuals.
#[cfg(feature = "jpeg-extended")]
fn append_correction(
    out: &mut Vec<u8>,
    p: &Process,
    reference: &Level,
    pixels: &[u16],
    size: Size,
    exp: u8,
) -> Result<()> {
    let mut sums = Vec::with_capacity(pixels.len());
    for (i, &value) in pixels.iter().enumerate() {
        let diff = value.wrapping_sub(reference.predict(i, size, 1, exp));
        sums.push(super::predecessor(&sums, i, size.w, 1, 0).wrapping_add(diff));
    }
    let opts = oxiarc_jpeg::EncodeOptions {
        process: oxiarc_jpeg::EncodeProcess::Lossless {
            predictor: 1,
            point_transform: 0,
        },
        entropy: p.entropy(),
        precision: 16,
        jpeg_color_space: Some(oxiarc_jpeg::ColorSpace::Luma),
        ..Default::default()
    };
    let encoded = oxiarc_jpeg::encode_u16_to_vec_with_options(
        &sums,
        size.w as u16,
        size.h as u16,
        oxiarc_jpeg::InputColor::Luma,
        &opts,
    )
    .map_err(backend(p.name))?;
    put(out, 0xdf, &[exp]);
    put(out, 0xdd, &[0, 0]);
    let mut rest = &encoded[2..];
    loop {
        let seg = next(&mut rest)?;
        match seg.code {
            0xd9 => return Ok(()),
            0xc4 | 0xcc => put(out, seg.code, seg.body),
            0xda => {
                let mut sos = seg.body.to_vec();
                let ss = sos.len() - 3;
                sos[ss] = 0;
                put(out, 0xda, &sos);
                out.extend(seg.entropy);
            }
            _ => (),
        }
    }
}

// Separate scans let each component use the same predictor and restart
// rules as a grayscale hierarchy, even when an MCU spans several Y blocks.
#[cfg(feature = "jpeg-extended")]
fn encode_ybr(
    p: &Process,
    pixels: &[u16],
    size: Size,
    bits: u8,
    quality: u8,
    color: Color,
) -> Result<Vec<u8>> {
    let (sx, sy) = super::sampling(color)?;
    let mid = f64::from(1u16 << (bits - 1));
    let sample = |v: f64| v.round().clamp(0., 2. * mid - 1.) as u16;
    let mut y = vec![0; size.w * size.h];
    let mut cb = Vec::new();
    let mut cr = Vec::new();
    // Full-range BT.601 with a box filter and replicated edge samples.
    for row in (0..size.h).step_by(sy) {
        for col in (0..size.w).step_by(sx) {
            let mut blue = 0.;
            let mut red = 0.;
            for j in row..row + sy {
                for i in col..col + sx {
                    let k = j.min(size.h - 1) * size.w + i.min(size.w - 1);
                    let r = f64::from(pixels[3 * k]);
                    let g = f64::from(pixels[3 * k + 1]);
                    let b = f64::from(pixels[3 * k + 2]);
                    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                    y[k] = sample(luma);
                    blue += b - luma;
                    red += r - luma;
                }
            }
            cb.push(sample(mid + blue / (1.772 * (sx * sy) as f64)));
            cr.push(sample(mid + red / (1.402 * (sx * sy) as f64)));
        }
    }
    let plane = |data, sx, sy| {
        crate::GrayImage::from_data(size.w.div_ceil(sx) as u32, size.h.div_ceil(sy) as u32, data)
            .ok_or_else(invalid)
    };
    super::encode_hierarchical_ybr(
        [&plane(y, 1, 1)?, &plane(cb, sx, sy)?, &plane(cr, sx, sy)?],
        bits,
        quality,
        color,
        p.uid,
    )
}

pub(in crate::jpeg_extended) fn validate_dqt(data: &[u8]) -> Result<()> {
    quantizers(data, |_, _| Ok(()))
}

pub(in crate::jpeg_extended) fn quantizers(
    mut data: &[u8],
    mut visit: impl FnMut(usize, [u16; 64]) -> Result<()>,
) -> Result<()> {
    if data.is_empty() {
        return Err(invalid());
    }
    while let Some((&id, rest)) = data.split_first() {
        if id & 0xec != 0 {
            return Err(invalid());
        }
        let mut q = [0; 64];
        data = rest;
        for v in &mut q {
            *v = if id < 16 {
                let (&b, rest) = data.split_first().ok_or_else(invalid)?;
                data = rest;
                u16::from(b)
            } else {
                let pair = data.get(..2).ok_or_else(invalid)?;
                data = &data[2..];
                u16::from_be_bytes([pair[0], pair[1]])
            };
            if *v == 0 {
                return Err(invalid());
            }
        }
        visit(usize::from(id & 3), q)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Band {
    start: usize,
    end: usize,
    low: u8,
    refine: bool,
}
#[derive(Clone, Copy)]
struct Channel {
    index: usize,
    // DC predictors and arithmetic contexts are scan-local (at most four).
    slot: usize,
    dc: usize,
    ac: usize,
}
type Block = [i32; 64];
type Visitor<'v> = dyn FnMut(usize, usize, usize, &Block, &[u16; 64]) -> Result<()> + 'v;

#[derive(Default)]
struct Tables {
    quant: [Option<[u16; 64]>; 4],
    huff: huffman::Tables,
    dac: arithmetic::Conditioning,
    restart: usize,
}
impl Tables {
    fn update(&mut self, seg: Segment<'_>) -> Result<()> {
        match seg.code {
            0xdb => quantizers(seg.body, |i, q| {
                self.quant[i] = Some(q);
                Ok(())
            }),
            0xc4 => self.huff.define(seg.body),
            0xcc => self.dac.define(seg.body),
            0xdd => {
                self.restart = usize::from(u16::from_be_bytes(
                    seg.body.try_into().map_err(|_| invalid())?,
                ));
                Ok(())
            }
            0xe0..=0xef | 0xfe => Ok(()),
            _ => Err(invalid()),
        }
    }
}

// Native sample dimensions and block offset within one component.
struct Window {
    left: usize,
    top: usize,
    omitted: std::ops::Range<usize>,
    size: Size,
}

impl Window {
    fn index(&self, x: usize, y: usize) -> Option<usize> {
        let x = x.checked_sub(self.left)?;
        let mut y = y.checked_sub(self.top)?;
        if self.omitted.contains(&y) {
            return None;
        }
        if y >= self.omitted.end {
            y -= self.omitted.len();
        }
        let stride = self.size.w.div_ceil(8);
        (x < stride && y < self.size.h.div_ceil(8)).then_some(y * stride + x)
    }
}

struct Frame<'a> {
    header: &'a [u8],
    size: Size,
    progressive: bool,
    arithmetic: bool,
    differential: bool,
    grids: &'a [Grid],
    blocks: Vec<Vec<Block>>,
    approximation: Vec<[u8; 64]>,
    quant: Vec<[u16; 64]>,
}

impl Frame<'_> {
    fn scan(
        &mut self,
        seg: Segment<'_>,
        tables: &Tables,
        windows: Option<&[Window]>,
        significance: &mut [Vec<u64>],
        visitor: &mut Option<&mut Visitor<'_>>,
    ) -> Result<()> {
        let body = seg.body;
        let n = usize::from(self.header[5]);
        if body.len() < 6
            || body[0] > 4
            || usize::from(body[0]) > n
            || body.len() != 4 + 2 * usize::from(body[0])
        {
            return Err(invalid());
        }
        let (selectors, params) = body[1..].split_at(body.len() - 4);
        let high = params[2] >> 4;
        let band = Band {
            start: params[0].into(),
            end: params[1].into(),
            low: params[2] & 15,
            refine: high != 0,
        };
        if band.end > 63
            || band.start > band.end
            || band.low > 13
            || (high != 0 && high != band.low + 1)
            || if self.progressive {
                if band.start == 0 {
                    band.end != 0
                } else {
                    body[0] != 1
                }
            } else {
                params != [0, 63, 0]
            }
        {
            return Err(invalid());
        }
        let mut channels = Vec::new();
        for pair in selectors.chunks_exact(2) {
            let index = self.header[6..]
                .chunks_exact(3)
                .position(|v| v[0] == pair[0])
                .ok_or_else(invalid)?;
            if pair[1] & 0xcc != 0 {
                return Err(invalid());
            }
            channels.push(Channel {
                index,
                slot: channels.len(),
                dc: (pair[1] >> 4).into(),
                ac: (pair[1] & 3).into(),
            });
            if self.approximation[index][0] == 255 {
                if band.start != 0 {
                    return Err(invalid());
                }
                self.quant[index] =
                    tables.quant[usize::from(self.header[8 + 3 * index])].ok_or_else(invalid)?;
            }
            if visitor.is_some() {
                coefficients::natural(&mut self.quant[index]);
            }
            for prev in &mut self.approximation[index][band.start..=band.end] {
                if *prev != if high == 0 { 255 } else { high } {
                    return Err(invalid());
                }
                *prev = band.low;
            }
        }
        // A.2. An interleaved MCU contains Hi × Vi blocks per component.
        // Single-component scans omit the padding blocks at MCU edges.
        let interleaved = channels.len() > 1;
        let first = self.grids[channels[0].index];
        let cols = self.size.w.div_ceil(8 * first.max.w);
        let (width, height) = if interleaved {
            if channels
                .iter()
                .map(|c| {
                    let f = self.grids[c.index].factor;
                    f.w * f.h
                })
                .sum::<usize>()
                > 10
            {
                return Err(invalid());
            }
            (cols, self.size.h.div_ceil(8 * first.max.h))
        } else {
            (first.size.w.div_ceil(8), first.size.h.div_ceil(8))
        };
        let total = width * height;
        let interval = if tables.restart == 0 {
            total
        } else {
            tables.restart
        };
        let mut input = seg.entropy;
        for (r, start) in (0..total).step_by(interval).enumerate() {
            let mut end = 0;
            while end < input.len() {
                if input[end] != 255 {
                    end += 1;
                    continue;
                }
                if input.get(end + 1) == Some(&0) {
                    end += 2;
                    continue;
                }
                break;
            }
            let (bytes, mut rest) = input.split_at(end);
            if (r + 1) * interval < total {
                if rest.first() != Some(&255) {
                    return Err(invalid());
                }
                while rest.first() == Some(&255) {
                    rest = &rest[1..];
                }
                if rest.first() != Some(&(0xd0 + (r % 8) as u8)) {
                    return Err(invalid());
                }
                input = &rest[1..];
            } else if !rest.is_empty() {
                return Err(invalid());
            }
            let mut prev = [0i32; 4];
            let mut decoder = if self.arithmetic {
                Entropy::Arithmetic(arithmetic::Decoder::new(bytes, &tables.dac))
            } else {
                Entropy::Huffman(huffman::Decoder::new(bytes, &tables.huff))
            };
            for mcu in start..(start + interval).min(total) {
                for &c in &channels {
                    let grid = self.grids[c.index];
                    let stride = cols * grid.factor.w;
                    let (nx, ny) = if interleaved {
                        (grid.factor.w, grid.factor.h)
                    } else {
                        (1, 1)
                    };
                    for y in 0..ny {
                        for x in 0..nx {
                            let bx = mcu % width * nx + x;
                            let by = mcu / width * ny + y;
                            // Consume every block to preserve DC prediction and
                            // restart validation. Outside the crop, progressive AC
                            // refinement depends only on which values are nonzero.
                            let mut mask = None;
                            let mut discard;
                            let block = if visitor.is_some() {
                                discard = [0; 64];
                                &mut discard
                            } else if let Some(windows) = windows {
                                match windows[c.index].index(bx, by) {
                                    Some(pos) => &mut self.blocks[c.index][pos],
                                    None => {
                                        discard = [0; 64];
                                        if self.progressive && band.start != 0 {
                                            let bits = &mut significance[c.index][by * stride + bx];
                                            if band.refine {
                                                let mut active = *bits;
                                                while active != 0 {
                                                    discard[active.trailing_zeros() as usize] = 1;
                                                    active &= active - 1;
                                                }
                                            }
                                            mask = Some(bits);
                                        }
                                        &mut discard
                                    }
                                }
                            } else {
                                &mut self.blocks[c.index][by * stride + bx]
                            };
                            match &mut decoder {
                                Entropy::Arithmetic(d) => d.block(block, c, band)?,
                                Entropy::Huffman(d) => d.block(block, c, band)?,
                            }
                            if let Some(bits) = mask {
                                // At bit zero no later scan can refine this band.
                                if band.low != 0 {
                                    for (offset, &value) in
                                        block[band.start..=band.end].iter().enumerate()
                                    {
                                        if value != 0 {
                                            *bits |= 1 << (band.start + offset);
                                        }
                                    }
                                }
                            }
                            if band.start == 0 && !band.refine && !self.differential {
                                let dc = prev[c.slot].checked_add(block[0]).ok_or_else(invalid)?;
                                block[0] = dc;
                                prev[c.slot] = dc;
                            }
                            if let Some(visit) = visitor {
                                if bx * 8 < grid.size.w && by * 8 < grid.size.h {
                                    coefficients::natural(block);
                                    visit(c.index, bx, by, block, &self.quant[c.index])?;
                                }
                            }
                        }
                    }
                }
            }
            if let Entropy::Huffman(d) = decoder {
                d.finish()?;
            }
        }
        Ok(())
    }
}

// Rebuilt for each interval, potentially once per block. Keep both variants on the stack.
#[allow(clippy::large_enum_variant)]
enum Entropy<'a> {
    Huffman(huffman::Decoder<'a>),
    Arithmetic(arithmetic::Decoder<'a>),
}

// T.81 A.3.3. The two separable passes remain signed until reconstruction.
// Differential blocks have neither a midpoint bias nor a per-block clamp.
pub(in crate::jpeg_extended) fn idct<const ZIGZAG: bool>(
    block: &Block,
    quant: &[u16; 64],
) -> [i32; 64] {
    use std::sync::OnceLock;
    type Matrix = [[f64; 8]; 8];
    static COS: OnceLock<Matrix> = OnceLock::new();
    let cos = COS.get_or_init(|| {
        std::array::from_fn(|x| {
            std::array::from_fn(|u| {
                if u == 0 {
                    std::f64::consts::FRAC_1_SQRT_2 * 0.5
                } else {
                    0.5 * ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.0).cos()
                }
            })
        })
    });
    if block[1..].iter().all(|&c| c == 0) {
        return [((f64::from(block[0]) * f64::from(quant[0]) / 8.0 + 0.5).floor()) as i32; 64];
    }
    let mut temp = [[0.; 8]; 8];
    for (i, &v) in block.iter().enumerate().filter(|(_, v)| **v != 0) {
        let pos = if ZIGZAG { ZIGZAG_TO_NATURAL[i] } else { i };
        let coeff = f64::from(v) * f64::from(quant[i]);
        for (x, basis) in cos.iter().enumerate() {
            temp[pos / 8][x] += coeff * basis[pos % 8];
        }
    }
    std::array::from_fn(|i| {
        let y = i / 8;
        let x = i % 8;
        let sum: f64 = temp
            .iter()
            .zip(cos[y])
            .map(|(row, basis)| row[x] * basis)
            .sum();
        (sum + 0.5).floor() as i32
    })
}

impl Frame<'_> {
    fn render(self, reference: Option<&[Level]>, exp: u8) -> Result<Vec<Level>> {
        let n = self.grids.len();
        if self.approximation.iter().any(|a| a[0] == 255) {
            return Err(invalid());
        }
        let mid = 1i64 << (self.header[0] - 1);
        let mut planes = Vec::with_capacity(n);
        for (c, grid) in self.grids.iter().enumerate() {
            let size = grid.size;
            let stride = self.size.w.div_ceil(8 * grid.max.w) * grid.factor.w;
            let mut pixels = vec![0; size.w * size.h];
            for by in (0..size.h).step_by(8) {
                for bx in (0..size.w).step_by(8) {
                    let values =
                        idct::<true>(&self.blocks[c][by / 8 * stride + bx / 8], &self.quant[c]);
                    for y in 0..8.min(size.h - by) {
                        for x in 0..8.min(size.w - bx) {
                            let index = (by + y) * size.w + bx + x;
                            let bias = reference
                                .map_or(mid, |r| i64::from(r[c].predict(index, size, 1, exp)));
                            pixels[index] =
                                (bias + i64::from(values[y * 8 + x])).clamp(0, 2 * mid - 1) as u16;
                        }
                    }
                }
            }
            planes.push(Level { size, pixels });
        }
        Ok(planes)
    }
}

pub(super) struct Decoder {
    tables: Tables,
    scans: usize,
    max_scans: usize,
    remaining: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            tables: Tables::default(),
            scans: 0,
            max_scans: super::super::DEFAULT_COEFFICIENT_SCAN_LIMIT as usize,
            remaining: 1 << 23,
        }
    }
}

impl Decoder {
    pub(super) fn update(&mut self, seg: Segment<'_>) -> Result<()> {
        self.tables.update(seg)
    }

    pub(super) fn decode(
        &mut self,
        rest: &mut &[u8],
        seg: Segment<'_>,
        input: &super::FrameInput,
        predictive: &mut super::PredictiveTables,
    ) -> Result<Vec<Level>> {
        self.read_blocks(rest, seg, input, Some(predictive), None, None)?
            .render(input.reference.as_deref(), input.expansion)
    }

    fn read_blocks<'a>(
        &mut self,
        rest: &mut &[u8],
        seg: Segment<'a>,
        input: &'a super::FrameInput,
        mut predictive: Option<&mut super::PredictiveTables>,
        windows: Option<&[Window]>,
        mut visitor: Option<&mut Visitor<'_>>,
    ) -> Result<Frame<'a>> {
        let n = input.grids.len();
        let size = input.size;
        let progressive = matches!(seg.code, 0xc2 | 0xca | 0xc6 | 0xce);
        if (seg.code == 0xc0 && seg.body[0] != 8) || (n > 4 && progressive) {
            return Err(invalid());
        }
        let max = input.grids[0].max;
        let mcus = size.w.div_ceil(8 * max.w) * size.h.div_ceil(8 * max.h);
        let mut counts: Vec<_> = input
            .grids
            .iter()
            .map(|g| mcus * g.factor.w * g.factor.h)
            .collect();
        let count = counts
            .iter()
            .try_fold(0usize, |sum, &len| sum.checked_add(len))
            .ok_or_else(invalid)?;
        self.remaining = self.remaining.checked_sub(count).ok_or_else(invalid)?;
        if visitor.is_some() {
            if progressive || windows.is_some() || input.reference.is_some() {
                return Err(invalid());
            }
            counts.fill(0);
        } else if windows.is_none() && count > 1 << 21 {
            return Err(invalid());
        }
        let mut significance = Vec::new();
        if let Some(windows) = windows {
            // Charge one u64 significance mask per original progressive
            // block and one full coefficient block per retained position.
            let masks = if progressive {
                count * size_of::<u64>()
            } else {
                0
            };
            let mut budget = ((512 << 20) - masks) / size_of::<Block>();
            for window in windows {
                let retained = window.size.w.div_ceil(8) * window.size.h.div_ceil(8);
                budget = budget.checked_sub(retained).ok_or_else(invalid)?;
            }
            if progressive {
                significance = counts.iter().map(|&n| vec![0u64; n]).collect();
            }
            for (count, window) in counts.iter_mut().zip(windows) {
                *count = window.size.w.div_ceil(8) * window.size.h.div_ceil(8);
            }
        }
        let mut frame = Frame {
            header: seg.body,
            size,
            progressive,
            arithmetic: seg.code >= 0xc9,
            differential: input.reference.is_some(),
            grids: &input.grids,
            blocks: counts.into_iter().map(|len| vec![[0; 64]; len]).collect(),
            approximation: vec![[255; 64]; n],
            quant: vec![[0; 64]; n],
        };
        loop {
            let mut following = *rest;
            let scan = next(&mut following)?;
            match scan.code {
                0xda => {
                    self.scans += 1;
                    if self.scans > self.max_scans {
                        return Err(invalid());
                    }
                    frame.scan(scan, &self.tables, windows, &mut significance, &mut visitor)?;
                }
                0xdb | 0xc4 | 0xcc | 0xdd | 0xe0..=0xef | 0xfe => {
                    if matches!(scan.code, 0xc4 | 0xcc | 0xdd) {
                        if let Some(tables) = predictive.as_mut() {
                            tables.update(&scan)?;
                        }
                    }
                    self.update(scan)?;
                }
                _ => break,
            }
            *rest = following;
        }
        Ok(frame)
    }
}

// Some GEIIS MR thumbnails encode a 12-bit image one full IJG range
// table above zero. Only undo that offset when every block agrees.
// The caller has already validated the stream as monochrome SOF1.
pub(crate) fn geiis_range_recovery(data: &[u8]) -> Option<crate::GrayImage<u16>> {
    let mut rest = data.strip_prefix(&[255, 216])?;
    let mut tables = Tables::default();
    let mut header = None;
    let scan = loop {
        let seg = next(&mut rest).ok()?;
        match seg.code {
            0xc1 if header.is_none() => header = Some(seg.body),
            0xda => break seg,
            _ => tables.update(seg).ok()?,
        }
    };
    let header = header?;
    let size = Size::parse_header(header, 1, true).ok()?;
    if header[0] != 12 || header[7] != 0x11 || size.w * size.h > 1 << 20 {
        return None;
    }
    let count = size.w.div_ceil(8) * size.h.div_ceil(8);
    let mut frame = Frame {
        header,
        size,
        progressive: false,
        arithmetic: false,
        differential: false,
        grids: &Grid::from_header(header, size),
        blocks: vec![vec![[0; 64]; count]],
        approximation: vec![[255; 64]; 1],
        quant: vec![[0; 64]; 1],
    };
    frame.scan(scan, &tables, None, &mut [], &mut None).ok()?;
    // The dequantized DC coefficient represents eight times the block mean.
    for block in &mut frame.blocks[0] {
        let dc = i64::from(block[0]) * i64::from(frame.quant[0][0]) - 8 * (4 << 12);
        if !(-32768..32768).contains(&dc) {
            return None;
        }
        block[0] = dc as i32;
    }
    frame.quant[0][0] = 1;
    let pixels = frame.render(None, 0).ok()?.pop()?.pixels;
    crate::GrayImage::from_data(size.w as u32, size.h as u32, pixels)
}
