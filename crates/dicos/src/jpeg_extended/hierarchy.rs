//! T.81 Annex J hierarchies, reconstructed in each component’s native grid.
pub(super) mod dct;
#[cfg(feature = "jpeg-extended")]
use super::{backend, Color};
use super::{jpeg_dimensions, process, read_samples, Process, LOSSLESS, LOSSLESS_ARITHMETIC};
#[cfg(feature = "jpeg-extended")]
use crate::jpeg_markers::Metadata;
use crate::{transfer, CodecError};
#[cfg(feature = "jpeg-extended")]
use oxiarc_jpeg::{ColorSpace, EncodeOptions, EncodeProcess, InputColor, Subsampling};

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG hierarchy".into())
}

type Result<T> = std::result::Result<T, CodecError>;

use crate::jpeg_header::Segment;

fn next<'a>(rest: &mut &'a [u8]) -> Result<Segment<'a>> {
    crate::jpeg_header::next(rest, false).ok_or_else(invalid)
}

fn put(out: &mut Vec<u8>, code: u8, body: &[u8]) {
    out.extend([0xff, code]);
    out.extend(((body.len() + 2) as u16).to_be_bytes());
    out.extend(body);
}

// The dataset path uses Photometric Interpretation instead.
pub(super) fn ybr_precision(data: &[u8]) -> Result<Option<u16>> {
    let mut rest = data.strip_prefix(&[255, 216]).ok_or_else(invalid)?;
    let mut ybr = None;
    loop {
        let seg = next(&mut rest)?;
        match seg.code {
            0xee if seg.body.starts_with(b"Adobe") => {
                ybr = Some(match seg.body.get(11) {
                    Some(0) => false,
                    Some(1) => true,
                    _ => return Err(invalid()),
                });
            }
            0xe0 if seg.body.starts_with(b"JFIF\0") => ybr = Some(true),
            0xde => {
                Size::parse_header(seg.body, 3, true)?;
                let ids = [seg.body[6], seg.body[9], seg.body[12]];
                return Ok(ybr
                    .unwrap_or(ids != *b"RGB")
                    .then_some(u16::from(seg.body[0])));
            }
            0xd9 => return Err(invalid()),
            _ => (),
        }
    }
}

#[cfg(feature = "jpeg-extended")]
pub(super) fn sampling(color: Color) -> Result<(usize, usize)> {
    Ok(match color {
        Color::Ycbcr444 => (1, 1),
        Color::Ycbcr422 => (2, 1),
        Color::Ycbcr420 => (2, 2),
        Color::Ycbcr440 => (1, 2),
        Color::Ycbcr411 => (4, 1),
        Color::Ycbcr441 => (1, 4),
        Color::Ycbcr410 => (4, 2),
        Color::Ycbcr24 => (2, 4),
        Color::Rgb => return Err(invalid()),
    })
}

/// Encode equally sized, full-resolution planes in the supplied component order.
/// Each component is coded in separate scans without color conversion. Sequential
/// and lossless hierarchies accept 1–255 planes, progressive hierarchies 1–4.
/// DCT processes require 8 or 12 bits and quality 1–100. Lossless processes
/// accept 2–16 bits and ignore quality.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_planes(
    planes: &[crate::GrayImage<u16>],
    bits: u8,
    quality: u8,
    uid: &str,
) -> Result<Vec<u8>> {
    encode_hierarchical_planes_with_levels(planes, bits, quality, uid, 2)
}

/// Encode native component planes with 2–255 levels, including the full image.
/// Each coarser level halves both dimensions, rounding up. Once both reach
/// one, additional levels refine the same grid. The decoder's scan and memory
/// limits also apply. See [`encode_hierarchical_planes`] for sample constraints.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_planes_with_levels(
    planes: &[crate::GrayImage<u16>],
    bits: u8,
    quality: u8,
    uid: &str,
    levels: u8,
) -> Result<Vec<u8>> {
    if levels < 2 || planes.len() > 255 {
        return Err(invalid());
    }
    let all: Vec<_> = (0..planes.len()).collect();
    encode_hierarchical_planes_with_schedule(
        planes,
        bits,
        quality,
        uid,
        &vec![&all[..]; usize::from(levels)],
    )
}

/// Encode full-resolution planes using an explicit sequence of JPEG frames.
/// Each frame lists zero-based plane indices in scan order. Each plane occurs
/// 1–255 times, first in a base frame and then in differential frames. A frame
/// cannot mix base and differential components. Grouped components must have
/// the same number of levels remaining, including the current frame.
///
/// For example, `&[&[0], &[1, 2], &[0], &[0, 1, 2]]` encodes three levels
/// of the first plane and two of the others, finishing in a shared frame.
/// The decoded plane order always matches the original input order.
///
/// JPEG XT 1.70 requires all components in every frame. Use
/// [`encode_hierarchical_planes_with_levels`] when targeting that decoder.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_planes_with_schedule(
    planes: &[crate::GrayImage<u16>],
    bits: u8,
    quality: u8,
    uid: &str,
    schedule: &[&[usize]],
) -> Result<Vec<u8>> {
    encode_planes(planes.iter(), bits, quality, uid, (1, 1), schedule, None)
}

/// Encode native Y, Cb and Cr planes without resampling or color conversion.
/// Both chroma dimensions round up at odd edges. Use a YCbCr sampling mode.
/// Supported processes, precisions and quality follow [`encode_hierarchical_planes`].
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_ybr(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    quality: u8,
    color: Color,
    uid: &str,
) -> Result<Vec<u8>> {
    encode_hierarchical_ybr_with_levels(planes, bits, quality, color, uid, 2)
}

