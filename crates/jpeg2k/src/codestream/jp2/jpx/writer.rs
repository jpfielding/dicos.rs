//! Contiguous codestreams, in display order (T.801 Annex M).
use super::{invalid, CodecError, SIGNATURE};
use crate::codestream::parse_codestream;
use std::{collections::BTreeSet, io::Write, time::Duration};

/// One registered codestream. Step and offset use units of the layer grid
/// denominator. Steps are positive and offsets must be below the denominator.
#[derive(Debug, Clone, Copy)]
pub struct JpxSource<'a> {
    pub codestream: &'a [u8],
    pub step: (u8, u8),
    pub offset: (u8, u8),
}

/// Orientation after cropping and before scaling (T.801 Table M.40bis).
/// Rotations are clockwise. Reflections flip left to right after rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum JpxOrientation {
    #[default]
    Identity = 1,
    Rotate90 = 2,
    Rotate180 = 3,
    Rotate270 = 4,
    FlipHorizontal = 17,
    Transpose = 18,
    FlipVertical = 19,
    Transverse = 20,
}

/// CIELab encoding parameters in L*, a*, b* order (T.801 M.11.7.4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JpxLab {
    /// Implicit ranges, channel-dependent offsets and D50 illuminant.
    #[default]
    Default,
    /// Explicit ranges, sample offsets and four-byte illuminant identifier.
    Custom {
        ranges: [u32; 3],
        offsets: [u32; 3],
        /// For example, `*b"\0D65"` for daylight D65.
        illuminant: [u8; 4],
    },
}

/// One independently encoded layer in a JPX composition.
///
/// Supply a raw JPEG 2000 codestream, with channel order gray, gray-alpha,
/// RGB or RGBA. The last channel of two- and four-channel streams is alpha
/// unless [Self::cmyk], [Self::shared_exponent] or [Self::per_color_exponents] is set.
/// Draws execute in slice order. No pixel transcoding is performed.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct JpxLayer<'a> {
    pub codestream: &'a [u8],
    /// Optional single-channel opacity stream on the same grid as the color planes.
    pub alpha_codestream: Option<&'a [u8]>,
    /// Fully transparent color in native channel order, without an alpha channel.
    /// Use signed values for signed integer planes and raw unsigned bit
    /// patterns for floating-point planes. The decoded samples must match exactly.
    pub chroma_key: Option<&'a [i64]>,
    previous: Option<usize>,
    registration: Option<((u16, u16), &'a [JpxSource<'a>])>,
    /// Interpret the reconstructed words as binary16 or binary32, according
    /// to each component's precision. All channels must be floating point.
    pub floating_point: bool,
    /// Custom binary floating-point fraction widths in channel order,
    /// including alpha. Each width must be 1–35 and leave room for a sign
    /// and at least two exponent bits. Supply raw unsigned chroma keys.
    /// Mutually exclusive with other pixel formats and sYCC.
    pub binary_fraction_bits: Option<&'a [u8]>,
    /// Fractional bits for each fixed-point channel, including alpha.
    /// A stored integer n represents n / 2^f. Use signed or unsigned
    /// channels up to 38 bits and native stored integers for chroma keys.
    /// Incompatible with floating-point and sYCC layers.
    pub fixed_point: Option<&'a [u8]>,
    /// Interpret one gray or three RGB or CIELab mantissas followed by a common
    /// exponent. Each color value is mantissa × 2^(exponent − 136).
    /// The channels may come from registered streams. Alpha, chroma keys,
    /// sYCC and other pixel formats are incompatible with this mode.
    pub shared_exponent: bool,
    /// Supply one gray or three RGB or CIELab mantissas, followed by one exponent
    /// per color in the same order. Uses the scaling and restrictions of
    /// [Self::shared_exponent]. The two exponent modes are mutually exclusive.
    pub per_color_exponents: bool,
    /// Label integer Y, Cb, Cr samples as sYCC instead of sRGB. No conversion is applied.
    pub sycc: bool,
    /// Label integer Y, Cb, Cr samples as extended sYCC (EnumCS 24).
    /// Mutually exclusive with sYCC and CMYK. No conversion is applied.
    pub eycc: bool,
    /// Label four integer ink channels as CMYK (EnumCS 12), with optional
    /// fifth opacity channel. Mutually exclusive with sYCC and extended sYCC.
    pub cmyk: bool,
    /// Label three channels as CIELab, with optional opacity where supported.
    /// Supports integer, fixed-point and floating-point samples. Mutually exclusive with other color labels.
    pub cielab: Option<JpxLab>,
    /// Alpha, when present, multiplies the stored color samples.
    pub premultiplied: bool,
    /// Top-left position on the canvas.
    pub offset: (u32, u32),
    /// Orientation applies independently to each draw, including reuse.
    pub orientation: JpxOrientation,
    /// Optional destination dimensions. Defaults to the oriented crop size.
    pub size: Option<(u32, u32)>,
    /// Optional source rectangle (left, top, width, height).
    pub crop: Option<(u32, u32, u32, u32)>,
    /// Zero combines the layer with the next draw. None pauses indefinitely.
    /// Use whole milliseconds up to u32::MAX.
    pub duration: Option<Duration>,
    /// Keep the displayed frame as the background for the next one.
    pub persist: bool,
}

impl<'a> JpxLayer<'a> {
    /// Register up to four streams, five for [Self::cmyk], or six for [Self::per_color_exponents],
    /// on a common grid. Channels concatenate in source order. The layer covers
    /// their intersection. Leave codestream and alpha_codestream empty.
    pub fn registered(grid: (u16, u16), sources: &'a [JpxSource<'a>]) -> Self {
        Self {
            registration: Some((grid, sources)),
            ..Self::new(&[])
        }
    }

    /// Draw the original uncropped layer of an earlier zero-based draw.
    /// Each draw can have only one successor. Chain references for further uses.
    /// Set only placement, crop, timing and persistence on this draw.
    pub fn reuse(previous: usize) -> Self {
        Self {
            previous: Some(previous),
            ..Self::new(&[])
        }
    }

    /// Create a persistent, zero-duration draw at the origin.
    pub fn new(codestream: &'a [u8]) -> Self {
        Self {
            codestream,
            alpha_codestream: None,
            previous: None,
            chroma_key: None,
            registration: None,
            floating_point: false,
            binary_fraction_bits: None,
            fixed_point: None,
            shared_exponent: false,
            per_color_exponents: false,
            sycc: false,
            eycc: false,
            cmyk: false,
            cielab: None,
            premultiplied: false,
            offset: (0, 0),
            orientation: JpxOrientation::Identity,
            size: None,
            crop: None,
            duration: Some(Duration::ZERO),
            persist: true,
        }
    }
}

fn length(body: &[u8]) -> Result<[u8; 4], CodecError> {
    let n = u32::try_from(body.len())
        .ok()
        .and_then(|v| v.checked_add(8))
        .ok_or_else(|| CodecError::Unsupported("JPX box exceeds 32-bit length".into()))?;
    Ok(n.to_be_bytes())
}

fn write_box(out: &mut dyn Write, kind: &[u8; 4], body: &[u8]) -> Result<(), CodecError> {
    out.write_all(&length(body)?)?;
    out.write_all(kind)?;
    out.write_all(body)?;
    Ok(())
}