/// Encode sampled native Y, Cb and Cr with the level count and limits of
/// [`encode_hierarchical_planes_with_levels`]. See [`encode_hierarchical_ybr`].
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_ybr_with_levels(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    quality: u8,
    color: Color,
    uid: &str,
    levels: u8,
) -> Result<Vec<u8>> {
    if levels < 2 {
        return Err(invalid());
    }
    encode_hierarchical_ybr_with_schedule(
        planes,
        bits,
        quality,
        color,
        uid,
        &vec![&[0, 1, 2][..]; usize::from(levels)],
    )
}

/// Encode native sampled Y, Cb and Cr with an explicit frame schedule.
/// Indices 0, 1 and 2 designate Y, Cb and Cr. See
/// [`encode_hierarchical_planes_with_schedule`] for grouping rules and
/// the JPEG XT compatibility restriction.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_ybr_with_schedule(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    quality: u8,
    color: Color,
    uid: &str,
    schedule: &[&[usize]],
) -> Result<Vec<u8>> {
    encode_planes(
        planes.into_iter(),
        bits,
        quality,
        uid,
        sampling(color)?,
        schedule,
        None,
    )
}

/// Encode native Y, Cb and Cr planes without resampling or color conversion.
/// Use a YCbCr sampling mode and a hierarchical lossless transfer syntax
/// (.65 or .66). Both chroma dimensions round up at odd edges.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_lossless_ybr(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    color: Color,
    uid: &str,
) -> Result<Vec<u8>> {
    // Quality zero excludes all lossy processes.
    encode_hierarchical_ybr(planes, bits, 0, color, uid)
}

/// Encode a base frame followed by 1–254 differential frames, each containing
/// all planes. EXP values in decoding order are 0 (same resolution), 0x10
/// (horizontal), 0x01 (vertical), or 0x11 (both). The final grid is the input
/// size. For DCT processes, `correction` makes the last step predictive, using
/// the reconstruction of this decoder as the reference.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_planes_with_expansions(
    planes: &[crate::GrayImage<u16>],
    bits: u8,
    quality: u8,
    uid: &str,
    expansions: &[u8],
    correction: bool,
) -> Result<Vec<u8>> {
    encode_hierarchical_planes_with_metadata(
        planes,
        bits,
        quality,
        uid,
        expansions,
        correction,
        &Metadata::new(),
    )
}

/// Like [`encode_hierarchical_planes_with_expansions`], with metadata emitted once before DHP.
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_planes_with_metadata(
    planes: &[crate::GrayImage<u16>],
    bits: u8,
    quality: u8,
    uid: &str,
    expansions: &[u8],
    correction: bool,
    metadata: &Metadata,
) -> Result<Vec<u8>> {
    if metadata.density().is_some() && planes.len() != 1 {
        return Err(CodecError::InvalidData(
            "use the YCbCr hierarchy writer for JFIF color".into(),
        ));
    }
    encode_expansions(
        planes.iter(),
        bits,
        quality,
        uid,
        (1, 1),
        Steps {
            expansions,
            correction,
            metadata,
        },
    )
}

/// Encode native sampled Y, Cb and Cr with the steps described in
/// [`encode_hierarchical_planes_with_expansions`].
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_ybr_with_expansions(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    quality: u8,
    color: Color,
    uid: &str,
    expansions: &[u8],
    correction: bool,
) -> Result<Vec<u8>> {
    encode_hierarchical_ybr_with_metadata(
        planes,
        bits,
        quality,
        color,
        uid,
        expansions,
        correction,
        &Metadata::new(),
    )
}

/// Like [`encode_hierarchical_ybr_with_expansions`], with metadata emitted once before DHP.
#[allow(clippy::too_many_arguments)]
#[cfg(feature = "jpeg-extended")]
pub fn encode_hierarchical_ybr_with_metadata(
    planes: [&crate::GrayImage<u16>; 3],
    bits: u8,
    quality: u8,
    color: Color,
    uid: &str,
    expansions: &[u8],
    correction: bool,
    metadata: &Metadata,
) -> Result<Vec<u8>> {
    encode_expansions(
        planes.into_iter(),
        bits,
        quality,
        uid,
        sampling(color)?,
        Steps {
            expansions,
            correction,
            metadata,
        },
    )
}

#[derive(Clone, Copy)]
#[cfg(feature = "jpeg-extended")]
struct Steps<'a> {
    expansions: &'a [u8],
    correction: bool,
    metadata: &'a Metadata,
}

#[cfg(feature = "jpeg-extended")]
fn encode_expansions<'a>(
    planes: impl ExactSizeIterator<Item = &'a crate::GrayImage<u16>>,
    bits: u8,
    quality: u8,
    uid: &str,
    sampling: (usize, usize),
    steps: Steps<'_>,
) -> Result<Vec<u8>> {
    let expansions = steps.expansions;
    if !(1..255).contains(&expansions.len())
        || expansions.iter().any(|&v| v & !0x11 != 0)
        || planes.len() > 255
    {
        return Err(invalid());
    }
    let all: Vec<_> = (0..planes.len()).collect();
    encode_planes(
        planes,
        bits,
        quality,
        uid,
        sampling,
        &vec![&all[..]; expansions.len() + 1],
        Some(steps),
    )
}