// Each feature is one required term in both masks. The number of possible
// features in this writer is bounded by its fixed set of supported layouts.
pub(super) fn requirements(flags: BTreeSet<u16>) -> Vec<u8> {
    let width = flags.len().div_ceil(8);
    let mut out = vec![width as u8];
    let mut mask = vec![0; width];
    for i in 0..flags.len() {
        mask[i / 8] |= 128 >> (i % 8);
    }
    out.extend_from_slice(&mask);
    out.extend_from_slice(&mask);
    out.extend_from_slice(&(flags.len() as u16).to_be_bytes());
    for (i, flag) in flags.into_iter().enumerate() {
        out.extend_from_slice(&flag.to_be_bytes());
        mask.fill(0);
        mask[i / 8] = 128 >> (i % 8);
        out.extend_from_slice(&mask);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

impl JpxLayer<'_> {
    fn stream_header(
        stream: &[u8],
        out: &mut Vec<u8>,
        flags: &mut BTreeSet<u16>,
    ) -> Result<((u32, u32), Vec<u8>), CodecError> {
        if !stream.starts_with(&[255, 79, 255, 81]) || !stream.ends_with(&[255, 217]) {
            return Err(invalid());
        }
        length(stream)?;
        let parsed = parse_codestream(stream, 0)?;
        if parsed.high_throughput {
            // T.801 (08/2023), Table M.14. This is a general JPX file,
            // with no claim of JHX Baseline compatibility (M.9.2).
            flags.insert(86);
        }
        flags.insert(if stream[6] & 0x80 == 0 { 5 } else { 6 });
        let n = parsed.infos.len();
        if !(1..=6).contains(&n) {
            return Err(invalid());
        }
        let mut header = Vec::new();
        let mut image = Vec::new();
        image.extend_from_slice(&parsed.img_h.to_be_bytes());
        image.extend_from_slice(&parsed.img_w.to_be_bytes());
        image.extend_from_slice(&(n as u16).to_be_bytes());
        let depths: Vec<_> = parsed
            .infos
            .iter()
            .map(|info| (info.precision - 1) | (u8::from(info.signed) << 7))
            .collect();
        let mixed = depths.iter().any(|d| *d != depths[0]);
        image.extend_from_slice(&[if mixed { 255 } else { depths[0] }, 7, 0, 0]);
        write_box(&mut header, b"ihdr", &image)?;
        if mixed {
            write_box(&mut header, b"bpcc", &depths)?;
        }
        write_box(out, b"jpch", &header)?;

        Ok(((parsed.img_w, parsed.img_h), depths))
    }

    fn headers(
        &self,
        out: &mut Vec<u8>,
        flags: &mut BTreeSet<u16>,
        first: Option<usize>,
    ) -> Result<((u32, u32), Vec<u8>), CodecError> {
        let simple = |codestream| JpxSource {
            codestream,
            step: (1, 1),
            offset: (0, 0),
        };
        let default_sources = [
            simple(self.codestream),
            simple(self.alpha_codestream.unwrap_or_default()),
        ];
        let (grid, sources) = match self.registration {
            Some(_) if !self.codestream.is_empty() || self.alpha_codestream.is_some() => {
                return Err(invalid())
            }
            Some(registration) => registration,
            None => (
                (1, 1),
                &default_sources[..1 + usize::from(self.alpha_codestream.is_some())],
            ),
        };
        let limit = if self.per_color_exponents {
            6
        } else if self.cmyk {
            5
        } else {
            4
        };
        if !(1..=limit).contains(&sources.len()) {
            return Err(invalid());
        }
        if sources.len() > 1 {
            flags.insert(21);
        }
        let mut reg = grid.0.to_be_bytes().to_vec();
        reg.extend_from_slice(&grid.1.to_be_bytes());
        let mut extent = [u64::MAX; 2];
        let mut depths = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            let (size, channels) = Self::stream_header(source.codestream, out, flags)?;
            if self.registration.is_none()
                && index == 1
                && (extent != [u64::from(size.0), u64::from(size.1)]
                    || channels.len() != 1
                    || if self.cmyk {
                        depths.len() != 4
                    } else {
                        depths.len() % 2 == 0
                    })
            {
                return Err(invalid());
            }
            depths.extend(channels);
            let (sx, sy) = source.step;
            let (ox, oy) = source.offset;
            if (u16::from(sx), u16::from(sy)) != grid {
                flags.insert(32);
            }
            for (i, (grid, step, offset, size)) in
                [(grid.0, sx, ox, size.0), (grid.1, sy, oy, size.1)]
                    .into_iter()
                    .enumerate()
            {
                let axis = super::registration::Axis { grid, step, offset };
                extent[i] = extent[i].min(axis.extent(size)?);
            }
            if let Some(first) = first {
                reg.extend_from_slice(
                    &u16::try_from(first + index)
                        .map_err(|_| invalid())?
                        .to_be_bytes(),
                );
                reg.extend_from_slice(&[sx, sy, ox, oy]);
            }
        }
        let dims = (
            u32::try_from(extent[0]).map_err(|_| invalid())?,
            u32::try_from(extent[1]).map_err(|_| invalid())?,
        );
        let n = depths.len();
        let has_alpha = if self.cmyk { n == 5 } else { n % 2 == 0 };
        if n > limit || (self.premultiplied && !has_alpha) {
            return Err(invalid());
        }
        let mut header = Vec::new();
        if first.is_some() {
            write_box(&mut header, b"creg", &reg)?;
        }
        let mut group = Vec::new();
        if self
            .binary_fraction_bits
            .is_some_and(|f| f.len() != n || self.floating_point)
        {
            return Err(invalid());
        }
        let binary = self.floating_point || self.binary_fraction_bits.is_some();
        // T.801 Tables M.14 and M.25. Extended enumerations require
        // reader feature flags in addition to the colour specification.
        let color = match (self.sycc, self.eycc, self.cmyk, self.cielab, n) {
            (false, false, false, Some(_), 3 | 4) if !self.per_color_exponents => 14,
            (false, false, false, Some(_), 6) if self.per_color_exponents => 14,
            (false, false, false, None, 1 | 2) => 17,
            (false, false, false, None, _) => 16,
            (true, false, false, None, 3 | 4) if !binary => 18,
            (false, true, false, None, 3 | 4) if !binary => {
                flags.insert(71);
                24
            }
            (false, false, true, None, 4 | 5) if !binary => {
                flags.insert(55);
                12
            }
            _ => return Err(invalid()),
        };

        let mut color = vec![1, 0, 0, 0, 0, 0, color];
        if let Some(lab) = self.cielab {
            match lab {
                JpxLab::Default => {
                    flags.insert(56);
                }
                JpxLab::Custom {
                    ranges,
                    offsets,
                    illuminant,
                } => {
                    flags.insert(57);
                    for (range, offset) in ranges.into_iter().zip(offsets) {
                        color.extend(range.to_be_bytes());
                        color.extend(offset.to_be_bytes());
                    }
                    color.extend(illuminant);
                }
            }
            use super::super::lab::Lab;
            let validate = if binary
                || self.fixed_point.is_some()
                || self.shared_exponent
                || self.per_color_exponents
            {
                Lab::formatted
            } else {
                Lab::new
            };
            validate(
                &color[7..],
                std::array::from_fn(|i| (depths[i] & 127) + 1),
                std::array::from_fn(|i| depths[i] & 128 != 0),
            )?;
        }
        write_box(&mut group, b"colr", &color)?;
        write_box(&mut header, b"cgrp", &group)?;
        if self.shared_exponent || self.per_color_exponents {
            let colors = match (self.shared_exponent, self.per_color_exponents, n) {
                (true, false, 2 | 4) => n - 1,
                (false, true, 2 | 6) => n / 2,
                _ => return Err(invalid()),
            };
            if self.alpha_codestream.is_some()
                || self.chroma_key.is_some()
                || self.premultiplied
                || self.sycc
                || self.eycc
                || self.cmyk
                || binary
                || self.fixed_point.is_some()
            {
                return Err(invalid());
            }
            // T.801 M.35bis and O.5.5. Shared exponents use association
            // zero. Individual exponents repeat their mantissa's association.
            flags.insert(82);
            let mut definitions = (n as u16).to_be_bytes().to_vec();
            let mut format = definitions.clone();
            for i in 0..n {
                let (association, code) = if i < colors {
                    (i as u8 + 1, 0x10)
                } else if self.shared_exponent {
                    (0, 0x20)
                } else {
                    ((i - colors) as u8 + 1, 0x20)
                };
                definitions.extend([0, i as u8, 0, 0, 0, association]);
                format.extend([0, i as u8, code, 0]);
            }
            write_box(&mut header, b"cdef", &definitions)?;
            write_box(&mut header, b"pxfm", &format)?;
        } else if let Some(key) = self.chroma_key {
            if has_alpha || key.len() != n {
                return Err(invalid());
            }
            // T.801 M.11.7.6 pads signed samples with their sign bit.
            let mut opacity = vec![2, n as u8];
            for (&value, &depth) in key.iter().zip(&depths) {
                let bits = (depth & 127) + 1;
                let signed = depth & 128 != 0 && !binary;
                let end = 1i64 << (bits - u8::from(signed));
                let start = if signed { -end } else { 0 };
                if !(start..end).contains(&value) {
                    return Err(invalid());
                }
                opacity
                    .extend_from_slice(&value.to_be_bytes()[8 - usize::from(bits.div_ceil(8))..]);
            }
            flags.insert(11);
            write_box(&mut header, b"opct", &opacity)?;
        } else if has_alpha {
            flags.insert(if self.premultiplied { 10 } else { 9 });
            write_box(&mut header, b"opct", &[u8::from(self.premultiplied)])?;
        }
        if self
            .fixed_point
            .is_some_and(|f| f.len() != n || binary || self.sycc || self.eycc || self.cmyk)
        {
            return Err(invalid());
        }
        if binary || self.fixed_point.is_some() {
            // T.801 Tables M.14 and M.35bis. Pixel formats use the
            // compositing layer channel order, including registered streams.
            flags.insert(if binary { 81 } else { 80 });
            let mut format = (n as u16).to_be_bytes().to_vec();
            for (i, depth) in depths.iter().enumerate() {
                let precision = (depth & 127) + 1;
                let code = if let Some(f) = self.fixed_point {
                    if precision > 38 || f[i] > precision {
                        return Err(invalid());
                    }
                    0x3000 | u16::from(f[i])
                } else if let Some(f) = self.binary_fraction_bits {
                    if precision > 38 || f[i] == 0 || f[i] > precision.saturating_sub(3) {
                        return Err(invalid());
                    }
                    0x4000 | u16::from(f[i])
                } else {
                    match precision {
                        16 => 0x400a,
                        32 => 0x4017,
                        _ => return Err(super::unsupported()),
                    }
                };
                format.extend_from_slice(&(i as u16).to_be_bytes());
                format.extend_from_slice(&code.to_be_bytes());
            }
            write_box(&mut header, b"pxfm", &format)?;
        }
        write_box(out, b"jplh", &header)?;
        Ok((dims, color))
    }

    fn oriented_size(&self, dims: (u32, u32)) -> (u32, u32) {
        let (w, h) = self.crop.map(|(_, _, w, h)| (w, h)).unwrap_or(dims);
        use JpxOrientation::*;
        match self.orientation {
            Rotate90 | Rotate270 | Transpose | Transverse => (h, w),
            _ => (w, h),
        }
    }

    fn instruction(
        &self,
        out: &mut Vec<u8>,
        next: u32,
        legacy_timing: bool,
        (width, height): (u32, u32),
    ) -> Result<(), CodecError> {
        let (x, y, w, h) = self.crop.unwrap_or((0, 0, width, height));
        let (dw, dh) = self
            .size
            .unwrap_or_else(|| self.oriented_size((width, height)));
        if w == 0
            || h == 0
            || w > width.saturating_sub(x)
            || h > height.saturating_sub(y)
            || dw == 0
            || dh == 0
        {
            return Err(invalid());
        }
        // One instruction per set allows an exact millisecond tick per draw.
        let (tick, life) = match self.duration {
            None => (1, 0x7fff_ffffu32),
            Some(t) if t.is_zero() && self.persist => (1, 0),
            Some(t) if !t.is_zero() && t.subsec_nanos() % 1_000_000 == 0 => {
                (u32::try_from(t.as_millis()).map_err(|_| invalid())?, 1)
            }
            _ => return Err(invalid()),
        };
        // T.801 (08/2023), Tables M.38 and M.40. Without LIFE,
        // persistence defaults to true and TICK must be zero.
        let timed = life != 0 || next != 0;
        let mut body = vec![0, 3, 0, 0];
        for v in [
            if timed { tick } else { 0 },
            self.offset.0,
            self.offset.1,
            dw,
            dh,
        ] {
            body.extend_from_slice(&v.to_be_bytes());
        }
        if timed {
            body[1] |= if legacy_timing { 0x04 } else { 0x08 };
            let timing = life | (u32::from(self.persist) << 31);
            body.extend_from_slice(&timing.to_be_bytes());
            body.extend_from_slice(&next.to_be_bytes());
        }
        if self.crop.is_some() {
            body[1] |= 0x20;
            for v in [x, y, w, h] {
                body.extend_from_slice(&v.to_be_bytes());
            }
        }
        if self.orientation != JpxOrientation::Identity {
            body[1] |= 0x40;
            body.extend_from_slice(&(self.orientation as u32).to_be_bytes());
        }
        write_box(out, b"inst", &body)
    }
}

/// Package raw codestreams into a JPX still composition or animation.
/// The canvas starts transparent. Each layer draws with source-over.
/// A zero-duration final draw produces a still. `repetitions` is the number
/// of additional passes (0–254), or None to loop indefinitely.
/// Headers and instructions are checked before writing. Entropy data is copied
/// unchanged and must already be valid. HT codestreams are signalled
/// through reader requirement 86. For decoding, set DecodeOptions'
/// high_throughput flag to match the selected layer's streams.
pub fn encode_jpx(
    layers: &[JpxLayer<'_>],
    width: u32,
    height: u32,
    repetitions: Option<u8>,
    writer: &mut dyn Write,
) -> Result<(), CodecError> {
    write_composition(layers, width, height, repetitions, false, writer)
}

/// Encode for readers that use the LIFE flag from T.801 (2002) Table M.38.
/// This changes the timing flag from 0x08 to 0x04 and excludes rotations
/// and reflections. Use [encode_jpx] for the current instruction layout.
pub fn encode_jpx_legacy_timing(
    layers: &[JpxLayer<'_>],
    width: u32,
    height: u32,
    repetitions: Option<u8>,
    writer: &mut dyn Write,
) -> Result<(), CodecError> {
    if layers
        .iter()
        .any(|layer| layer.orientation != JpxOrientation::Identity)
    {
        return Err(invalid());
    }
    write_composition(layers, width, height, repetitions, true, writer)
}

fn write_composition(
    layers: &[JpxLayer<'_>],
    width: u32,
    height: u32,
    repetitions: Option<u8>,
    legacy_timing: bool,
    writer: &mut dyn Write,
) -> Result<(), CodecError> {
    if layers.is_empty() || width == 0 || height == 0 || repetitions == Some(255) {
        return Err(invalid());
    }
    let registered = layers
        .iter()
        .any(|l| l.alpha_codestream.is_some() || l.registration.is_some());
    let mut next = vec![0u32; layers.len()];
    for (i, draw) in layers.iter().enumerate() {
        if let Some(prev) = draw.previous {
            if prev >= i
                || next[prev] != 0
                || !draw.codestream.is_empty()
                || draw.alpha_codestream.is_some()
                || draw.chroma_key.is_some()
                || draw.registration.is_some()
                || draw.premultiplied
                || draw.fixed_point.is_some()
                || draw.shared_exponent
                || draw.per_color_exponents
                || draw.binary_fraction_bits.is_some()
                || draw.floating_point
                || draw.sycc
                || draw.eycc
                || draw.cmyk
                || draw.cielab.is_some()
            {
                return Err(invalid());
            }
            next[prev] = u32::try_from(i - prev).map_err(|_| invalid())?;
        }
    }
    // T.801 (08/2023) M.11.1 forbids signalling deprecated features,
    // including flag 12 for contiguous codestreams.
    let mut flags = BTreeSet::new();
    let mut first_color = None;
    let mut dimensions = Vec::with_capacity(layers.len());
    let mut streams = Vec::new();
    if layers.iter().filter(|l| l.previous.is_none()).count() > 1 {
        flags.insert(2);
    }
    let mut headers = Vec::new();
    let mut comp = Vec::new();
    let mut canvas = height.to_be_bytes().to_vec();
    canvas.extend_from_slice(&width.to_be_bytes());
    canvas.push(repetitions.unwrap_or(255));
    write_box(&mut comp, b"copt", &canvas)?;
    let mut scaled = false;
    let mut animated = false;
    for (layer, distance) in layers.iter().zip(next) {
        let dims = if let Some(prev) = layer.previous {
            dimensions[prev]
        } else {
            let (dims, color) = layer.headers(
                &mut headers,
                &mut flags,
                registered.then_some(streams.len()),
            )?;
            if *first_color.get_or_insert_with(|| color.clone()) != color {
                flags.insert(23);
            }
            if let Some((_, sources)) = layer.registration {
                streams.extend(sources.iter().map(|s| s.codestream));
            } else {
                streams.push(layer.codestream);
                streams.extend(layer.alpha_codestream);
            }
            dims
        };
        dimensions.push(dims);
        layer.instruction(&mut comp, distance, legacy_timing, dims)?;
        let source = layer.oriented_size(dims);
        scaled |= layer.size.is_some_and(|size| size != source);
        animated |= layer.duration != Some(Duration::ZERO);
    }
    let first = &layers[0];
    let source = first.oriented_size(dimensions[0]);
    let size = first.size.unwrap_or(source);
    let partial = first.offset != (0, 0) || size.0 < width || size.1 < height;
    if first.orientation != JpxOrientation::Identity
        || layers.len() > 1
        || partial
        || first.crop.is_some()
        || scaled
        || size != (width, height)
    {
        flags.insert(17);
    }
    if animated {
        flags.insert(25);
        if partial {
            flags.insert(26);
        }
        if layers.iter().any(|l| l.previous.is_some()) {
            flags.insert(28);
        }
        if layers.iter().any(|l| !l.persist) {
            flags.insert(30);
        }
    }
    if scaled {
        flags.insert(33);
    }
    // Default image fields come from the first codestream. Explicit
    // codestream and layer headers still override these defaults.
    let (_, first_header) = super::next_box(&mut headers.as_slice())?;
    let mut defaults = first_header.to_vec();
    let color = first_color.ok_or_else(invalid)?;
    write_box(&mut defaults, b"colr", &color)?;
    length(&comp)?;
    writer.write_all(SIGNATURE)?;
    write_box(writer, b"ftyp", b"jpx \0\0\0\0jpx ")?;
    write_box(writer, b"rreq", &requirements(flags))?;
    write_box(writer, b"jp2h", &defaults)?;
    writer.write_all(&headers)?;
    write_box(writer, b"comp", &comp)?;
    for stream in streams {
        write_box(writer, b"jp2c", stream)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(bits: u8) -> Vec<u8> {
        let opts = crate::Jpeg2kOptions {
            precision: bits,
            num_decomp_levels: 0,
            ..Default::default()
        };
        let mut data = Vec::new();
        crate::encode_gray64(&[1], 1, 1, &opts, &mut data).unwrap();
        data
    }

    #[test]
    fn lab_defaults_and_explicit_parameters_match_both_headers() {
        let data = stream(8);
        let sources = [JpxSource {
            codestream: &data,
            step: (1, 1),
            offset: (0, 0),
        }; 4];
        let custom = JpxLab::Custom {
            ranges: [100, 255, 255],
            offsets: [0, 128, 128],
            illuminant: *b"\0D65",
        };
        for (lab, flag, n) in [(JpxLab::Default, 56, 3), (custom, 57, 4)] {
            let mut layer = JpxLayer::registered((1, 1), &sources[..n]);
            layer.cielab = Some(lab);
            if n == 3 {
                layer.chroma_key = Some(&[0, 128, 96]);
            }
            let mut flags = BTreeSet::new();
            layer.headers(&mut Vec::new(), &mut flags, Some(0)).unwrap();
            assert!(flags.contains(&flag));
            assert!(flags.contains(&(if n == 3 { 11 } else { 9 })));
            let mut out = Vec::new();
            encode_jpx(&[layer], 1, 1, None, &mut out).unwrap();
            let mut expected = vec![1, 0, 0, 0, 0, 0, 14];
            if n == 4 {
                for v in [100u32, 0, 255, 128, 255, 128, 0x443635] {
                    expected.extend(v.to_be_bytes());
                }
            }
            let mut colr = Vec::new();
            write_box(&mut colr, b"colr", &expected).unwrap();
            assert_eq!(out.windows(colr.len()).filter(|w| *w == colr).count(), 2);
            layer.eycc = true;
            assert!(encode_jpx(&[layer], 1, 1, None, &mut Vec::new()).is_err());
        }
    }

    #[test]
    fn lab_reports_pixel_format_and_rejects_conflicting_modes() {
        let data = stream(16);
        let sources = [JpxSource {
            codestream: &data,
            step: (1, 1),
            offset: (0, 0),
        }; 6];
        for (n, flag) in [(3, 80), (3, 81), (4, 81), (4, 82), (6, 82)] {
            let mut layer = JpxLayer::registered((1, 1), &sources[..n]);
            layer.cielab = Some(JpxLab::Default);
            match (n, flag) {
                (_, 80) => layer.fixed_point = Some(&[12; 3]),
                (3, 81) => layer.floating_point = true,
                (_, 81) => layer.binary_fraction_bits = Some(&[10; 4]),
                (4, _) => layer.shared_exponent = true,
                _ => layer.per_color_exponents = true,
            }
            let mut flags = BTreeSet::new();
            layer.headers(&mut Vec::new(), &mut flags, Some(0)).unwrap();
            assert!(flags.contains(&56) && flags.contains(&flag));
            assert_eq!(flags.contains(&9), n == 4 && flag == 81);
            if flag == 80 {
                layer.floating_point = true;
            } else {
                layer.fixed_point = Some(&[12; 6][..n]);
            }
            let mut out = vec![];
            assert!(encode_jpx(&[layer], 1, 1, None, &mut out).is_err());
            assert!(out.is_empty());
        }
    }

    #[test]
    fn fixed_point_headers_include_separate_alpha_precision() {
        let gray = stream(32);
        let alpha = stream(8);
        let mut layer = JpxLayer::new(&gray);
        layer.alpha_codestream = Some(&alpha);
        layer.premultiplied = true;
        layer.fixed_point = Some(&[32, 7]);
        let mut flags = BTreeSet::new();
        let mut headers = Vec::new();
        layer.headers(&mut headers, &mut flags, Some(0)).unwrap();
        assert!(flags.contains(&80));
        assert!(!flags.contains(&81));
        assert!(headers.ends_with(b"pxfm\x00\x02\x00\x00\x30\x20\x00\x01\x30\x07"));
    }

    #[test]
    fn fixed_point_rejects_invalid_combinations_before_output() {
        let gray = stream(8);
        let mut layer = JpxLayer::new(&gray);
        layer.fixed_point = Some(&[8]);
        let mut reuse = JpxLayer::reuse(0);
        reuse.fixed_point = Some(&[8]);
        let mut out = Vec::new();
        assert!(encode_jpx(&[layer, reuse], 1, 1, None, &mut out).is_err());
        for bad in [
            JpxLayer {
                floating_point: true,
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[9]),
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[]),
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[1, 2]),
                ..layer
            },
        ] {
            assert!(encode_jpx(&[bad], 1, 1, None, &mut out).is_err());
        }
        assert!(out.is_empty());
    }

    #[test]
    fn exponent_channels_have_shared_or_matching_color_associations() {
        let data = stream(8);
        let sources = [JpxSource {
            codestream: &data,
            step: (1, 1),
            offset: (0, 0),
        }; 6];
        for (n, colors, shared) in [(2, 1, true), (4, 3, true), (2, 1, false), (6, 3, false)] {
            let mut layer = JpxLayer::registered((1, 1), &sources[..n]);
            layer.shared_exponent = shared;
            layer.per_color_exponents = !shared;
            let mut flags = BTreeSet::new();
            let mut headers = Vec::new();
            layer.headers(&mut headers, &mut flags, Some(0)).unwrap();
            assert!(flags.contains(&82));
            assert!(!flags.contains(&9));
            assert!(!headers.windows(4).any(|w| w == b"opct"));
            let cdef = headers.windows(4).position(|w| w == b"cdef").unwrap() + 6;
            let format = headers.windows(4).position(|w| w == b"pxfm").unwrap() + 6;
            for i in 0..n {
                let c = cdef + 6 * i;
                let f = format + 4 * i;
                let association = if shared && i >= colors {
                    0
                } else {
                    (i % colors + 1) as u8
                };
                assert_eq!(headers[c..c + 6], [0, i as u8, 0, 0, 0, association]);
                assert_eq!(
                    headers[f..f + 4],
                    [0, i as u8, if i < colors { 16 } else { 32 }, 0]
                );
            }
        }
    }

    #[test]
    fn invalid_per_color_exponents_fail_before_writing() {
        let data = stream(8);
        let sources = [JpxSource {
            codestream: &data,
            step: (1, 1),
            offset: (0, 0),
        }; 7];
        let mut out = Vec::new();
        for n in [1, 3, 4, 5, 7] {
            let mut bad = JpxLayer::registered((1, 1), &sources[..n]);
            bad.per_color_exponents = true;
            assert!(encode_jpx(&[bad], 1, 1, None, &mut out).is_err());
        }
        let mut layer = JpxLayer::registered((1, 1), &sources[..2]);
        layer.per_color_exponents = true;
        for bad in [
            JpxLayer::registered((1, 1), &sources[..6]),
            JpxLayer {
                shared_exponent: true,
                ..layer
            },
            JpxLayer {
                premultiplied: true,
                ..layer
            },
            JpxLayer {
                chroma_key: Some(&[1]),
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[1, 1]),
                ..layer
            },
            JpxLayer {
                binary_fraction_bits: Some(&[3, 3]),
                ..layer
            },
            JpxLayer {
                floating_point: true,
                ..layer
            },
            JpxLayer {
                sycc: true,
                ..layer
            },
            JpxLayer {
                alpha_codestream: Some(&data),
                per_color_exponents: true,
                ..JpxLayer::new(&data)
            },
        ] {
            assert!(encode_jpx(&[bad], 1, 1, None, &mut out).is_err());
        }
        let mut reuse = JpxLayer::reuse(0);
        reuse.per_color_exponents = true;
        assert!(encode_jpx(&[layer, reuse], 1, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn invalid_shared_exponent_layers_fail_before_writing() {
        let data = stream(8);
        let sources = [JpxSource {
            codestream: &data,
            step: (1, 1),
            offset: (0, 0),
        }; 4];
        let mut layer = JpxLayer::registered((1, 1), &sources);
        layer.shared_exponent = true;
        let mut out = Vec::new();
        for bad in [
            JpxLayer {
                shared_exponent: true,
                ..JpxLayer::new(&data)
            },
            JpxLayer {
                shared_exponent: true,
                alpha_codestream: Some(&data),
                ..JpxLayer::new(&data)
            },
            JpxLayer {
                premultiplied: true,
                ..layer
            },
            JpxLayer {
                chroma_key: Some(&[1, 2, 3]),
                ..layer
            },
            JpxLayer {
                sycc: true,
                ..layer
            },
            JpxLayer {
                floating_point: true,
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[4; 4]),
                ..layer
            },
        ] {
            assert!(encode_jpx(&[bad], 1, 1, None, &mut out).is_err());
        }
        let reuse = JpxLayer {
            shared_exponent: true,
            ..JpxLayer::reuse(0)
        };
        assert!(encode_jpx(&[layer, reuse], 1, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn custom_binary_formats_and_raw_keys() {
        let gray = stream(38);
        let alpha = stream(4);
        let mut layer = JpxLayer::new(&gray);
        layer.binary_fraction_bits = Some(&[35]);
        layer.chroma_key = Some(&[1 << 37]);
        let mut flags = BTreeSet::new();
        let mut headers = Vec::new();
        layer.headers(&mut headers, &mut flags, None).unwrap();
        assert!(flags.contains(&81));
        assert!(headers.ends_with(
            b"opct\x02\x01\x20\x00\x00\x00\x00\x00\x00\x00\x0epxfm\x00\x01\x00\x00\x40\x23"
        ));
        layer.chroma_key = None;
        layer.alpha_codestream = Some(&alpha);
        layer.binary_fraction_bits = Some(&[32, 1]);
        headers.clear();
        layer.headers(&mut headers, &mut flags, Some(0)).unwrap();
        assert!(headers.ends_with(b"pxfm\x00\x02\x00\x00\x40\x20\x00\x01\x40\x01"));
    }

    #[test]
    fn rejects_invalid_custom_binary_formats_before_output() {
        let gray = stream(16);
        let mut layer = JpxLayer::new(&gray);
        layer.binary_fraction_bits = Some(&[7]);
        let mut out = Vec::new();
        for bad in [
            JpxLayer {
                binary_fraction_bits: Some(&[]),
                ..layer
            },
            JpxLayer {
                binary_fraction_bits: Some(&[0]),
                ..layer
            },
            JpxLayer {
                binary_fraction_bits: Some(&[14]),
                ..layer
            },
            JpxLayer {
                binary_fraction_bits: Some(&[255]),
                ..layer
            },
            JpxLayer {
                floating_point: true,
                ..layer
            },
            JpxLayer {
                fixed_point: Some(&[4]),
                ..layer
            },
            JpxLayer {
                chroma_key: Some(&[-1]),
                ..layer
            },
            JpxLayer {
                shared_exponent: true,
                alpha_codestream: Some(&gray),
                binary_fraction_bits: Some(&[4, 4]),
                ..layer
            },
        ] {
            assert!(encode_jpx(&[bad], 1, 1, None, &mut out).is_err());
        }
        let reuse = JpxLayer {
            binary_fraction_bits: Some(&[7]),
            ..JpxLayer::reuse(0)
        };
        assert!(encode_jpx(&[layer, reuse], 1, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }
}