#[cfg(feature = "jpeg-extended")]
fn encode_planes<'a>(
    planes: impl ExactSizeIterator<Item = &'a crate::GrayImage<u16>>,
    bits: u8,
    quality: u8,
    uid: &str,
    (sx, sy): (usize, usize),
    schedule: &[&[usize]],
    steps: Option<Steps<'_>>,
) -> Result<Vec<u8>> {
    let p = process(uid)
        .filter(|p| p.hierarchical_dct() || p.hierarchical_lossless())
        .ok_or_else(invalid)?;
    let n = planes.len();
    let mut planes = planes.peekable();
    let first = planes.peek().ok_or_else(invalid)?;
    let (w, h) = jpeg_dimensions(first.width(), first.height())?;
    let size = Size {
        w: w.into(),
        h: h.into(),
    };
    if n > 255
        || (matches!(p.sof, 0xc6 | 0xce) && n > 4)
        || !p.valid_bits(bits)
        || size.w * size.h > (1 << 28) / n
        || (p.hierarchical_dct()
            && (!(1..=100).contains(&quality)
                || size.w.div_ceil(8) * size.h.div_ceil(8) > (1 << 21) / n))
    {
        return Err(invalid());
    }
    let mut schedule = Schedule::new(schedule, n, size, (sx, sy))?;
    if let Some(Steps {
        expansions,
        correction,
        ..
    }) = steps
    {
        if correction && !p.hierarchical_dct() {
            return Err(invalid());
        }
        let mut grid = size;
        for (i, &exp) in expansions.iter().enumerate().rev() {
            schedule.frames[i + 1].expansion = exp;
            grid = grid.reduced(exp);
            schedule.frames[i].grid = grid;
        }
        schedule.frames.last_mut().ok_or_else(invalid)?.correction = correction;
        // Repeated refinements can retain many full-size levels. Enforce the
        // decoder's cumulative work limits before allocating the pyramid.
        let mut remaining = if p.hierarchical_dct() {
            1usize << 23
        } else {
            2usize << 28
        };
        for frame in &schedule.frames {
            let grid = frame.grid;
            if frame.correction {
                continue;
            }
            let count = if p.hierarchical_dct() {
                let (x, y) = if n == 1 { (1, 1) } else { (sx, sy) };
                grid.w.div_ceil(8 * x) * grid.h.div_ceil(8 * y) * (x * y + n - 1)
            } else {
                grid.w * grid.h * n
            };
            remaining = remaining.checked_sub(count).ok_or_else(invalid)?;
        }
    }
    let levels = schedule
        .depths
        .iter()
        .copied()
        .map(usize::from)
        .sum::<usize>();
    if p.hierarchical_dct() && levels > 1024 {
        return Err(invalid());
    }
    // Full progression normally uses six scans per component frame.
    // A terminal predictive correction uses only one.
    let corrections = schedule
        .frames
        .iter()
        .filter(|f| f.correction)
        .map(|f| f.components.len())
        .sum::<usize>();
    let compact = matches!(p.sof, 0xc6 | 0xce)
        && !p.spectral()
        && (levels - corrections) * 6 + corrections > 1024;
    let streams = planes
        .enumerate()
        .map(|(c, img)| {
            let (w, h) = if c == 0 {
                (size.w, size.h)
            } else {
                (size.w.div_ceil(sx), size.h.div_ceil(sy))
            };
            if img.width() as usize != w
                || img.height() as usize != h
                || img.data().iter().any(|&v| u32::from(v) >= 1 << bits)
            {
                return Err(invalid());
            }
            let default = [0x11; 254];
            let (expansions, correction) = steps
                .map(|s| (s.expansions, s.correction))
                .unwrap_or((&default[..usize::from(schedule.depths[c] - 1)], false));
            if p.hierarchical_dct() {
                dct::encode_levels(
                    p,
                    img.data(),
                    Size { w, h },
                    bits,
                    quality,
                    None,
                    (expansions, correction, compact),
                )
            } else {
                p.encode_lossless_levels(img.data(), Size { w, h }, bits, false, expansions)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    combine(
        p,
        size,
        bits,
        (sx, sy),
        &streams,
        &schedule.frames,
        steps.map(|s| s.metadata),
    )
}

#[cfg(feature = "jpeg-extended")]
struct ScheduledFrame<'a> {
    components: &'a [usize],
    differential: bool,
    expansion: u8,
    correction: bool,
    grid: Size,
}

#[cfg(feature = "jpeg-extended")]
struct Schedule<'a> {
    depths: Vec<u8>,
    frames: Vec<ScheduledFrame<'a>>,
}

#[cfg(feature = "jpeg-extended")]
impl<'a> Schedule<'a> {
    fn new(groups: &[&'a [usize]], n: usize, size: Size, (sx, sy): (usize, usize)) -> Result<Self> {
        if groups.len() > 255 * n {
            return Err(invalid());
        }
        let mut depths = vec![0; n];
        let mut frames = Vec::with_capacity(groups.len());
        for &components in groups {
            let &first = components.first().ok_or_else(invalid)?;
            let differential = *depths.get(first).ok_or_else(invalid)? != 0;
            for (slot, &c) in components.iter().enumerate() {
                let depth = depths.get_mut(c).ok_or_else(invalid)?;
                if (*depth != 0) != differential
                    || *depth == u8::MAX
                    || components[..slot].contains(&c)
                {
                    return Err(invalid());
                }
                *depth += 1;
            }
            let grid = if components.contains(&0) {
                size
            } else {
                Size {
                    w: size.w.div_ceil(sx),
                    h: size.h.div_ceil(sy),
                }
            };
            frames.push(ScheduledFrame {
                components,
                differential,
                expansion: 0,
                correction: false,
                grid,
            });
        }
        if depths.contains(&0) {
            return Err(invalid());
        }
        // Count backwards from each final native grid. A shared SOF describes
        // a common reduction, even when its components started separately.
        let mut remaining = depths.clone();
        for frame in &mut frames {
            let depth = remaining[frame.components[0]];
            for &c in frame.components {
                if remaining[c] != depth {
                    return Err(invalid());
                }
                remaining[c] -= 1;
            }
            for _ in 1..depth {
                frame.grid = frame.grid.reduced(0x11);
            }
            frame.expansion = frame.grid.expansion();
        }
        Ok(Self { depths, frames })
    }
}

// Reuse each grayscale hierarchy's scans at their original dimensions.
// All components share the same quantizers and restart interval.
#[cfg(feature = "jpeg-extended")]
fn combine(
    p: &Process,
    size: Size,
    bits: u8,
    (sx, sy): (usize, usize),
    streams: &[Vec<u8>],
    frames: &[ScheduledFrame<'_>],
    metadata: Option<&Metadata>,
) -> Result<Vec<u8>> {
    let mut inputs: Vec<_> = streams.iter().map(|s| &s[2..]).collect();
    let mut out = vec![255, 216];
    let mut header = vec![bits, 0, 0, 0, 0, streams.len() as u8];
    for c in 0..streams.len() {
        let factors = if c == 0 { (sx * 16 + sy) as u8 } else { 0x11 };
        header.extend([c as u8 + 1, factors, 0]);
    }
    let mut scans = 0;
    let mut tables = 0;
    let mut budget = 2usize << 28;
    header[1..3].copy_from_slice(&(size.h as u16).to_be_bytes());
    header[3..5].copy_from_slice(&(size.w as u16).to_be_bytes());
    if let Some(metadata) = metadata {
        if metadata.density().is_some() {
            put(&mut out, 0xe0, &metadata.jfif_header());
        }
        for (code, body) in metadata.segments() {
            put(&mut out, code, body);
        }
    }
    put(&mut out, 0xde, &header);
    let mut restart = false;
    for frame in frames {
        let grid = frame.grid;
        if p.hierarchical_lossless() || frame.correction {
            budget = budget
                .checked_sub(grid.w * grid.h * frame.components.len())
                .ok_or_else(invalid)?;
        }
        header[1..3].copy_from_slice(&(grid.h as u16).to_be_bytes());
        header[3..5].copy_from_slice(&(grid.w as u16).to_be_bytes());
        header.truncate(6);
        header[5] = frame.components.len() as u8;
        for &c in frame.components {
            let factors = if c == 0 && frame.components.len() > 1 {
                (sx * 16 + sy) as u8
            } else {
                0x11
            };
            header.extend([c as u8 + 1, factors, 0]);
        }
        if !frame.differential {
            // DRI persists across SOFs. A new base after a differential
            // frame must disable its per-MCU restart interval.
            if restart {
                put(&mut out, 0xdd, &[0, 0]);
                restart = false;
            }
            put(&mut out, p.sof - 4, &header);
        } else {
            if frame.expansion != 0 {
                put(&mut out, 0xdf, &[frame.expansion]);
            }
            let sof = if frame.correction {
                if p.sof >= 0xc9 {
                    0xcf
                } else {
                    0xc7
                }
            } else {
                p.sof
            };
            put(&mut out, sof, &header);
        }
        for (slot, &c) in frame.components.iter().enumerate() {
            let input = &mut inputs[c];
            loop {
                let seg = next(input)?;
                match seg.code {
                    0xdf | 0xd9 => break,
                    0xda => {
                        scans += 1;
                        if p.hierarchical_dct() && scans > 1024 {
                            return Err(invalid());
                        }
                        let mut scan = seg.body.to_vec();
                        scan[1] = c as u8 + 1;
                        put(&mut out, 0xda, &scan);
                        out.extend(seg.entropy);
                    }
                    0xdb | 0xdd if slot != 0 => (),
                    0xdb => put(&mut out, seg.code, seg.body),
                    0xdd | 0xc4 | 0xcc => {
                        if seg.code == 0xdd {
                            restart = seg.body != [0, 0];
                        }
                        tables += seg.body.len() + 4;
                        if tables > 1 << 20 {
                            return Err(invalid());
                        }
                        put(&mut out, seg.code, seg.body);
                    }
                    _ => (),
                }
            }
        }
    }
    out.extend([255, 217]);
    Ok(out)
}

/// Decode the final component planes in DHP order, without upsampling
/// or color conversion. Dimensions refer to the full image grid.
pub fn decode_hierarchical_planes(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<crate::GrayImage<u16>>> {
    let (w, h) = jpeg_dimensions(width, height)?;
    let resolved = crate::jpeg_header::resolve_heights(data)?;
    let data = resolved.as_ref();
    let p = identify(data).ok_or_else(invalid)?;
    let marker = crate::codec_registry::jpeg_sof_index(data).ok_or_else(invalid)?;
    let n = *data.get(marker + 8).ok_or_else(invalid)?;
    if n == 0 {
        return Err(invalid());
    }
    let result = decode(p, data, w, h, n, None)?;
    result
        .planes
        .into_iter()
        .map(|v| {
            crate::GrayImage::from_data(v.size.w as u32, v.size.h as u32, v.pixels)
                .ok_or_else(invalid)
        })
        .collect()
}

pub(super) fn identify(data: &[u8]) -> Option<&'static Process> {
    let mut rest = data.strip_prefix(&[255, 216])?;
    let mut header = None;
    loop {
        let seg = next(&mut rest).ok()?;
        match seg.code {
            0xde if header.is_none() => {
                let n = usize::from(*seg.body.get(5)?);
                if n == 0 {
                    return None;
                }
                Size::parse_header(seg.body, n, true).ok()?;
                header = Some(seg.body);
            }
            0xc0..=0xc2 | 0xc9 | 0xca if header.is_some() => return dct::identify(data),
            0xc3 | 0xcb => {
                let dhp = header?;
                Size::parse(seg.body, usize::from(*seg.body.get(5)?)).ok()?;
                if dhp[0] != seg.body[0]
                    || seg.body[6..]
                        .chunks_exact(3)
                        .any(|c| !dhp[6..].chunks_exact(3).any(|d| d[0] == c[0]))
                {
                    return None;
                }
                return process(if seg.code == 0xc3 {
                    transfer::JPEG_LOSSLESS_HIERARCHICAL
                } else {
                    transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC
                });
            }
            0xe0..=0xef | 0xfe | 0xc4 | 0xcc | 0xdd | 0xdb => (),
            _ => return None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Size {
    w: usize,
    h: usize,
}

impl Size {
    fn parse(body: &[u8], channels: usize) -> Result<Self> {
        Self::parse_header(body, channels, false)
    }
    fn parse_header(body: &[u8], channels: usize, dct: bool) -> Result<Self> {
        if channels == 0
            || body.len() != 6 + channels * 3
            || usize::from(body[5]) != channels
            || !(2..=16).contains(&body[0])
            || body[6..].chunks_exact(3).enumerate().any(|(i, c)| {
                !(1..=4).contains(&(c[1] >> 4))
                    || !(1..=4).contains(&(c[1] & 15))
                    || c[2] > if dct { 3 } else { 0 }
                    || body[6..6 + i * 3]
                        .chunks_exact(3)
                        .any(|other| other[0] == c[0])
            })
        {
            return Err(invalid());
        }
        let w = usize::from(u16::from_be_bytes([body[3], body[4]]));
        let h = usize::from(u16::from_be_bytes([body[1], body[2]]));
        if w == 0 || h == 0 {
            return Err(invalid());
        }
        Ok(Self { w, h })
    }
    #[cfg(feature = "jpeg-extended")]
    fn expansion(self) -> u8 {
        (u8::from(self.w > 1) << 4) | u8::from(self.h > 1)
    }
    fn reduced(self, exp: u8) -> Self {
        Self {
            w: if exp & 16 != 0 {
                self.w.div_ceil(2)
            } else {
                self.w
            },
            h: if exp & 1 != 0 {
                self.h.div_ceil(2)
            } else {
                self.h
            },
        }
    }
}

// T.81 A.1.1 rounds the native extent up independently on each axis.
// Block padding is scan-specific and is never part of this extent.
#[derive(Clone, Copy)]
struct Grid {
    size: Size,
    factor: Size,
    max: Size,
}

impl Grid {
    fn from_header(header: &[u8], size: Size) -> Vec<Self> {
        let factors = header[6..].chunks_exact(3).map(|c| Size {
            w: usize::from(c[1] >> 4),
            h: usize::from(c[1] & 15),
        });
        let max = factors.clone().fold(Size { w: 1, h: 1 }, |m, f| Size {
            w: m.w.max(f.w),
            h: m.h.max(f.h),
        });
        factors
            .map(|factor| Self {
                factor,
                max,
                size: Size {
                    w: (size.w * factor.w).div_ceil(max.w),
                    h: (size.h * factor.h).div_ceil(max.h),
                },
            })
            .collect()
    }
}

pub(super) struct Planes {
    size: Size,
    grids: Vec<Grid>,
    planes: Vec<Level>,
}

impl Planes {
    pub(super) fn interleave(mut self) -> Result<Vec<u16>> {
        if self.planes.len() == 1 {
            return Ok(self.planes.remove(0).pixels);
        }
        let n = self.planes.len();
        let count = self
            .size
            .w
            .checked_mul(self.size.h)
            .and_then(|v| v.checked_mul(n))
            .filter(|v| *v <= 1 << 28)
            .ok_or_else(invalid)?;
        let mut out = vec![0; count];
        for (c, (g, p)) in self.grids.iter().zip(&self.planes).enumerate() {
            for y in 0..self.size.h {
                let row = (y * g.factor.h / g.max.h) * g.size.w;
                for x in 0..self.size.w {
                    out[(y * self.size.w + x) * n + c] = p.pixels[row + x * g.factor.w / g.max.w];
                }
            }
        }
        Ok(out)
    }
}

struct Level {
    size: Size,
    pixels: Vec<u16>,
}

impl Level {
    #[cfg(feature = "jpeg-extended")]
    fn samples(&self) -> (Size, &[u16]) {
        (self.size, &self.pixels)
    }

    // Keep only reduced levels. The caller owns the full-resolution samples.
    #[cfg(feature = "jpeg-extended")]
    fn pyramid(size: Size, pixels: &[u16], n: usize, expansions: &[u8], dct: bool) -> Vec<Self> {
        let mut levels: Vec<Self> = Vec::with_capacity(expansions.len());
        for &exp in expansions.iter().rev() {
            let (grid, src) = levels.last().map_or((size, pixels), Self::samples);
            let low = grid.reduced(exp);
            let dx = usize::from(exp >> 4);
            let dy = usize::from(exp & 1);
            let mut samples = Vec::with_capacity(low.w * low.h * n);
            for y in (0..grid.h).step_by(1 + dy) {
                let bottom = (y + dy).min(grid.h - 1);
                for x in (0..grid.w).step_by(1 + dx) {
                    let right = (x + dx).min(grid.w - 1);
                    for c in 0..n {
                        let at = |y: usize, x: usize| src[(y * grid.w + x) * n + c];
                        samples.push(if dct {
                            // Box filter with replicated odd edges.
                            let sum: u32 =
                                [at(y, x), at(y, right), at(bottom, x), at(bottom, right)]
                                    .into_iter()
                                    .map(u32::from)
                                    .sum();
                            ((sum + 2) / 4) as u16
                        } else {
                            // Even samples also interpolate exactly in decoders that
                            // defer truncation until after both axes (JPEG XT 1.70).
                            at(y, x) & !1
                        });
                    }
                }
            }
            levels.push(Self {
                size: low,
                pixels: samples,
            });
        }
        levels
    }

    // J.1.1 interpolates horizontally first. Truncate both averages and
    // replicate the right and bottom edges, including odd output sizes.
    fn predict(&self, index: usize, size: Size, n: usize, exp: u8) -> u16 {
        let col = index / n % size.w;
        let row = index / n / size.w;
        let x = if exp & 16 != 0 { col / 2 } else { col };
        let y = if exp & 1 != 0 { row / 2 } else { row };
        let avg = |a: u16, b: u16| ((u32::from(a) + u32::from(b)) / 2) as u16;
        let horizontal = |line: usize| {
            let i = (line * self.size.w + x) * n + index % n;
            if exp & 16 != 0 && col % 2 != 0 && x + 1 < self.size.w {
                avg(self.pixels[i], self.pixels[i + n])
            } else {
                self.pixels[i]
            }
        };
        let a = horizontal(y);
        if exp & 1 != 0 && row % 2 != 0 && y + 1 < self.size.h {
            avg(a, horizontal(y + 1))
        } else {
            a
        }
    }
}

// J.1.3.2/J.2.3.2 code residuals without prediction. Reuse the ordinary
// lossless entropy engine with predictor 1 and a 16-bit accumulator. Its
// coded differences are exactly the residuals, including negative words.
// Walk backwards on decode so each predecessor is still available.
fn predecessor(pixels: &[u16], i: usize, stride: usize, n: usize, restart: usize) -> u16 {
    if i % stride >= n {
        pixels[i - n]
    } else if i < stride || (restart != 0 && (i / n) % restart == 0) {
        32768
    } else {
        pixels[i - stride]
    }
}

#[cfg(feature = "jpeg-extended")]
impl Process {
    pub(crate) fn encode_hierarchy(
        &self,
        pixels: &[u16],
        width: u32,
        height: u32,
        bits: u16,
        rgb: bool,
    ) -> Result<Vec<u8>> {
        let (w, h) = jpeg_dimensions(width, height)?;
        let size = Size {
            w: usize::from(w),
            h: usize::from(h),
        };
        self.encode_lossless_levels(pixels, size, bits as u8, rgb, &[size.expansion()])
    }

    fn encode_lossless_levels(
        &self,
        pixels: &[u16],
        size: Size,
        bits: u8,
        rgb: bool,
        expansions: &[u8],
    ) -> Result<Vec<u8>> {
        let n = if rgb { 3 } else { 1 };
        let reduced = Level::pyramid(size, pixels, n, expansions, false);
        let mut reference: Option<&Level> = None;
        let mut out = vec![255, 216];
        let mut dhp = vec![bits];
        dhp.extend((size.h as u16).to_be_bytes());
        dhp.extend((size.w as u16).to_be_bytes());
        dhp.push(n as u8);
        // Use the component identifiers chosen by the backend.
        for (step, level) in reduced.iter().rev().map(Some).chain([None]).enumerate() {
            let (shape, target) = level.map_or((size, pixels), Level::samples);
            let differential = reference.is_some();
            let mut sums = Vec::new();
            let (samples, precision) = if let Some(base) = reference {
                sums.reserve(target.len());
                let exp = expansions[step - 1];
                for (i, &value) in target.iter().enumerate() {
                    let diff = value.wrapping_sub(base.predict(i, shape, n, exp));
                    sums.push(predecessor(&sums, i, shape.w * n, n, 0).wrapping_add(diff));
                }
                put(&mut out, 0xdf, &[exp]);
                (&sums[..], 16)
            } else {
                (target, bits)
            };
            reference = level;
            let opts = EncodeOptions {
                process: EncodeProcess::Lossless {
                    predictor: 1,
                    point_transform: 0,
                },
                entropy: self.entropy(),
                precision,
                jpeg_color_space: Some(if rgb {
                    ColorSpace::Rgb
                } else {
                    ColorSpace::Luma
                }),
                subsampling: Subsampling::S444,
                ..Default::default()
            };
            let bytes = oxiarc_jpeg::encode_u16_to_vec_with_options(
                samples,
                shape.w as u16,
                shape.h as u16,
                if rgb {
                    InputColor::Rgb
                } else {
                    InputColor::Luma
                },
                &opts,
            )
            .map_err(backend(self.name))?;
            let mut rest = &bytes[2..];
            loop {
                let seg = next(&mut rest)?;
                match seg.code {
                    0xd9 => break,
                    0xe0..=0xef | 0xfe => (),
                    0xc3 | 0xcb if !differential => {
                        dhp.extend(&seg.body[6..]);
                        put(&mut out, 0xde, &dhp);
                        put(&mut out, seg.code, seg.body);
                    }
                    0xc3 | 0xcb => {
                        let mut body = seg.body.to_vec();
                        body[0] = bits;
                        put(&mut out, self.sof, &body);
                    }
                    0xda => {
                        let mut body = seg.body.to_vec();
                        let ss = body.len() - 3;
                        if differential {
                            body[ss] = 0;
                        }
                        put(&mut out, seg.code, &body);
                        out.extend(seg.entropy);
                    }
                    _ => put(&mut out, seg.code, seg.body),
                }
            }
        }
        out.extend([255, 217]);
        Ok(out)
    }
}

// Annex J assigns a reference and progression to each component. A frame
// may introduce only some components, or regroup existing ones in any order.
// Keep full-image sampling separate from each SOF's local sampling grid.
struct Progression<'a> {
    header: &'a [u8],
    size: Size,
    grids: Vec<Grid>,
    depth: Vec<u8>,
    planes: Vec<Option<Level>>,
}

struct FrameInput {
    size: Size,
    grids: Vec<Grid>,
    indices: Vec<usize>,
    reference: Option<Vec<Level>>,
    expansion: u8,
}

impl<'a> Progression<'a> {
    fn new(
        header: &'a [u8],
        size: Size,
        components: u8,
        stored: Option<u16>,
        p: &Process,
    ) -> Result<Self> {
        let n = usize::from(components);
        if Size::parse_header(header, n, p.hierarchical_dct())? != size
            || !p.valid_bits(header[0])
            || stored.is_some_and(|b| b != u16::from(header[0]))
        {
            return Err(invalid());
        }
        let grids = Grid::from_header(header, size);
        let samples = grids
            .iter()
            .try_fold(0usize, |sum, g| sum.checked_add(g.size.w * g.size.h))
            .ok_or_else(invalid)?;
        let max_samples = if p.hierarchical_dct() {
            1 << 27
        } else {
            1 << 28
        };
        if samples > max_samples {
            return Err(invalid());
        }
        Ok(Self {
            header,
            size,
            grids,
            depth: vec![0; n],
            planes: (0..n).map(|_| None).collect(),
        })
    }

    fn begin(
        &mut self,
        seg: &Segment<'_>,
        exp: Option<u8>,
        correction: bool,
    ) -> Result<FrameInput> {
        let differential = matches!(seg.code, 0xc5..=0xc7 | 0xcd..=0xcf);
        let dct = !matches!(seg.code, 0xc3 | 0xcb | 0xc7 | 0xcf);
        let n = usize::from(*seg.body.get(5).ok_or_else(invalid)?);
        let size = Size::parse_header(seg.body, n, dct)?;
        if size.w > self.size.w
            || size.h > self.size.h
            || seg.body[0] != self.header[0]
            || (!differential && exp.is_some())
        {
            return Err(invalid());
        }
        let expansion = exp.unwrap_or(0);
        let grids = Grid::from_header(seg.body, size);
        let mut indices = Vec::with_capacity(n);
        let mut reference = differential.then(|| Vec::with_capacity(n));
        for (c, grid) in seg.body[6..].chunks_exact(3).zip(&grids) {
            let i = self.header[6..]
                .chunks_exact(3)
                .position(|d| d[0] == c[0])
                .ok_or_else(invalid)?;
            let target = self.grids[i].size;
            if self.depth[i] == u8::MAX
                || self.planes[i].is_some() != differential
                || grid.size.w > target.w
                || grid.size.h > target.h
                || (correction && grid.size != target)
            {
                return Err(invalid());
            }
            if let Some(previous) = &mut reference {
                let plane = self.planes[i].take().ok_or_else(invalid)?;
                if plane.size != grid.size.reduced(expansion) {
                    return Err(invalid());
                }
                previous.push(plane);
            }
            // A lossless correction after DCT must be terminal for this component.
            self.depth[i] = if correction {
                u8::MAX
            } else {
                self.depth[i] + 1
            };
            indices.push(i);
        }
        Ok(FrameInput {
            size,
            grids,
            indices,
            reference,
            expansion,
        })
    }

    fn finish(self) -> Result<Planes> {
        let planes = self
            .planes
            .into_iter()
            .zip(&self.grids)
            .map(|(v, g)| v.filter(|p| p.size == g.size).ok_or_else(invalid))
            .collect::<Result<_>>()?;
        Ok(Planes {
            size: self.size,
            grids: self.grids,
            planes,
        })
    }
}

pub(super) fn decode(
    p: &Process,
    data: &[u8],
    w: u16,
    h: u16,
    components: u8,
    stored: Option<u16>,
) -> Result<Planes> {
    let full = Size {
        w: w.into(),
        h: h.into(),
    };
    let mut dct = if p.hierarchical_dct() {
        if dct::identify(data).map(|q| q.uid) != Some(p.uid) {
            return Err(invalid());
        }
        Some(dct::Decoder::default())
    } else {
        None
    };
    let mut rest = data.strip_prefix(&[255, 216]).ok_or_else(invalid)?;
    let mut progression = None;
    let mut exp = None;
    let mut predictive = PredictiveTables::default();
    let mut budget = 2usize << 28;
    loop {
        let seg = next(&mut rest)?;
        match seg.code {
            0xe0..=0xef | 0xfe => (),
            0xde if progression.is_none() => {
                progression = Some(Progression::new(seg.body, full, components, stored, p)?);
            }
            0xdf if progression.is_some() && exp.is_none() => {
                if seg.body.len() != 1 || seg.body[0] & !0x11 != 0 {
                    return Err(invalid());
                }
                exp = Some(seg.body[0]);
            }
            0xd9 if exp.is_none() => return progression.ok_or_else(invalid)?.finish(),
            0xc4 | 0xcc | 0xdd | 0xdb => {
                if seg.code != 0xdb {
                    predictive.update(&seg)?;
                }
                if let Some(d) = &mut dct {
                    d.update(seg)?;
                } else if seg.code == 0xdb {
                    dct::validate_dqt(seg.body)?;
                }
            }
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let state = progression.as_mut().ok_or_else(invalid)?;
                let lossless = matches!(seg.code, 0xc3 | 0xcb | 0xc7 | 0xcf);
                let correction = lossless && dct.is_some();
                let frame = state.begin(&seg, exp.take(), correction)?;
                let planes = if lossless {
                    let base = if seg.code < 0xc9 {
                        &LOSSLESS
                    } else {
                        &LOSSLESS_ARITHMETIC
                    };
                    if (correction && frame.reference.is_none())
                        || (!correction && (p.sof != base.sof + 4 || !p.hierarchical_lossless()))
                    {
                        return Err(invalid());
                    }
                    let count = (frame.size.w * frame.size.h)
                        .checked_mul(frame.grids.len())
                        .filter(|&count| count <= 1 << 28)
                        .ok_or_else(invalid)?;
                    budget = budget.checked_sub(count).ok_or_else(invalid)?;
                    predictive.decode(&mut rest, seg.body, &frame, base, dct.as_mut())?
                } else {
                    dct.as_mut().ok_or_else(invalid)?.decode(
                        &mut rest,
                        seg,
                        &frame,
                        &mut predictive,
                    )?
                };
                for (i, plane) in frame.indices.into_iter().zip(planes) {
                    state.planes[i] = Some(plane);
                }
            }
            _ => return Err(invalid()),
        }
    }
}

// DHT, DAC and DRI persist across frame boundaries until redefined.
#[derive(Default)]
struct PredictiveTables {
    bytes: Vec<u8>,
    restart: usize,
}
impl PredictiveTables {
    fn update(&mut self, seg: &Segment<'_>) -> Result<()> {
        if self.bytes.len() + seg.body.len() > 1 << 20 {
            return Err(invalid());
        }
        if seg.code == 0xdd {
            self.restart = usize::from(u16::from_be_bytes(
                seg.body.try_into().map_err(|_| invalid())?,
            ));
        }
        put(&mut self.bytes, seg.code, seg.body);
        Ok(())
    }

    fn decode(
        &mut self,
        rest: &mut &[u8],
        header: &[u8],
        frame: &FrameInput,
        base: &Process,
        mut dct: Option<&mut dct::Decoder>,
    ) -> Result<Vec<Level>> {
        let components = header[5];
        let n = usize::from(components);
        let size = frame.size;
        let count = size.w * size.h * n;
        let grids = &frame.grids;
        let differential = frame.reference.is_some();
        let after_dct = dct.is_some();
        let mut bytes = vec![255, 216];
        bytes.extend(&self.bytes);
        let mut body = header.to_vec();
        if differential {
            body[0] = 16;
        }
        put(&mut bytes, base.sof, &body);
        let mut params = vec![None; n];
        while params.contains(&None) {
            let scan = next(rest)?;
            match scan.code {
                0xe0..=0xef | 0xfe => continue,
                0xdb => {
                    if let Some(d) = &mut dct {
                        d.update(scan)?;
                    } else {
                        dct::validate_dqt(scan.body)?;
                    }
                    continue;
                }
                0xc4 | 0xcc | 0xdd => {
                    self.update(&scan)?;
                    put(&mut bytes, scan.code, scan.body);
                    if let Some(d) = &mut dct {
                        d.update(scan)?;
                    }
                    continue;
                }
                0xda => (),
                _ => return Err(invalid()),
            }
            let mut sos = scan.body.to_vec();
            let len = sos.len();
            if len < 6
                || sos[0] > 4
                || len != 4 + 2 * usize::from(sos[0])
                || sos[len - 1] >= header[0]
                || sos[len - 2] != 0
                || (differential && sos[len - 3] != 0)
            {
                return Err(invalid());
            }
            for pair in sos[1..len - 3].chunks_exact(2) {
                let c = header[6..]
                    .chunks_exact(3)
                    .position(|v| v[0] == pair[0])
                    .ok_or_else(invalid)?;
                let grid = grids[c];
                let (columns, rows) = if sos[0] == 1 {
                    (grid.size.w, 1)
                } else {
                    (size.w.div_ceil(grid.max.w), grid.factor.h)
                };
                if self.restart % columns != 0 {
                    return Err(invalid());
                }
                let interval = (self.restart / columns)
                    .saturating_mul(rows)
                    .saturating_mul(grid.size.w);
                if params[c].replace((interval, sos[len - 1])).is_some() {
                    return Err(invalid());
                }
            }
            if differential {
                sos[len - 3] = 1;
                sos[len - 1] = 0;
            }
            put(&mut bytes, 0xda, &sos);
            bytes.extend(scan.entropy);
        }
        bytes.extend([255, 217]);
        let words = read_samples(
            base,
            &bytes,
            size.w as u32,
            size.h as u32,
            components,
            Some(u16::from(body[0])),
            None,
        )?;
        if words.len() != count {
            return Err(invalid());
        }
        let mut planes = Vec::with_capacity(n);
        for (c, grid) in grids.iter().enumerate() {
            // The entropy decoder uses box replication for predictive streams.
            // Recover native samples before undoing the accumulator.
            let mut pixels = Vec::with_capacity(grid.size.w * grid.size.h);
            for y in 0..grid.size.h {
                let row = (y * grid.max.h).div_ceil(grid.factor.h) * size.w;
                for x in 0..grid.size.w {
                    let col = (x * grid.max.w).div_ceil(grid.factor.w);
                    pixels.push(words[(row + col) * n + c]);
                }
            }
            if let Some(prev) = &frame.reference {
                let (interval, shift) = params[c].ok_or_else(invalid)?;
                for i in (0..pixels.len()).rev() {
                    let diff =
                        pixels[i].wrapping_sub(predecessor(&pixels, i, grid.size.w, 1, interval));
                    let prediction = prev[c].predict(i, grid.size, 1, frame.expansion);
                    let delta = diff << shift;
                    pixels[i] = if after_dct {
                        (i32::from(prediction) + i32::from(delta as i16))
                            .clamp(0, (1 << header[0]) - 1) as u16
                    } else {
                        prediction.wrapping_add(delta)
                    };
                }
            }
            if pixels.iter().any(|&v| u32::from(v) >= 1u32 << header[0]) {
                return Err(invalid());
            }
            planes.push(Level {
                size: grid.size,
                pixels,
            });
        }
        Ok(planes)
    }
}

#[cfg(test)]
#[cfg(feature = "jpeg-extended")]
mod tests;
