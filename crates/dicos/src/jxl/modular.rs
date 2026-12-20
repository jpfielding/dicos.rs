//! JPEG XL Modular (ISO/IEC 18181-1). Independent 256 × 256 groups share
//! one predictor and one prefix histogram for integer residuals.
use super::{invalid, sample_count, CodecError, JpegXlAnimation, JpegXlFrameInfo};
use super::{
    JpegXlBitDepth as Depth, JpegXlExtraChannel as Info, JpegXlExtraChannelType as Channel,
};
use crate::img::Image;
use std::{cmp::Reverse, collections::BinaryHeap};

// HybridUint literal tokens are the bit length of the zigzag word.
// Binary32 samples can use every token up to and including 32.
const REPEAT: usize = 33;
const MIN_RUN: u32 = 7;
// Runs never cross a 256 × 256 channel boundary, so 16 bits suffice.
const SYMBOLS: usize = REPEAT + 17;

#[derive(Default, Clone, Copy)]
struct Code {
    len: u32,
    word: u32,
}

fn huffman(hist: &[u32; SYMBOLS]) -> [Code; SYMBOLS] {
    let mut floor = 1u64;
    loop {
        let mut codes = [Code::default(); SYMBOLS];
        // Each mask identifies the leaves below a node.
        let mut heap = BinaryHeap::new();
        for (i, &freq) in hist.iter().enumerate() {
            if freq != 0 {
                heap.push(Reverse((u64::from(freq).max(floor), 1u64 << i)));
            }
        }
        while heap.len() > 1 {
            let Reverse((a, left)) = heap.pop().unwrap();
            let Reverse((b, right)) = heap.pop().unwrap();
            for (i, code) in codes.iter_mut().enumerate() {
                if (left | right) & (1 << i) != 0 {
                    code.len += 1;
                }
            }
            heap.push(Reverse((a + b, left | right)));
        }
        // Rebalance rare symbols if the tree exceeds the JXL length limit.
        if codes.iter().any(|c| c.len > 15) {
            floor *= 2;
            continue;
        }
        let mut next = 0u32;
        for len in 1..=15 {
            next <<= 1;
            for code in &mut codes {
                if code.len == len {
                    code.word = next.reverse_bits() >> (32 - len);
                    next += 1;
                }
            }
        }
        return codes;
    }
}

#[derive(Clone, Copy)]
enum Extras<'a> {
    Shared(&'a [Channel]),
    Explicit(&'a [Info]),
}

impl Extras<'_> {
    fn len(self) -> usize {
        match self {
            Self::Shared(types) => types.len(),
            Self::Explicit(info) => info.len(),
        }
    }
}

fn depth_fields(depth: Depth) -> Result<(u16, u16), CodecError> {
    let bits = u16::try_from(depth.bits_per_sample()).map_err(|_| invalid())?;
    match depth {
        Depth::IntegerSample { .. } if (1..=24).contains(&bits) => Ok((bits, 0)),
        Depth::IntegerSample { .. } => Err(invalid()),
        Depth::FloatSample { exp_bits, .. } => {
            let exp = u16::try_from(exp_bits).map_err(|_| invalid())?;
            check_float_depth(bits, exp)?;
            Ok((bits, exp))
        }
    }
}

#[derive(Clone, Copy)]
struct Layout<'a> {
    options: JpegXlModularOptions<'a>,
    colors: usize,
    extras: Extras<'a>,
    exp_bits: u16,
    up_shift: u32,
    nearest_mask: u32,
}

impl<'a> Layout<'a> {
    // Custom weights live in the image header. Collect the union of
    // frame and extra-channel factors before emitting any frame.
    fn nearest(&mut self, factors: impl Iterator<Item = u32>) -> Result<(), CodecError> {
        let mut smallest = 3;
        let mask = |shift: u32| (1u32 << shift) >> 1;
        for factor in factors {
            if !matches!(factor, 1 | 2 | 4 | 8) {
                return Err(invalid());
            }
            let shift = factor.trailing_zeros();
            smallest = smallest.min(shift);
            self.nearest_mask |= mask(shift);
        }
        // Each extra uses max(frame shift, channel shift). Its own shift
        // contributes a new kernel only when a finer frame exists.
        if let Extras::Explicit(extras) = self.extras {
            for extra in extras {
                if extra.dim_shift > smallest {
                    self.nearest_mask |= mask(extra.dim_shift);
                }
            }
        }
        Ok(())
    }

    fn depth(self, bits: u16, c: usize) -> (u16, u16) {
        if let Extras::Explicit(info) = self.extras {
            if c >= self.colors {
                // Layout::planar validated each descriptor.
                let depth = info[c - self.colors].bit_depth;
                let exp = match depth {
                    Depth::IntegerSample { .. } => 0,
                    Depth::FloatSample { exp_bits, .. } => exp_bits as u16,
                };
                return (depth.bits_per_sample() as u16, exp);
            }
        }
        (bits, self.exp_bits)
    }

    // IEEE addition of -0 preserves both signs of zero.
    fn additive_identity(self, bits: u16, c: usize) -> u32 {
        let (depth, exp) = self.depth(bits, c);
        if exp == 0 {
            0
        } else {
            1 << (depth - 1)
        }
    }

    fn unit(self, bits: u16, c: usize) -> u32 {
        let (depth, exp) = self.depth(bits, c);
        if exp == 0 {
            u32::MAX >> (32 - depth)
        } else {
            ((1u32 << (exp - 1)) - 1) << (depth - exp - 1)
        }
    }

    fn shift(self, c: usize) -> u32 {
        self.dim_shift(c).saturating_sub(self.up_shift)
    }

    fn dim_shift(self, c: usize) -> u32 {
        match self.extras {
            Extras::Explicit(info) if c >= self.colors => info[c - self.colors].dim_shift,
            _ => 0,
        }
    }

    fn plane_size(self, w: u32, h: u32, c: usize) -> (u32, u32) {
        let factor = 1 << self.shift(c);
        (w.div_ceil(factor), h.div_ceil(factor))
    }

    fn dimensions<T: Copy>(self, planes: &[Image<T>]) -> Option<(u32, u32)> {
        let first = planes.first()?;
        let (w, h) = (first.width(), first.height());
        (planes.len() == self.colors + self.extras.len()
            && planes
                .iter()
                .enumerate()
                .all(|(c, p)| (p.width(), p.height()) == self.plane_size(w, h, c)))
        .then_some((w, h))
    }

    fn wide(self, bits: u16) -> bool {
        (0..self.colors + self.extras.len()).any(|c| {
            let (bits, exp) = self.depth(bits, c);
            bits > 12 || exp != 0
        })
    }

    fn valid_sample(self, bits: u16, c: usize, word: u32) -> bool {
        let (bits, exp_bits) = self.depth(bits, c);
        if bits < 32 && word >= 1 << bits {
            return false;
        }
        if exp_bits == 0 {
            return true;
        }
        let mask = ((1u32 << exp_bits) - 1) << (bits - exp_bits - 1);
        word & mask != mask
    }

    fn planar(channels: usize, extras: Extras<'a>) -> Result<Self, CodecError> {
        let colors = channels.checked_sub(extras.len()).ok_or_else(invalid)?;
        if !matches!(colors, 1 | 3) || extras.len() > 256 {
            return Err(CodecError::InvalidData(
                "invalid JPEG XL planar layout".into(),
            ));
        }
        if let Extras::Explicit(info) = extras {
            for ec in info {
                depth_fields(ec.bit_depth)?;
                if ec.dim_shift > 3 || ec.name.len() > 1071 {
                    return Err(CodecError::InvalidData(
                        "expected JPEG XL extra channel shifts 0–3 and names up to 1071 bytes"
                            .into(),
                    ));
                }
            }
        }
        Ok(Self {
            colors,
            extras,
            options: Default::default(),
            exp_bits: 0,
            up_shift: 0,
            nearest_mask: 0,
        })
    }
}

impl Layout<'static> {
    fn interleaved(channels: usize) -> Self {
        let colors = if channels >= 3 { 3 } else { 1 };
        let extras: &[Channel] = if channels == colors {
            &[]
        } else {
            &[Channel::Alpha {
                alpha_associated: false,
            }]
        };
        Self {
            colors,
            extras: Extras::Shared(extras),
            options: Default::default(),
            exp_bits: 0,
            up_shift: 0,
            nearest_mask: 0,
        }
    }
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    pending: u64,
    used: u32,
}

impl Bits {
    fn put(&mut self, n: u32, value: u32) {
        debug_assert!(n <= 32 && u64::from(value) < (1u64 << n));
        self.pending |= u64::from(value) << self.used;
        self.used += n;
        while self.used >= 8 {
            self.bytes.push(self.pending as u8);
            self.pending >>= 8;
            self.used -= 8;
        }
    }
    fn prefix_lengths(&mut self, codes: &[Code]) {
        self.put(2, 0);
        // Four-bit canonical codes for lengths 0..15. No repeats.
        for symbol in [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
            self.put(2, u32::from(symbol < 16));
        }
        let last = codes.iter().rposition(|c| c.len != 0).unwrap();
        for code in &codes[..=last] {
            self.put(4, code.len.reverse_bits() >> 28);
        }
    }
    fn align(&mut self) {
        self.put((8 - self.used) % 8, 0);
    }

    fn size(&mut self, size: u32) {
        let (selector, n) = match size {
            1..=512 => (0, 9),
            513..=8192 => (1, 13),
            8193..=262144 => (2, 18),
            _ => (3, 30),
        };
        self.put(2, selector);
        self.put(n, size - 1);
    }

    fn bit_depth(&mut self, bits: u16, exp_bits: u16) {
        self.put(1, u32::from(exp_bits != 0));
        let selector = match (exp_bits, bits) {
            (0, _) => 3,
            (_, 32) => 0,
            (_, 16) => 1,
            (_, 24) => 2,
            _ => 3,
        };
        self.put(2, selector);
        if selector == 3 {
            self.put(6, u32::from(bits - 1));
        }
        if exp_bits != 0 {
            self.put(4, u32::from(exp_bits - 1));
        }
    }

    fn extra(
        &mut self,
        channel: Channel,
        bits: u16,
        exp_bits: u16,
        name: &str,
        shift: u32,
    ) -> Result<(), CodecError> {
        use Channel::*;
        let id = match channel {
            Alpha { .. } => 0,
            Depth => 1,
            SpotColour { .. } => 2,
            SelectionMask => 3,
            Cfa { .. } => 5,
            Thermal => 6,
            Optional => 16,
            Black => 4,
            NonOptional => {
                return Err(CodecError::Unsupported(
                    "reserved JPEG XL extra channel".into(),
                ))
            }
        };
        self.put(1, 0); // explicit channel description
        self.small_enum(id);
        self.bit_depth(bits, exp_bits);
        match shift {
            0 => self.put(2, 0),
            3 => self.put(2, 1),
            _ => {
                self.put(2, 3);
                self.put(3, shift - 1);
            }
        }
        self.name(name);
        match channel {
            Alpha { alpha_associated } => self.put(1, u32::from(alpha_associated)),
            SpotColour {
                red,
                green,
                blue,
                solidity,
            } => {
                for v in [red, green, blue, solidity] {
                    let half = half::f16::from_f32(v);
                    if !half.is_finite() {
                        return Err(CodecError::InvalidData("invalid JPEG XL spot color".into()));
                    }
                    self.put(16, u32::from(half.to_bits()));
                }
            }
            Cfa { cfa_channel } => {
                let (selector, base, n) = match cfa_channel {
                    0..=3 => (1, 0, 2),
                    4..=18 => (2, 3, 4),
                    19..=274 => (3, 19, 8),
                    _ => {
                        return Err(CodecError::InvalidData(
                            "JPEG XL CFA index exceeds 274".into(),
                        ))
                    }
                };
                self.put(2, selector);
                self.put(n, cfa_channel - base);
            }
            _ => {}
        }
        Ok(())
    }

    fn name(&mut self, name: &str) {
        let len = name.len() as u32;
        match len {
            0 => self.put(2, 0),
            1..=15 => {
                self.put(2, 1);
                self.put(4, len);
            }
            16..=47 => {
                self.put(2, 2);
                self.put(5, len - 16);
            }
            _ => {
                self.put(2, 3);
                self.put(10, len - 48);
            }
        }
        for byte in name.bytes() {
            self.put(8, u32::from(byte));
        }
    }

    fn small_enum(&mut self, n: u32) {
        if n < 2 {
            self.put(2, n);
        } else {
            self.put(2, 2);
            self.put(4, n - 2);
        }
    }

    fn header(
        &mut self,
        w: u32,
        h: u32,
        bits: u16,
        layout: Layout<'_>,
        animation: Option<(JpegXlAnimation, bool)>,
    ) -> Result<(), CodecError> {
        self.put(16, 0x0aff);
        self.put(1, 0); // explicit dimensions
        self.size(h);
        self.put(3, 0);
        self.size(w);
        self.put(1, 0); // explicit metadata
        let options = layout.options;
        let extra = animation.is_some()
            || options.orientation != 1
            || options.intrinsic_size.is_some()
            || options.preview.is_some()
            || options.tone_mapping.is_some();
        self.put(1, u32::from(extra));
        if extra {
            if !(1..=8).contains(&options.orientation) {
                return Err(invalid());
            }
            self.put(3, options.orientation - 1);
            self.put(1, u32::from(options.intrinsic_size.is_some()));
            if let Some((width, height)) = options.intrinsic_size {
                if !(1..=1 << 30).contains(&width) || !(1..=1 << 30).contains(&height) {
                    return Err(invalid());
                }
                self.put(1, 0);
                self.size(height);
                self.put(3, 0);
                self.size(width);
            }
            self.put(1, u32::from(options.preview.is_some()));
            if let Some(planes) = options.preview {
                let (pw, ph) = validate_planes(planes, layout, bits, std::convert::identity)?;
                self.put(1, 0);
                self.preview_size(ph)?;
                self.put(3, 0);
                self.preview_size(pw)?;
            }
            self.put(1, u32::from(animation.is_some()));
        }
        if let Some((timing, timecodes)) = animation {
            // Full-width time base, without rounding fractional frame rates.
            self.put(2, 3);
            self.put(30, timing.ticks_per_second_numerator - 1);
            self.put(2, 3);
            self.put(10, timing.ticks_per_second_denominator - 1);
            self.put(2, 3);
            self.put(32, timing.loop_count);
            self.put(1, u32::from(timecodes));
        }
        self.bit_depth(bits, layout.exp_bits);
        self.put(1, u32::from(!layout.wide(bits)));
        let count = layout.extras.len() as u32;
        if count <= 17 {
            self.small_enum(count);
        } else {
            self.put(2, 3);
            self.put(12, count - 1);
        }
        for i in 0..layout.extras.len() {
            let (channel, name) = match layout.extras {
                Extras::Shared(types) => (types[i], ""),
                Extras::Explicit(info) => (info[i].ty, info[i].name.as_str()),
            };
            let (depth, exp) = layout.depth(bits, layout.colors + i);
            if matches!(channel, Channel::Black) && layout.options.icc.is_none() {
                return Err(CodecError::Unsupported(
                    "JPEG XL black requires a CMYK profile".into(),
                ));
            }
            self.extra(channel, depth, exp, name, layout.shift(layout.colors + i))?;
        }
        self.put(1, 0); // no XYB
        if layout.options.icc.is_some() {
            self.put(2, 2); // explicit color, embedded ICC
            self.put(2, u32::from(layout.colors == 1));
        } else if let Some(color) = options.color_encoding {
            self.color_fields(color)?;
        } else if layout.colors == 3 {
            self.put(1, 1); // sRGB
        } else {
            self.color_fields(&jxl_color::EnumColourEncoding::gray_srgb(
                jxl_color::RenderingIntent::Relative,
            ))?;
        }
        if extra {
            self.tone(options.tone_mapping)?;
        }
        self.put(2, 0); // no extensions
        let mask = layout.nearest_mask;
        self.put(1, u32::from(mask == 0)); // default transform data
        if mask != 0 {
            self.put(3, mask);
        }
        for shift in 1..=3 {
            if mask & (1 << (shift - 1)) == 0 {
                continue;
            }
            // The upper triangle packs the 5x5 filters for a quadrant of
            // output phases. Select only the center tap in every filter.
            let side = 5 << (shift - 1);
            for y in 0..side {
                for x in y..side {
                    let center = x % 5 == 2 && y % 5 == 2;
                    self.put(16, if center { 0x3c00 } else { 0 }); // binary16
                }
            }
        }
        if let Some(profile) = layout.options.icc {
            self.icc(profile)?;
        }
        self.align();
        if let Some(planes) = options.preview {
            let frame = animation.map(|(_, timecodes)| (LayerHeader::default(), timecodes));
            self.frame_header(layout, frame, None, true);
            let sample = |i: usize| planes[i % planes.len()].data()[i / planes.len()];
            let body = Modular::lossless(bits).frame(
                planes[0].width(),
                planes[0].height(),
                layout,
                sample,
                self,
            );
            self.bytes.extend(body);
        }
        Ok(())
    }

    fn preview_size(&mut self, size: u32) -> Result<(), CodecError> {
        let (selector, base, bits) = match size {
            1..=64 => (0, 1, 6),
            65..=320 => (1, 65, 8),
            321..=1344 => (2, 321, 10),
            1345..=5440 => (3, 1345, 12),
            _ => return Err(invalid()),
        };
        self.put(2, selector);
        self.put(bits, size - base);
        Ok(())
    }

    fn crop_field(&mut self, value: u32) {
        let (selector, base, n) = match value {
            0..256 => (0, 0, 8),
            256..2304 => (1, 256, 11),
            2304..18688 => (2, 2304, 14),
            _ => (3, 18688, 30),
        };
        self.put(2, selector);
        self.put(n, value - base);
    }

    fn append_frame(&mut self, frame: &[u8]) -> Result<(), CodecError> {
        if self.bytes.len() + frame.len() > super::LIMIT {
            return Err(CodecError::InvalidData(
                "JPEG XL animation exceeds size limit".into(),
            ));
        }
        self.bytes.extend_from_slice(frame);
        Ok(())
    }

    fn frame_header(
        &mut self,
        layout: Layout<'_>,
        frame: Option<(LayerHeader<'_>, bool)>,
        canvas: Option<(u32, u32)>,
        last: bool,
    ) {
        let layer = frame.unwrap_or_default().0;
        let reference_only = layer.reference_only
            && !last
            && layer.info.duration_ticks == 0
            && layer.origin == (0, 0)
            && canvas.is_some_and(|size| layer.covers(size))
            && layer.blend == JpegXlBlend::Replace
            && !layer.mixed()
            && layer.neutral.is_none();
        self.put(4, if reference_only { 12 } else { 8 }); // Modular, ReferenceOnly or regular
        self.put(3, 0); // no flags or YCbCr
        self.put(2, layout.up_shift);
        for i in 0..layout.extras.len() {
            let shift = layout.dim_shift(layout.colors + i);
            self.put(2, layout.up_shift.saturating_sub(shift));
        }
        self.put(2, 1); // 256-pixel groups
        if !reference_only {
            self.put(2, 0); // one pass
        }
        let (x, y) = layer.origin;
        let (w, h) = layer.size;
        let crop = canvas.is_some_and(|size| (w, h) != size || (x, y) != (0, 0));
        self.put(1, u32::from(crop));
        if crop {
            if !reference_only {
                for offset in [x, y] {
                    self.crop_field(((offset << 1) ^ (offset >> 31)) as u32);
                }
            }
            self.crop_field(w);
            self.crop_field(h);
        }
        if reference_only {
            // ReferenceOnly omits offsets, blend fields and timing.
            self.put(2, layer.references.save_as.into());
            self.put(1, 0); // save after color conversion
            self.finish_frame_header(layer.info.name);
            return;
        }
        let full_canvas = canvas.is_none_or(|size| layer.covers(size));
        // jxl-frame expects all channels to have the same source-field
        // presence. Use addition to zero or multiplication by one when possible.
        let refs = layer.references;
        let neutral = layer.neutral;
        let reset = full_canvas && layer.blend == JpegXlBlend::Replace && neutral.is_none();
        for (i, (blend, source)) in layer.channels(layout.extras.len()).enumerate() {
            use JpegXlBlend::*;
            let (blend, source) = if blend == Replace {
                match neutral {
                    Some(Neutral::Zero(slot)) => (Add, slot),
                    Some(Neutral::Unit(slot)) => (Multiply { clamp: false }, slot),
                    Some(Neutral::Channels(ops)) => ops[i],
                    None => (blend, source),
                }
            } else {
                (blend, source)
            };
            match blend {
                Replace => self.put(2, 0),
                Add => self.put(2, 1),
                Over { alpha, clamp } | MulAdd { alpha, clamp } => {
                    if matches!(blend, Over { .. }) {
                        self.put(2, 2);
                    } else {
                        self.put(4, 3);
                    }
                    if layout.extras.len() != 0 {
                        self.put(2, u32::from(alpha.min(3)));
                        if alpha >= 3 {
                            self.put(3, u32::from(alpha - 3));
                        }
                        self.put(1, u32::from(clamp));
                    }
                }
                Multiply { clamp } => {
                    self.put(4, 7);
                    self.put(1, u32::from(clamp));
                }
            }
            if !full_canvas || blend != Replace {
                self.put(2, source.into());
            }
        }
        if let Some((LayerHeader { info, .. }, timecodes)) = frame {
            match info.duration_ticks {
                ticks @ 0..=1 => self.put(2, ticks),
                ticks @ 2..=255 => {
                    self.put(2, 2);
                    self.put(8, ticks);
                }
                ticks => {
                    self.put(2, 3);
                    self.put(32, ticks);
                }
            }
            if timecodes {
                self.put(32, info.timecode);
            }
        }
        self.put(1, u32::from(last));
        if !last {
            let save = if canvas.is_some() { refs.save_as } else { 0 };
            self.put(2, save.into());
            if reset && (save != 0 || layer.info.duration_ticks == 0) {
                self.put(1, 0); // save after color transform
            }
        }
        self.finish_frame_header(layer.info.name);
    }

    fn finish_frame_header(&mut self, name: &str) {
        self.name(name);
        self.put(8, 0); // disable restoration filters and extensions
        self.put(1, 0); // ordered table of contents
        self.align();
    }

    fn section_size(&mut self, len: usize) {
        let (selector, base, n) = match len {
            0..1024 => (0, 0, 10),
            1024..17408 => (1, 1024, 14),
            17408..4211712 => (2, 17408, 22),
            _ => (3, 4211712, 30),
        };
        self.put(2, selector);
        self.put(n, (len - base) as u32);
    }

    fn global(
        &mut self,
        rgb: bool,
        step: u32,
        raw: bool,
        codes: &[Code; SYMBOLS],
        hist: &[u32; SYMBOLS],
    ) {
        self.put(2, 3); // default DC quantization, global MA tree
        self.put(1, 0); // no LZ77
        self.put(3, 1); // all six contexts use one histogram
        self.put(1, 1); // prefix code
        self.put(4, 0); // HybridUint(0,0,0)

        if raw {
            // One leaf with zero predictor and unit multiplier. All five
            // tree fields are zero, so the prefix code needs only symbol 0.
            self.put(1, 0); // alphabet size one
        } else {
            // A single leaf with gradient predictor 5, offset 0, multiplier
            // (1 + mul_bits) << mul_log. Code the five tree fields with at
            // most three distinct HybridUint tokens (0, 3 and the step token).
            let mul_bits = step - 1;
            let token = 32 - mul_bits.leading_zeros();
            let third = token != 0 && token != 3;
            self.put(1, 1);
            self.put(4, 4);
            self.put(4, 8); // alphabet size 25
            self.put(2, 1); // simple prefix
            self.put(2, 1 + u32::from(third));
            self.put(5, 0);
            self.put(5, 3);
            if third {
                self.put(5, token);
            }
            self.put(1, 0); // leaf

            // With three symbols the smaller nonzero symbol has code 10
            // (transmitted least significant bit first as 01), the other 11.
            self.put(1 + u32::from(third), if third && token < 3 { 3 } else { 1 });
            self.put(2, 1); // low bits of predictor 5
            self.put(2, 0); // offset, mul_log
            if third {
                self.put(2, if token < 3 { 1 } else { 3 });
            } else {
                self.put(1, u32::from(token != 0));
            }
            if token != 0 {
                self.put(token - 1, mul_bits ^ (1 << (token - 1)));
            }
        }
        self.put(1, 1); // LZ77, only distance one
        self.put(2, 3);
        self.put(15, REPEAT as u32 - 8);
        self.put(4, 0b1010); // minimum copy length 7
        self.put(4, 0); // HybridUint(0,0,0) for lengths
        self.put(3, 3); // simple clustering, one bit per context
        self.put(2, 2); // residual cluster 0, distance cluster 1
        self.put(1, 1); // prefix codes
        self.put(8, 0); // HybridUint(0,0,0) for residuals and distances
        self.put(1, 1);
        self.put(4, 5);
        self.put(5, (SYMBOLS - 33) as u32);
        self.put(5, 1); // two-symbol distance alphabet
        if let Some(symbol) = hist
            .iter()
            .position(|&n| n != 0)
            .filter(|&i| codes[i].len == 0)
        {
            self.put(4, 1); // simple prefix with one symbol
            self.put(6, symbol as u32);
        } else {
            self.prefix_lengths(codes);
        }
        self.put(5, 17); // simple prefix, only distance token 1
        self.put(2, 3); // shared tree, default predictor settings
        self.put(2, u32::from(rgb));
        if rgb {
            self.put(9, 0); // reversible YCoCg starting at channel zero
        }
    }
}

// Emit a literal followed by a copy of the previous residual when the
// remaining run is long enough. HybridUint stores the high bit in the token.
fn emit_run(u: u32, run: u32, emit: &mut dyn FnMut(usize, u32)) {
    let token = (32 - u.leading_zeros()) as usize;
    if run > MIN_RUN {
        emit(token, u);
        let len = run - 1 - MIN_RUN;
        emit(REPEAT + (32 - len.leading_zeros()) as usize, len);
    } else {
        for _ in 0..run {
            emit(token, u);
        }
    }
}

pub(crate) struct Modular {
    bits: u16,
    step: u32,
    signed: bool,
}

impl Modular {
    pub(crate) fn lossless(bits: u16) -> Self {
        Self {
            bits,
            step: 1,
            signed: false,
        }
    }

    pub(crate) fn bounded(bits: u16, signed: bool, max_error: u32) -> Result<Self, CodecError> {
        if !(2..=24).contains(&bits) || max_error == 0 || max_error >= 1 << (bits - 1) {
            return Err(CodecError::InvalidData("JPEG XL requires 2–24 stored bits and a positive error below half the sample range".into()));
        }
        let half = 1u32 << (bits - 1);
        let max = 2 * half - 1;
        // Interior samples round to the nearest multiple. At each end of
        // a representable interval the nearest multiple must stay inside.
        // A step of error+1 always satisfies the endpoint constraint.
        let step = 2 * max_error + 1;
        let fits = max % step <= max_error
            && (!signed
                || ((half - 1) % step <= max_error
                    && half.div_ceil(step) * step - half <= max_error));
        Ok(Self {
            bits,
            signed,
            step: if fits { step } else { max_error + 1 },
        })
    }

    fn index(&self, word: u32) -> i32 {
        let half = 1u32 << (self.bits - 1);
        let max = 2 * half - 1;
        let raw = word & max;
        let nearest = (raw + self.step / 2) / self.step;
        let index = if !self.signed {
            nearest.min(max / self.step)
        } else if raw < half {
            nearest.min((half - 1) / self.step)
        } else {
            nearest.clamp(half.div_ceil(self.step), max / self.step)
        };
        index as i32
    }

    pub(crate) fn encode(
        &self,
        w: u32,
        h: u32,
        channels: usize,
        sample: impl Fn(usize) -> u32,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        let bits = self.bits;
        sample_count(w, h, channels)?;
        if !(1..=24).contains(&bits) || (channels == 3 && bits < 8) {
            return Err(invalid());
        }
        self.still(w, h, Layout::interleaved(channels), sample, out)
    }

    fn still(
        &self,
        w: u32,
        h: u32,
        layout: Layout<'_>,
        sample: impl Fn(usize) -> u32,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        let bits = self.bits;
        let mut header = Bits::default();
        // Image metadata and preview dimensions are independent of frame upsampling.
        header.header(
            w,
            h,
            bits,
            Layout {
                up_shift: 0,
                ..layout
            },
            None,
        )?;
        let factor = 1 << layout.up_shift;
        header.frame_header(layout, None, None, true);
        let mut body = self.frame(
            w.div_ceil(factor),
            h.div_ceil(factor),
            layout,
            sample,
            &mut header,
        );
        if layout.options.icc.is_some()
            || w.max(h) > 1 << 18
            || layout.wide(bits)
            || layout.extras.len() > 1
        {
            level10(out, header.bytes.len() + body.len())?;
        }
        out.extend_from_slice(&header.bytes);
        // Insert the prefix only once, after computing section lengths.
        body.splice(..0, out.drain(..));
        *out = body;
        Ok(())
    }

    fn frame(
        &self,
        w: u32,
        h: u32,
        layout: Layout<'_>,
        sample: impl Fn(usize) -> u32,
        header: &mut Bits,
    ) -> Vec<u8> {
        // The clamped gradient commutes with a positive integer scale, so
        // predicting indices exactly tracks the decoder's reconstructed values.
        // Quantize RGB independently to bound every output channel.
        let channels = layout.colors + layout.extras.len();
        // Binary32 bit patterns span the entire signed word. Avoid overflow
        // in both the RGB transform and the gradient predictor.
        let raw = (0..channels).any(|c| layout.depth(self.bits, c).0 > 24);
        let rct = !raw && layout.colors == 3 && self.step == 1;
        let (width, height) = (w as usize, h as usize);
        let multiple = width > 256 || height > 256;
        // With a single group every channel is in the global Modular image.
        // Otherwise shifts >= 3 use LF groups spanning 2048 canvas pixels.
        let has_lf = multiple && (layout.colors..channels).any(|c| layout.shift(c) >= 3);
        let groups = |size: usize| {
            (0..height)
                .step_by(size)
                .flat_map(move |top| (0..width).step_by(size).map(move |left| (top, left, size)))
        };
        let tokens = |(top, left, size): (usize, usize, usize),
                      emit: &mut dyn FnMut(usize, u32)| {
            for c in 0..channels {
                let shift = layout.shift(c);
                if multiple && (shift >= 3) != (size == 2048) {
                    continue;
                }
                let (pw, ph) = layout.plane_size(w, h, c);
                let (pw, ph) = (pw as usize, ph as usize);
                let (x0, y0, span) = (left >> shift, top >> shift, size >> shift);
                let mut row = [0i32; 256];
                let mut last = 0;
                let mut run = 0;
                for y in y0..ph.min(y0 + span) {
                    let mut west = row[0];
                    let mut northwest = west;
                    for (x, north) in row.iter_mut().take(span.min(pw - x0)).enumerate() {
                        let i = y * pw + x0 + x;
                        let value = if raw || (c >= layout.colors && self.step == 1) {
                            sample(i * channels + c) as i32
                        } else if !rct || c >= 3 {
                            self.index(sample(i * channels + c))
                        } else {
                            let [r, g, b] =
                                std::array::from_fn(|k| sample(i * channels + k) as i32);
                            let co = r - b;
                            let t = b + (co >> 1);
                            let cg = g - t;
                            [t + (cg >> 1), co, cg][c]
                        };
                        let prediction = if raw {
                            0
                        } else {
                            (west + *north - northwest).clamp(west.min(*north), west.max(*north))
                        };
                        northwest = *north;
                        *north = value;
                        west = value;
                        let delta = value - prediction;
                        let u = ((delta << 1) ^ (delta >> 31)) as u32;
                        if u != last {
                            emit_run(last, run, emit);
                            last = u;
                            run = 0;
                        }
                        run += 1;
                    }
                }
                emit_run(last, run, emit);
            }
        };
        let mut hist = [0; SYMBOLS];
        for group in groups(2048).filter(|_| has_lf).chain(groups(256)) {
            tokens(group, &mut |token, _| hist[token] += 1);
        }
        let codes = huffman(&hist);
        let mut data = Bits::default();
        data.global(rct, self.step, raw, &codes, &hist);
        if multiple {
            data.align();
            header.section_size(data.bytes.len());
        }
        let mut write_group = |group, header: &mut Bits| {
            let start = if multiple { data.bytes.len() } else { 0 };
            if multiple {
                data.put(4, 3);
            }
            tokens(group, &mut |token, u| {
                let code = codes[token];
                data.put(code.len, code.word);
                if u != 0 {
                    let extra = u.ilog2();
                    data.put(extra, u ^ (1 << extra));
                }
            });
            data.align();
            header.section_size(data.bytes.len() - start);
        };
        if multiple {
            for group in groups(2048) {
                if has_lf {
                    write_group(group, header);
                } else {
                    header.section_size(0);
                }
            }
            header.section_size(0); // HF global
        }
        for group in groups(256) {
            write_group(group, header);
        }
        header.align();
        data.bytes
    }
}

// A Level 10 container signals wide Modular buffers and permits high frame rates.
pub(super) fn level10(out: &mut Vec<u8>, len: usize) -> Result<(), CodecError> {
    let len = u32::try_from(len)
        .ok()
        .and_then(|n| n.checked_add(8))
        .ok_or_else(|| {
            CodecError::Unsupported("JPEG XL codestream exceeds 32-bit box length".into())
        })?;
    out.extend_from_slice(
        b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl \0\0\0\x09jxll\x0a",
    );
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(b"jxlc");
    Ok(())
}

/// How a JPEG XL layer combines with the previous canvas.
/// Alpha indices are zero-based indices into the extra channel descriptors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JpegXlBlend {
    /// Overwrite pixels inside the layer rectangle.
    #[default]
    Replace,
    /// Sum the two sample values.
    Add,
    /// Composite using extra channel `alpha` (index 0–10) as opacity.
    /// Without any alpha channel, color replaces the covered pixels.
    /// Without extra channels, use `alpha: 0, clamp: false`. The layer
    /// replaces the covered pixels and neither field is written.
    Over { alpha: u8, clamp: bool },
    /// Add the layer weighted by extra channel `alpha` (index 0–10).
    /// Without any alpha channel, color adds directly.
    /// Without extra channels, use `alpha: 0, clamp: false`. The layer
    /// adds its samples directly and neither field is written.
    MulAdd { alpha: u8, clamp: bool },
    /// Multiply the previous canvas by the layer.
    Multiply { clamp: bool },
}

/// JPEG XL canvas references. All four slots start zero-filled.
/// The default reads and updates slot 1 for sequential compositing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegXlReferences<'a> {
    /// Slot 0–3 used as the color background.
    pub source: u8,
    /// One slot per extra channel, or empty to use the color source.
    pub extra_sources: &'a [u8],
    /// Save the result in slot 1–3. Zero discards displayed frames and
    /// writes hidden frames to slot 0. The last layer is never saved.
    pub save_as: u8,
}

impl Default for JpegXlReferences<'_> {
    fn default() -> Self {
        Self {
            source: 1,
            extra_sources: &[],
            save_as: 1,
        }
    }
}

/// One planar update to a JPEG XL animation canvas.
#[derive(Clone, Copy, Debug)]
pub struct JpegXlLayer<'a> {
    /// Sample words in the order of [encode_jpeg_xl_planar_with_metadata].
    pub planes: &'a [Image<u32>],
    /// Top-left corner relative to the canvas, in full-resolution pixels.
    pub origin: (i32, i32),
    /// Operation applied to color and, by default, all extra planes.
    pub blend: JpegXlBlend,
    /// One operation per extra channel in descriptor order, or empty to inherit `blend`.
    pub extra_blends: &'a [JpegXlBlend],
    /// Background and destination slots for this layer.
    pub references: JpegXlReferences<'a>,
    /// Duration, name and timecode. A zero-duration non-final layer is hidden.
    pub info: JpegXlFrameInfo<'a>,
}

#[derive(Clone, Copy)]
enum Neutral<'a> {
    Zero(u8),
    Unit(u8),
    Channels(&'a [(JpegXlBlend, u8)]),
}

struct LayerEncoding {
    nearest: bool,
    references: bool,
}

#[derive(Clone, Copy, Default)]
struct LayerHeader<'a> {
    reference_only: bool,
    up_shift: u32,
    size: (u32, u32),
    origin: (i32, i32),
    blend: JpegXlBlend,
    extra_blends: &'a [JpegXlBlend],
    references: JpegXlReferences<'a>,
    neutral: Option<Neutral<'a>>,
    info: JpegXlFrameInfo<'a>,
}

impl<'a> LayerHeader<'a> {
    fn coded_size(self) -> (u32, u32) {
        let factor = 1 << self.up_shift;
        (self.size.0.div_ceil(factor), self.size.1.div_ceil(factor))
    }

    fn sampled(mut self, layout: Layout<'_>, planes: &[Image<u32>], factor: u32) -> Option<Self> {
        if !matches!(factor, 1 | 2 | 4 | 8) {
            return None;
        }
        self.up_shift = factor.trailing_zeros();
        let grid = Layout {
            up_shift: self.up_shift,
            ..layout
        };
        (grid.dimensions(planes)? == self.coded_size()).then_some(self)
    }

    fn from_layer(layer: JpegXlLayer<'a>, size: (u32, u32)) -> Self {
        Self {
            size,
            origin: layer.origin,
            blend: layer.blend,
            extra_blends: layer.extra_blends,
            references: layer.references,
            info: layer.info,
            ..Default::default()
        }
    }

    fn plane_blend(self, c: usize, colors: usize) -> JpegXlBlend {
        c.checked_sub(colors)
            .and_then(|i| self.extra_blends.get(i).copied())
            .unwrap_or(self.blend)
    }

    fn channels(self, extras: usize) -> impl Iterator<Item = (JpegXlBlend, u8)> + 'a {
        let refs = self.references;
        std::iter::once((self.blend, refs.source)).chain((0..extras).map(move |i| {
            (
                self.extra_blends.get(i).copied().unwrap_or(self.blend),
                refs.extra_sources.get(i).copied().unwrap_or(refs.source),
            )
        }))
    }

    fn covers(self, (cw, ch): (u32, u32)) -> bool {
        let (x, y) = self.origin;
        let (w, h) = self.size;
        x <= 0 && y <= 0 && x + w as i32 >= cw as i32 && y + h as i32 >= ch as i32
    }

    fn mixed(self) -> bool {
        self.extra_blends
            .iter()
            .any(|&b| (b == JpegXlBlend::Replace) != (self.blend == JpegXlBlend::Replace))
    }

    // Full-canvas Replace omits its source field. Over reads background
    // opacity from the selected extra channel's source, implicitly slot 0.
    // Rewriting that Replace as a neutral operation can redirect the read.
    fn implicit_alpha(self, extras: Extras<'_>) -> impl Iterator<Item = usize> + 'a {
        let has_alpha = match extras {
            Extras::Shared(types) => types.iter().any(|ty| matches!(ty, Channel::Alpha { .. })),
            Extras::Explicit(info) => info.iter().any(|ec| matches!(ec.ty, Channel::Alpha { .. })),
        };
        self.channels(extras.len())
            .enumerate()
            .filter_map(move |(i, (blend, _))| {
                let JpegXlBlend::Over { alpha, .. } = blend else {
                    return None;
                };
                let a = usize::from(alpha);
                ((i != 0 || has_alpha) && self.extra_blends.get(a) == Some(&JpegXlBlend::Replace))
                    .then_some(a)
            })
    }

    fn saves(self) -> bool {
        self.references.save_as != 0 || self.info.duration_ticks == 0
    }

    // Walk backwards. A write kills the previous value, but the same
    // layer can still read it before saving the composited canvas.
    fn live_before(self, mut live: u8, canvas: (u32, u32), extras: Extras<'_>) -> u8 {
        let refs = self.references;
        if self.saves() {
            live &= !(1 << refs.save_as);
        }
        let full = self.covers(canvas);
        if full && self.implicit_alpha(extras).next().is_some() {
            live |= 1;
        }
        for (blend, source) in self.channels(extras.len()) {
            if !full || blend != JpegXlBlend::Replace {
                live |= 1 << source;
            }
        }
        live
    }
}

// Return slots whose replaced channels are dead. Each entry in live
// covers one blend group (the color channels together, then each extra).
fn disposable_planes(
    layer: LayerHeader<'_>,
    live: &mut [u8],
    canvas: (u32, u32),
    channels: Extras<'_>,
) -> u8 {
    use JpegXlBlend::*;
    if layer.saves() {
        for mask in live.iter_mut() {
            *mask &= !(1 << layer.references.save_as);
        }
    }
    let full = layer.covers(canvas);
    let extras = live.len() - 1;
    for (i, (blend, slot)) in layer.channels(extras).enumerate() {
        if !full || blend != Replace {
            live[i] |= 1 << slot;
        }
    }
    if full {
        for alpha in layer.implicit_alpha(channels) {
            live[1 + alpha] |= 1;
        }
    }
    layer
        .channels(extras)
        .zip(live)
        .fold(15, |mask, ((blend, _), used)| {
            if blend == Replace {
                mask & !*used
            } else {
                mask
            }
        })
}

// Rebuild a slot from zero while every other slot read by the sequence
// still holds its original value.
#[derive(Default)]
struct Replay {
    layers: Vec<usize>,
    samples: u128,
    dependencies: u8,
}

#[derive(Default)]
struct SavedLayers {
    occupied: u8,
    replay: [Option<Replay>; 4],
    // Bound all replay together to one extra pass over the input. Count
    // both layers and samples so a large crop cannot be replayed for
    // every small update. Each mixed layer can also need two clears and a unit fill,
    // each no larger than the layer.
    remaining_layers: usize,
    remaining_samples: u128,
}

impl SavedLayers {
    fn overwrite(&mut self, slot: u8) {
        self.occupied |= 1 << slot;
        for entry in &mut self.replay {
            if entry
                .as_ref()
                .is_some_and(|r| r.dependencies & (1 << slot) != 0)
            {
                *entry = None;
            }
        }
    }

    fn save(&mut self, index: usize, slot: u8, sources: u8, mixed: bool, samples: usize) {
        let destination = 1 << slot;
        let entry = &mut self.replay[slot as usize];
        if sources & self.occupied & destination == 0 {
            *entry = Some(Replay::default());
        } else if mixed {
            // Only the first replayed layer has a blank replacement source.
            *entry = None;
        }
        if let Some(chain) = entry {
            chain.layers.push(index);
            chain.samples += samples as u128;
            chain.dependencies |= sources & !destination;
        }
        self.overwrite(slot);
    }

    fn borrow(&mut self, sources: u8, destination: u8) -> Option<(u32, Vec<usize>)> {
        let (samples, count, slot) = self
            .replay
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| {
                let chain = entry.as_ref()?;
                (sources & (1 << slot) == 0
                    && chain.dependencies & destination == 0
                    && chain.layers.len() <= self.remaining_layers
                    && chain.samples <= self.remaining_samples)
                    .then_some((chain.samples, chain.layers.len(), slot))
            })
            .min()?;
        self.remaining_samples -= samples;
        self.remaining_layers -= count;
        Some((slot as u32, self.replay[slot].as_ref()?.layers.clone()))
    }
}

impl JpegXlAnimation {
    /// Encode cropped layers on an initially zero canvas. Each update uses
    /// the preceding composited canvas by default, including hidden updates. A layer may
    /// extend beyond the canvas but must intersect it. Plane sizes and any
    /// subsampling are relative to the layer, not the canvas.
    pub fn encode_layers(
        self,
        canvas: (u32, u32),
        layers: &[JpegXlLayer<'_>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        JpegXlModularOptions::default().encode_layers(self, canvas, layers, depth, extras)
    }

    /// Encode a lossless grayscale animation. Each pair contains a full canvas
    /// and a duration in ticks. Only the last frame may have zero duration.
    /// The shared sample precision is 1–24 bits.
    pub fn encode_gray<T: Copy + Into<u32>>(
        self,
        frames: &[(&Image<T>, u32)],
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_frames(frames, bits, 1, |v, _| v.into())
    }

    /// Like [`Self::encode_gray`], with a straight alpha channel after gray.
    pub fn encode_gray_alpha<T: Copy + Into<u32>>(
        self,
        frames: &[(&Image<[T; 2]>, u32)],
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_frames(frames, bits, 2, |v, c| v[c].into())
    }

    /// Like [`Self::encode_gray`], with full-resolution sRGB triplets.
    pub fn encode_rgb<T: Copy + Into<u32>>(
        self,
        frames: &[(&Image<[T; 3]>, u32)],
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_frames(frames, bits, 3, |v, c| v[c].into())
    }

    /// Like [`Self::encode_rgb`], with straight alpha. Colors at zero opacity
    /// are preserved. Each frame replaces the entire previous canvas.
    pub fn encode_rgba<T: Copy + Into<u32>>(
        self,
        frames: &[(&Image<[T; 4]>, u32)],
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_frames(frames, bits, 4, |v, c| v[c].into())
    }

    /// Encode a lossless animation with the plane order of
    /// [`encode_jpeg_xl_planar`]. All frames share one channel description.
    pub fn encode_planar<T: Copy + Into<u32>>(
        self,
        frames: &[(&[Image<T>], u32)],
        bits: u16,
        extras: &[Channel],
    ) -> Result<Vec<u8>, CodecError> {
        self.planar_frames(
            Default::default(),
            frames,
            bits,
            Extras::Shared(extras),
            0,
            Into::into,
        )
    }

    /// Losslessly encode finite binary16 planes in the order of
    /// [encode_jpeg_xl_planar_f16]. Each duration is in ticks.
    pub fn encode_planar_f16(
        self,
        frames: &[(&[Image<half::f16>], u32)],
        extras: &[Channel],
    ) -> Result<Vec<u8>, CodecError> {
        self.planar_frames(
            Default::default(),
            frames,
            16,
            Extras::Shared(extras),
            5,
            |v| u32::from(v.to_bits()),
        )
    }

    /// Losslessly encode finite binary32 planes in the order of
    /// [encode_jpeg_xl_planar_f32]. Each duration is in ticks.
    pub fn encode_planar_f32(
        self,
        frames: &[(&[Image<f32>], u32)],
        extras: &[Channel],
    ) -> Result<Vec<u8>, CodecError> {
        self.planar_frames(
            Default::default(),
            frames,
            32,
            Extras::Shared(extras),
            8,
            f32::to_bits,
        )
    }

    /// Encode animation frames using the raw sample format of
    /// [encode_jpeg_xl_planar_float_bits]. All frames share the same depth.
    pub fn encode_planar_float_bits(
        self,
        frames: &[(&[Image<u32>], u32)],
        bits: u16,
        exp_bits: u16,
        extras: &[Channel],
    ) -> Result<Vec<u8>, CodecError> {
        check_float_depth(bits, exp_bits)?;
        self.planar_frames(
            Default::default(),
            frames,
            bits,
            Extras::Shared(extras),
            exp_bits,
            std::convert::identity,
        )
    }

    /// Encode animation frames with the sample formats, sampling factors
    /// and channel names of [encode_jpeg_xl_planar_with_metadata].
    pub fn encode_planar_with_metadata(
        self,
        frames: &[(&[Image<u32>], u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        self.planar_frames(
            Default::default(),
            frames,
            bits,
            Extras::Explicit(extras),
            exp,
            std::convert::identity,
        )
    }

    /// Encode named, timecoded frames in the sample layout of
    /// [encode_jpeg_xl_planar_with_metadata]. Only the last duration may be zero.
    /// Nonzero timecodes must increase in display order.
    pub fn encode_planar_frames(
        self,
        frames: &[(&[Image<u32>], JpegXlFrameInfo<'_>)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        JpegXlModularOptions::default().encode_animation(self, frames, depth, extras)
    }

    fn planar_frames<'a, T: Copy>(
        self,
        options: JpegXlModularOptions<'_>,
        frames: &[(&[Image<T>], impl Copy + Into<JpegXlFrameInfo<'a>>)],
        bits: u16,
        extras: Extras<'_>,
        exp_bits: u16,
        word: impl Fn(T) -> u32,
    ) -> Result<Vec<u8>, CodecError> {
        let channels = frames.first().ok_or_else(invalid)?.0.len();
        let mut layout = Layout::planar(channels, extras)?;
        layout.exp_bits = exp_bits;
        layout.set_options(options)?;
        self.animation(
            frames,
            bits,
            layout,
            None,
            |&(planes, info)| {
                Some(LayerHeader {
                    size: layout.dimensions(planes)?,
                    info: info.into(),
                    ..Default::default()
                })
            },
            |&(planes, _), i| word(planes[i % channels].data()[i / channels]),
        )
    }

    fn encode_frames<P: Copy>(
        self,
        frames: &[(&Image<P>, u32)],
        bits: u16,
        channels: usize,
        component: impl Fn(P, usize) -> u32,
    ) -> Result<Vec<u8>, CodecError> {
        self.animation(
            frames,
            bits,
            Layout::interleaved(channels),
            None,
            |&(image, ticks)| {
                Some(LayerHeader {
                    size: (image.width(), image.height()),
                    info: ticks.into(),
                    ..Default::default()
                })
            },
            |&(image, _), i| component(image.data()[i / channels], i % channels),
        )
    }

    fn animation<'a, F>(
        self,
        frames: &[F],
        bits: u16,
        layout: Layout<'_>,
        canvas: Option<(u32, u32)>,
        describe: impl Fn(&F) -> Option<LayerHeader<'a>>,
        component: impl Fn(&F, usize) -> u32,
    ) -> Result<Vec<u8>, CodecError> {
        let channels = layout.colors + layout.extras.len();
        let Some(first) = frames.first() else {
            return Err(CodecError::InvalidData("empty JPEG XL animation".into()));
        };
        if !(1..=(1 << 30)).contains(&self.ticks_per_second_numerator)
            || !(1..=1024).contains(&self.ticks_per_second_denominator)
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG XL animation time base".into(),
            ));
        }
        let (w, h) = canvas.unwrap_or(describe(first).ok_or_else(invalid)?.size);
        sample_count(w, h, channels)?;
        // A zero-duration non-final frame would become a hidden reference.
        let mut remaining_samples = 0u128;
        let mut last_timecode = 0;
        for (index, image) in frames.iter().enumerate() {
            let layer = describe(image).ok_or_else(invalid)?;
            let info = layer.info;
            let hidden = info.duration_ticks == 0 && index + 1 != frames.len();
            if hidden && canvas.is_none() {
                return Err(CodecError::InvalidData(
                    "only the last displayed JPEG XL frame may have zero duration".into(),
                ));
            }
            if canvas.is_none() && layer.size != (w, h) {
                return Err(CodecError::InvalidData(
                    "JPEG XL animation requires equal canvas sizes".into(),
                ));
            }
            let (lw, lh) = layer.size;
            remaining_samples += sample_count(lw, lh, channels)? as u128;
            let (x, y) = layer.origin;
            if x >= w as i32 || y >= h as i32 || x <= -(lw as i32) || y <= -(lh as i32) {
                return Err(CodecError::InvalidData(
                    "JPEG XL layer outside canvas".into(),
                ));
            }
            let refs = layer.references;
            if refs.source > 3
                || refs.save_as > 3
                || refs.extra_sources.iter().any(|&s| s > 3)
                || (!refs.extra_sources.is_empty()
                    && refs.extra_sources.len() != layout.extras.len())
            {
                return Err(CodecError::InvalidData(
                    "invalid JPEG XL layer references".into(),
                ));
            }
            if !layer.extra_blends.is_empty() && layer.extra_blends.len() != layout.extras.len() {
                return Err(CodecError::InvalidData(
                    "expected one blend per JPEG XL extra channel".into(),
                ));
            }
            for blend in std::iter::once(layer.blend).chain(layer.extra_blends.iter().copied()) {
                if let JpegXlBlend::Over { alpha, clamp } | JpegXlBlend::MulAdd { alpha, clamp } =
                    blend
                {
                    if layout.extras.len() == 0 && alpha == 0 && !clamp {
                        continue;
                    }
                    if alpha > 10 || usize::from(alpha) >= layout.extras.len() {
                        return Err(CodecError::InvalidData(
                            "invalid JPEG XL blend channel".into(),
                        ));
                    }
                }
            }
            if hidden && info.timecode != 0 {
                return Err(CodecError::InvalidData(
                    "hidden JPEG XL layer has a timecode".into(),
                ));
            }
            if info.name.len() > 1071 {
                return Err(CodecError::InvalidData(
                    "JPEG XL frame name exceeds 1071 bytes".into(),
                ));
            }
            if info.timecode != 0 {
                if info.timecode <= last_timecode {
                    return Err(CodecError::InvalidData(
                        "JPEG XL timecodes must increase".into(),
                    ));
                }
                last_timecode = info.timecode;
            }
        }
        let timecodes = last_timecode != 0;
        if layout.exp_bits == 0 && !(1..=24).contains(&bits) {
            return Err(CodecError::InvalidData(
                "JPEG XL integer animation requires 1–24 bits".into(),
            ));
        }
        let codec = Modular::lossless(bits);
        // Reserve the jxlc length and fill it in once all frames are encoded.
        let mut stream = Bits::default();
        level10(&mut stream.bytes, 0)?;
        let box_start = stream.bytes.len() - 8;
        stream.header(w, h, bits, layout, Some((self, timecodes)))?;
        let clear_slot = |stream: &mut Bits, slot: u8| -> Result<(), CodecError> {
            let blank = LayerHeader {
                size: (w, h),
                references: JpegXlReferences {
                    save_as: slot,
                    ..Default::default()
                },
                ..Default::default()
            };
            stream.frame_header(layout, Some((blank, timecodes)), canvas, false);
            let body = codec.frame(w, h, layout, |_| 0, stream);
            stream.append_frame(&body)?;
            Ok(())
        };
        // Add one to the cleared channels only. Adding negative zero to
        // the remaining float channels preserves either sign of zero.
        let make_unit =
            |stream: &mut Bits, slot: u8, layer: LayerHeader<'_>| -> Result<(), CodecError> {
                let fill = LayerHeader {
                    size: (w, h),
                    blend: JpegXlBlend::Add,
                    references: JpegXlReferences {
                        source: slot,
                        save_as: slot,
                        extra_sources: &[],
                    },
                    ..Default::default()
                };
                stream.frame_header(layout, Some((fill, timecodes)), canvas, false);
                let body = codec.frame(
                    w,
                    h,
                    layout,
                    |i| {
                        let c = i % channels;

                        if layer.plane_blend(c, layout.colors) == JpegXlBlend::Replace {
                            layout.unit(bits, c)
                        } else {
                            layout.additive_identity(bits, c)
                        }
                    },
                    stream,
                );
                stream.append_frame(&body)?;
                Ok(())
            };
        let mut signed_zero = vec![false; frames.len()];
        let mut saved = SavedLayers {
            remaining_samples,
            remaining_layers: frames.len(),
            ..Default::default()
        };
        // Track constant channels of saved canvases. A fully live slot
        // can still provide a neutral background on just the replaced planes.
        let mut constants: [Vec<Option<JpegXlBlend>>; 4] = [const { Vec::new() }; 4];
        let mut live_before = Vec::new();
        // Upper bound on log2 of the largest magnitude in each slot.
        // Multiplication by zero is safe only for known finite samples.
        let mut bounds = [0u8; 4];
        for (index, image) in frames.iter().enumerate() {
            let mut layer = describe(image).ok_or_else(invalid)?;
            let (coded_w, coded_h) = layer.coded_size();
            let grid = Layout {
                up_shift: layer.up_shift,
                ..layout
            };
            let sample = |i: usize| component(image, i);
            // Integer planes are normalized to [0,1]. For float planes the
            // biased exponent gives a conservative power-of-two bound. Leave
            // headroom for interpolation on shifted and upsampled grids.
            let mut incoming = 0u8;
            for c in 0..channels {
                let (pw, ph) = grid.plane_size(coded_w, coded_h, c);
                let (depth, exp) = layout.depth(bits, c);
                let mut largest = 0;
                for i in 0..pw as usize * ph as usize {
                    let word = sample(i * channels + c);
                    if !layout.valid_sample(bits, c, word) {
                        return Err(CodecError::InvalidData(
                            "invalid JPEG XL animation sample".into(),
                        ));
                    }
                    if exp != 0 {
                        if word == 1 << (depth - 1)
                            && layer.plane_blend(c, layout.colors) == JpegXlBlend::Replace
                        {
                            signed_zero[index] = true;
                        }
                        largest = largest.max(word & ((1 << (depth - 1)) - 1));
                    }
                }
                if exp != 0 {
                    let exponent = largest >> (depth - exp - 1);
                    let bound = (exponent + 2).saturating_sub(1 << (exp - 1));
                    let margin = if grid.up_shift != 0 || grid.shift(c) != 0 {
                        4
                    } else {
                        0
                    };
                    incoming = incoming.max(bound as u8 + margin);
                }
            }
            let mixed = layer.mixed() && layer.covers((w, h));
            let sources = layer.live_before(0, (w, h), layout.extras);
            let destination = if layer.saves() {
                1 << layer.references.save_as
            } else {
                0
            };
            let mut restore = Vec::new();
            let ops;
            let mut reset_before_replay = None;
            if mixed && layer.implicit_alpha(layout.extras).next().is_none() {
                if saved.occupied == 0b1111 {
                    // Only compute liveness if every slot has been written.
                    if live_before.is_empty() {
                        live_before.resize(frames.len(), (0u8, 0u8));
                        let mut live = vec![0; layout.extras.len() + 1];
                        for (entry, frame) in live_before.iter_mut().zip(frames).rev() {
                            let header = describe(frame).ok_or_else(invalid)?;
                            let disposable =
                                disposable_planes(header, &mut live, (w, h), layout.extras);
                            *entry = (live.iter().fold(0, |a, b| a | b), disposable);
                        }
                    }
                    let mut slot = live_before[index].0.trailing_ones();
                    if slot == 4 {
                        if let Some((borrowed, layers)) = saved.borrow(sources, destination) {
                            slot = borrowed;
                            restore = layers;
                        }
                    }
                    if slot < 4 {
                        // A hidden replacement clears the selected slot
                        // without changing the displayed frame sequence.
                        clear_slot(&mut stream, slot as u8)?;
                        if restore.is_empty() {
                            saved.overwrite(slot as u8);
                            constants[slot as usize].clear();
                            bounds[slot as usize] = 0;
                            saved.replay[slot as usize] = None;
                        }
                        saved.occupied &= !(1 << slot);
                    }
                }
                let slot = saved.occupied.trailing_ones();
                layer.neutral = if slot < 4 {
                    Some(Neutral::Zero(slot as u8))
                } else {
                    // RGB shares one blend field. Each extra plane has its own.
                    ops = layer
                        .channels(layout.extras.len())
                        .enumerate()
                        .map(|(i, original)| {
                            if original.0 != JpegXlBlend::Replace {
                                return Some(original);
                            }
                            let end = layout.colors + i;
                            let planes = if i == 0 { 0..end } else { end - 1..end };
                            constants.iter().enumerate().find_map(|(slot, values)| {
                                let group = values.get(planes.clone())?;
                                let op = group.first().copied().flatten()?;
                                group
                                    .iter()
                                    .all(|v| *v == Some(op))
                                    .then_some((op, slot as u8))
                            })
                        })
                        .collect::<Option<Vec<_>>>();
                    ops.as_deref().map(Neutral::Channels)
                };
                if layer.neutral.is_none() {
                    let dead = live_before[index].1;
                    let mut slot = (0..4).find(|&s| dead & (1 << s) != 0 && bounds[s] < 127);
                    if slot.is_none() && index + 1 < frames.len() {
                        // A later layer needs these channels. Borrow them only
                        // if the current layer does not read them, including as
                        // blend alpha, and we can restore the entire slot.
                        let mut live = vec![0; layout.extras.len() + 1];
                        let unused = disposable_planes(layer, &mut live, (w, h), layout.extras);
                        let mut excluded = !unused | destination;
                        for (s, &bound) in bounds.iter().enumerate() {
                            if bound >= 127 {
                                excluded |= 1 << s;
                            }
                        }
                        if let Some((s, layers)) = saved.borrow(excluded, destination) {
                            slot = Some(s as usize);
                            restore = layers;
                            reset_before_replay = Some(s as u8);
                        }
                    }
                    if let Some(slot) = slot {
                        // Clear replaced planes. Add zero to preserve every
                        // other plane, including alpha used by another blend.
                        let clear = |blend| {
                            if blend == JpegXlBlend::Replace {
                                JpegXlBlend::Multiply { clamp: false }
                            } else {
                                JpegXlBlend::Add
                            }
                        };
                        let extra_blends: Vec<_> =
                            layer.extra_blends.iter().copied().map(clear).collect();
                        let reset = LayerHeader {
                            size: (w, h),
                            blend: clear(layer.blend),
                            extra_blends: &extra_blends,
                            references: JpegXlReferences {
                                source: slot as u8,
                                save_as: slot as u8,
                                extra_sources: &[],
                            },
                            ..Default::default()
                        };
                        stream.frame_header(layout, Some((reset, timecodes)), canvas, false);
                        let body = codec.frame(
                            w,
                            h,
                            layout,
                            |i| {
                                let c = i % channels;
                                if layer.plane_blend(c, layout.colors) == JpegXlBlend::Replace {
                                    0
                                } else {
                                    layout.additive_identity(bits, c)
                                }
                            },
                            &mut stream,
                        );
                        stream.append_frame(&body)?;
                        if restore.is_empty() {
                            saved.overwrite(slot as u8);
                            saved.replay[slot] = None;
                            constants[slot].clear();
                        }
                        layer.neutral = Some(Neutral::Zero(slot as u8));
                    }
                }
                if let Some(Neutral::Zero(slot)) = layer.neutral {
                    if signed_zero[index] {
                        make_unit(&mut stream, slot, layer)?;
                        layer.neutral = Some(Neutral::Unit(slot));
                        if index + 1 < frames.len()
                            && destination & (1 << slot) == 0
                            && (saved.occupied & (1 << slot) == 0 || !restore.is_empty())
                        {
                            reset_before_replay = Some(slot);
                        }
                    }
                }
            }
            if layer.saves() {
                bounds[layer.references.save_as as usize] = layer
                    .channels(layout.extras.len())
                    .map(|(blend, source)| {
                        let old = bounds[source as usize];
                        match blend {
                            JpegXlBlend::Replace if layer.covers((w, h)) => incoming,
                            JpegXlBlend::Replace => old.max(incoming),
                            JpegXlBlend::Multiply { .. } => old.saturating_add(incoming),
                            JpegXlBlend::Add => old.max(incoming).saturating_add(1),
                            _ => u8::MAX,
                        }
                    })
                    .max()
                    .unwrap_or_default();
                saved.save(
                    index,
                    layer.references.save_as,
                    sources,
                    mixed,
                    sample_count(layer.size.0, layer.size.1, channels)?,
                );
                let values = &mut constants[layer.references.save_as as usize];
                values.clear();
                if canvas.is_some() && layer.covers((w, h)) {
                    let (lw, lh) = layer.coded_size();
                    for c in 0..channels {
                        let blend = layer.plane_blend(c, layout.colors);
                        let (_, exp) = layout.depth(bits, c);
                        let mut op = None;
                        if blend == JpegXlBlend::Replace && layout.shift(c) == 0 {
                            let value = component(image, c);
                            if (0..lw as usize * lh as usize)
                                .all(|i| component(image, i * channels + c) == value)
                            {
                                // Float +0 can change the sign of a replaced -0.
                                // A unit float has just the biased exponent set.
                                let unit = layout.unit(bits, c);
                                if exp == 0 && value == 0 {
                                    op = Some(JpegXlBlend::Add);
                                } else if value == unit {
                                    op = Some(JpegXlBlend::Multiply { clamp: false });
                                }
                            }
                        }
                        values.push(op);
                    }
                }
            }
            let (w, h) = (coded_w, coded_h);
            stream.frame_header(
                grid,
                Some((layer, timecodes)),
                canvas,
                index + 1 == frames.len(),
            );
            let frame = codec.frame(w, h, grid, sample, &mut stream);
            stream.append_frame(&frame)?;
            if let Some(slot) = reset_before_replay {
                // A partial clear left live channels populated. Replay must
                // start with the same initially blank canvas as the original.
                clear_slot(&mut stream, slot)?;
            }
            for previous in restore {
                let image = &frames[previous];
                let mut replay = describe(image).ok_or_else(invalid)?;
                replay.info = Default::default();
                // The borrowed slot is still blank. A mixed layer can use it
                // as its own zero source before saving the restored canvas.
                if replay.mixed()
                    && canvas.is_some_and(|size| replay.covers(size))
                    && replay.implicit_alpha(layout.extras).next().is_none()
                {
                    let slot = replay.references.save_as;
                    replay.neutral = Some(if signed_zero[previous] {
                        make_unit(&mut stream, slot, replay)?;
                        Neutral::Unit(slot)
                    } else {
                        Neutral::Zero(slot)
                    });
                }
                let (rw, rh) = replay.coded_size();
                let grid = Layout {
                    up_shift: replay.up_shift,
                    ..layout
                };
                stream.frame_header(grid, Some((replay, timecodes)), canvas, false);
                let body = codec.frame(rw, rh, grid, |i| component(image, i), &mut stream);
                stream.append_frame(&body)?;
                saved.occupied |= 1 << replay.references.save_as;
            }
        }
        let len = (stream.bytes.len() - box_start) as u32;
        stream.bytes[box_start..box_start + 4].copy_from_slice(&len.to_be_bytes());
        Ok(stream.bytes)
    }
}

/// Encode full-resolution grayscale or sRGB planes followed by up to 256
/// extra planes in declaration order. All planes share 1–24 significant
/// bits. Spot parameters are stored as binary16. Black requires a CMYK
/// profile and is not supported by this sRGB and grayscale writer.
pub fn encode_jpeg_xl_planar<T: Copy + Into<u32>>(
    planes: &[Image<T>],
    bits: u16,
    extras: &[Channel],
) -> Result<Vec<u8>, CodecError> {
    if !(1..=24).contains(&bits) {
        return Err(invalid());
    }
    encode_planes(planes, Extras::Shared(extras), bits, 0, Into::into)
}

/// Encode one grayscale or three sRGB planes followed by named extra planes
/// with independent depths and sampling. Each extra plane's width and height
/// are the canvas dimensions divided by `2^dim_shift`, rounded up separately.
/// Supported shifts are 0 through 3. Each u32 holds a right-aligned
/// unsigned integer or finite floating-point bit pattern, as described by
/// the color depth or the corresponding extra channel's bit depth.
pub fn encode_jpeg_xl_planar_with_metadata(
    planes: &[Image<u32>],
    depth: Depth,
    extras: &[Info],
) -> Result<Vec<u8>, CodecError> {
    let (bits, exp) = depth_fields(depth)?;
    encode_planes(
        planes,
        Extras::Explicit(extras),
        bits,
        exp,
        std::convert::identity,
    )
}

/// Encode finite IEEE binary16 grayscale or sRGB planes, followed by
/// full-resolution extra planes. Values are stored without normalization.
pub fn encode_jpeg_xl_planar_f16(
    planes: &[Image<half::f16>],
    extras: &[Channel],
) -> Result<Vec<u8>, CodecError> {
    encode_planes(planes, Extras::Shared(extras), 16, 5, |v| {
        u32::from(v.to_bits())
    })
}

/// Encode finite IEEE binary32 grayscale or sRGB planes, followed by
/// full-resolution extra planes. Samples retain their exact bit patterns.
pub fn encode_jpeg_xl_planar_f32(
    planes: &[Image<f32>],
    extras: &[Channel],
) -> Result<Vec<u8>, CodecError> {
    encode_planes(planes, Extras::Shared(extras), 32, 8, f32::to_bits)
}

fn check_float_depth(bits: u16, exp_bits: u16) -> Result<(), CodecError> {
    if !(2..=8).contains(&exp_bits) || !(exp_bits + 3..=exp_bits + 24).contains(&bits) {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL floating-point depth".into(),
        ));
    }
    Ok(())
}

/// Encode finite custom floating-point samples as right-aligned words.
/// Each word has one sign bit, 2–8 biased exponent bits and 2–23 fraction
/// bits, from most to least significant. `bits` includes all three fields.
/// For example, use (24, 7) for a 16-bit fraction and a 7-bit exponent.
/// Plane order follows [encode_jpeg_xl_planar].
pub fn encode_jpeg_xl_planar_float_bits(
    planes: &[Image<u32>],
    bits: u16,
    exp_bits: u16,
    extras: &[Channel],
) -> Result<Vec<u8>, CodecError> {
    check_float_depth(bits, exp_bits)?;
    encode_planes(
        planes,
        Extras::Shared(extras),
        bits,
        exp_bits,
        std::convert::identity,
    )
}

mod color;
mod icc;

pub(super) fn validate_icc_header(profile: &[u8]) -> Result<(), CodecError> {
    if profile.len() < 132
        || profile.len() > (1 << 28) - 16
        || profile[..4] != (profile.len() as u32).to_be_bytes()
        || &profile[36..40] != b"acsp"
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL ICC header or length".into(),
        ));
    }
    Ok(())
}

pub(super) fn color_bytes(color: &jxl_color::EnumColourEncoding) -> Result<Vec<u8>, CodecError> {
    let mut bits = Bits::default();
    bits.color_fields(color)?;
    bits.align();
    Ok(bits.bytes)
}

pub(super) fn icc_bytes(profile: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut bits = Bits::default();
    bits.icc(profile)?;
    bits.align();
    Ok(bits.bytes)
}

/// Write native gray, RGB or CMYK Modular samples with an embedded profile.
/// CMYK uses three color planes and one Black extra channel. As in decoded
/// planar output, maximum sample value represents zero ink on all four planes.
/// Checks profile size and signature but does not validate ICC tags.
pub fn encode_jpeg_xl_planar_with_icc(
    planes: &[Image<u32>],
    depth: Depth,
    extras: &[Info],
    profile: &[u8],
) -> Result<Vec<u8>, CodecError> {
    JpegXlModularOptions {
        icc: Some(profile),
        ..Default::default()
    }
    .encode(planes, depth, extras)
}

pub(super) mod tone;

/// Image metadata shared by the lossless Modular writer's stills and animations.
/// Applies to the whole canvas. Samples are encoded in their original order.
#[derive(Clone, Copy, Debug)]
pub struct JpegXlModularOptions<'a> {
    /// EXIF orientation from 1 to 8. Defaults to identity (1).
    pub orientation: u32,
    /// Suggested display width and height before applying orientation.
    pub intrinsic_size: Option<(u32, u32)>,
    /// Optional preview in the same native channel layout and precision.
    /// Each preview dimension must be in 1..=5440.
    pub preview: Option<&'a [Image<u32>]>,
    /// Luminance metadata stored with binary16 precision.
    pub tone_mapping: Option<&'a super::JpegXlToneMapping>,
    /// Explicit gray or RGB declaration, mutually exclusive with `icc`.
    /// See [crate::jpeg_xl_color]. Samples are already in this color space.
    pub color_encoding: Option<&'a jxl_color::EnumColourEncoding>,
    /// Embedded profile matching gray, RGB or CMYK planes. No color conversion.
    pub icc: Option<&'a [u8]>,
}

impl Default for JpegXlModularOptions<'_> {
    fn default() -> Self {
        Self {
            orientation: 1,
            intrinsic_size: None,
            preview: None,
            tone_mapping: None,
            color_encoding: None,
            icc: None,
        }
    }
}

impl<'a> Layout<'a> {
    fn set_options(&mut self, options: JpegXlModularOptions<'a>) -> Result<(), CodecError> {
        if let Some(color) = options.color_encoding {
            use jxl_color::ColourSpace;
            if options.icc.is_some()
                || !matches!(
                    (self.colors, color.colour_space),
                    (1, ColourSpace::Grey) | (3, ColourSpace::Rgb)
                )
            {
                return Err(CodecError::InvalidData(
                    "JPEG XL color declaration conflicts with ICC profile or plane count".into(),
                ));
            }
        }
        if let Some(profile) = options.icc {
            let Extras::Explicit(extras) = self.extras else {
                return Err(invalid());
            };
            let black = extras
                .iter()
                .filter(|ec| matches!(ec.ty, Channel::Black))
                .count();
            let expected = match (self.colors, black) {
                (1, 0) => b"GRAY",
                (3, 0) => b"RGB ",
                (3, 1) => b"CMYK",
                _ => return Err(invalid()),
            };
            if profile.get(16..20) != Some(expected) {
                return Err(CodecError::InvalidData(
                    "ICC color space does not match JPEG XL channels".into(),
                ));
            }
        }
        self.options = options;
        Ok(())
    }
}

impl<'a> JpegXlModularOptions<'a> {
    /// Start with the JPEG XL defaults (255 nits, zero black point) when
    /// setting tone metadata without an existing image to copy from.
    pub fn default_tone_mapping() -> super::JpegXlToneMapping {
        use jxl_oxide_common::BundleDefault;
        super::JpegXlToneMapping::default_with_context(())
    }

    fn layout(
        self,
        channels: usize,
        extras: &'a [Info],
        exp: u16,
    ) -> Result<Layout<'a>, CodecError> {
        let mut layout = Layout::planar(channels, Extras::Explicit(extras))?;
        layout.exp_bits = exp;
        layout.set_options(self)?;
        Ok(layout)
    }

    /// Encode one still with the sample representation of [encode_jpeg_xl_planar_with_metadata].
    pub fn encode(
        self,
        planes: &[Image<u32>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        encode_layout(
            planes,
            self.layout(planes.len(), extras, exp)?,
            bits,
            std::convert::identity,
            None,
        )
    }

    /// Encode an already downsampled Modular still for a full-size canvas.
    ///
    /// Supply color planes at the canvas dimensions divided by 1, 2, 4 or 8,
    /// rounding each dimension up. Extra channels use the larger of this
    /// factor and `1 << dim_shift`. Preview planes retain their own resolution.
    /// The coded samples are preserved. The decoder interpolates displayed pixels.
    pub fn encode_resampled(
        self,
        canvas: (u32, u32),
        factor: u32,
        planes: &[Image<u32>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.resampled(canvas, factor, planes, depth, extras, false)
    }

    /// Encode native planes as in [Self::encode_resampled], using nearest
    /// neighbor upsampling at the requested factor. Each color sample fills
    /// a square cell clipped to the canvas. Extra channels use the same
    /// rule on their own native grids.
    pub fn encode_nearest(
        self,
        canvas: (u32, u32),
        factor: u32,
        planes: &[Image<u32>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.resampled(canvas, factor, planes, depth, extras, true)
    }

    fn resampled(
        self,
        canvas: (u32, u32),
        factor: u32,
        planes: &[Image<u32>],
        depth: Depth,
        extras: &[Info],
        nearest: bool,
    ) -> Result<Vec<u8>, CodecError> {
        let (w, h) = canvas;
        sample_count(w, h, planes.len())?;
        if !matches!(factor, 1 | 2 | 4 | 8) {
            return Err(invalid());
        }
        let (bits, exp) = depth_fields(depth)?;
        let mut layout = self.layout(planes.len(), extras, exp)?;
        layout.up_shift = factor.trailing_zeros();
        if nearest {
            layout.nearest(std::iter::once(factor))?;
        }
        encode_layout(planes, layout, bits, std::convert::identity, Some(canvas))
    }

    /// Encode full-canvas frames as in [JpegXlAnimation::encode_planar_frames].
    pub fn encode_animation(
        self,
        timing: JpegXlAnimation,
        frames: &[(&[Image<u32>], JpegXlFrameInfo<'_>)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        timing.planar_frames(
            self,
            frames,
            bits,
            Extras::Explicit(extras),
            exp,
            std::convert::identity,
        )
    }

    /// Encode independent full-canvas frames with a separate upsampling factor
    /// per frame. Each tuple holds planes, timing and a factor as described by
    /// [Self::encode_resampled]. The preview retains its own resolution.
    pub fn encode_animation_resampled(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        frames: &[(&[Image<u32>], JpegXlFrameInfo<'_>, u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.animation_resampled(timing, canvas, frames, depth, extras, false)
    }

    /// Like [Self::encode_animation_resampled] with nearest-neighbor replication
    /// for every frame and extra channel. Factors may vary within the sequence.
    pub fn encode_animation_nearest(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        frames: &[(&[Image<u32>], JpegXlFrameInfo<'_>, u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.animation_resampled(timing, canvas, frames, depth, extras, true)
    }

    fn animation_resampled(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        frames: &[(&[Image<u32>], JpegXlFrameInfo<'_>, u32)],
        depth: Depth,
        extras: &[Info],
        nearest: bool,
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        let channels = frames.first().ok_or_else(invalid)?.0.len();
        let mut layout = self.layout(channels, extras, exp)?;
        if nearest {
            layout.nearest(frames.iter().map(|item| item.2))?;
        }
        timing.animation(
            frames,
            bits,
            layout,
            None,
            |&(planes, info, factor)| {
                LayerHeader {
                    size: canvas,
                    info,
                    ..Default::default()
                }
                .sampled(layout, planes, factor)
            },
            |&(planes, _, _), i| planes[i % channels].data()[i / channels],
        )
    }

    /// Encode cropped layers with independent upsampling. Each tuple holds a
    /// layer, its displayed size before clipping and a factor as described by
    /// [Self::encode_resampled]. Origins are in full-resolution canvas pixels.
    pub fn encode_layers_resampled(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[(JpegXlLayer<'_>, (u32, u32), u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.layers_resampled(
            timing,
            canvas,
            layers,
            depth,
            extras,
            LayerEncoding {
                nearest: false,
                references: false,
            },
        )
    }

    /// Like [Self::encode_layers_resampled], using the hidden-frame rules
    /// of [Self::encode_layers_with_references].
    pub fn encode_layers_resampled_with_references(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[(JpegXlLayer<'_>, (u32, u32), u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.layers_resampled(
            timing,
            canvas,
            layers,
            depth,
            extras,
            LayerEncoding {
                nearest: false,
                references: true,
            },
        )
    }

    /// Like [Self::encode_layers_resampled] with nearest-neighbor replication
    /// for every frame and extra channel. Factors may vary within the sequence.
    pub fn encode_layers_nearest(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[(JpegXlLayer<'_>, (u32, u32), u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.layers_resampled(
            timing,
            canvas,
            layers,
            depth,
            extras,
            LayerEncoding {
                nearest: true,
                references: false,
            },
        )
    }

    /// Like [Self::encode_layers_nearest], using the hidden-frame rules
    /// of [Self::encode_layers_with_references].
    pub fn encode_layers_nearest_with_references(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[(JpegXlLayer<'_>, (u32, u32), u32)],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.layers_resampled(
            timing,
            canvas,
            layers,
            depth,
            extras,
            LayerEncoding {
                nearest: true,
                references: true,
            },
        )
    }

    fn layers_resampled(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[(JpegXlLayer<'_>, (u32, u32), u32)],
        depth: Depth,
        extras: &[Info],
        encoding: LayerEncoding,
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        let channels = layers.first().ok_or_else(invalid)?.0.planes.len();
        let mut layout = self.layout(channels, extras, exp)?;
        if encoding.nearest {
            layout.nearest(layers.iter().map(|item| item.2))?;
        }
        timing.animation(
            layers,
            bits,
            layout,
            Some(canvas),
            |&(layer, size, factor)| {
                let mut header = LayerHeader::from_layer(layer, size);
                header.reference_only = encoding.references;
                header.sampled(layout, layer.planes, factor)
            },
            |&(layer, _, _), i| layer.planes[i % channels].data()[i / channels],
        )
    }

    /// Encode cropped updates as in [JpegXlAnimation::encode_layers].
    pub fn encode_layers(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[JpegXlLayer<'_>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.write_layers(timing, canvas, layers, depth, extras, false)
    }

    /// Like [Self::encode_layers], using JPEG XL ReferenceOnly frames for
    /// hidden replacements of every channel at the origin covering the canvas.
    /// They save converted samples to the requested slot for later blends.
    /// Partial updates, blends and the final layer retain regular headers.
    pub fn encode_layers_with_references(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[JpegXlLayer<'_>],
        depth: Depth,
        extras: &[Info],
    ) -> Result<Vec<u8>, CodecError> {
        self.write_layers(timing, canvas, layers, depth, extras, true)
    }

    fn write_layers(
        self,
        timing: JpegXlAnimation,
        canvas: (u32, u32),
        layers: &[JpegXlLayer<'_>],
        depth: Depth,
        extras: &[Info],
        references: bool,
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, exp) = depth_fields(depth)?;
        let channels = layers.first().ok_or_else(invalid)?.planes.len();
        let layout = self.layout(channels, extras, exp)?;
        timing.animation(
            layers,
            bits,
            layout,
            Some(canvas),
            |layer| {
                let mut header = LayerHeader::from_layer(*layer, layout.dimensions(layer.planes)?);
                header.reference_only = references;
                Some(header)
            },
            |layer, i| layer.planes[i % channels].data()[i / channels],
        )
    }
}

fn encode_planes<T: Copy>(
    planes: &[Image<T>],
    extras: Extras<'_>,
    bits: u16,
    exp_bits: u16,
    word: impl Fn(T) -> u32,
) -> Result<Vec<u8>, CodecError> {
    let mut layout = Layout::planar(planes.len(), extras)?;
    layout.exp_bits = exp_bits;
    encode_layout(planes, layout, bits, word, None)
}

fn validate_planes<T: Copy>(
    planes: &[Image<T>],
    layout: Layout<'_>,
    bits: u16,
    word: impl Fn(T) -> u32,
) -> Result<(u32, u32), CodecError> {
    let (w, h) = layout.dimensions(planes).ok_or_else(invalid)?;
    sample_count(w, h, planes.len())?;
    if planes.iter().enumerate().any(|(c, p)| {
        p.data()
            .iter()
            .any(|&v| !layout.valid_sample(bits, c, word(v)))
    }) {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL plane dimensions or samples".into(),
        ));
    }
    Ok((w, h))
}

fn encode_layout<T: Copy>(
    planes: &[Image<T>],
    layout: Layout<'_>,
    bits: u16,
    word: impl Fn(T) -> u32,
    canvas: Option<(u32, u32)>,
) -> Result<Vec<u8>, CodecError> {
    let size = validate_planes(planes, layout, bits, &word)?;
    let (w, h) = canvas.unwrap_or(size);
    let factor = 1 << layout.up_shift;
    if size != (w.div_ceil(factor), h.div_ceil(factor)) {
        return Err(invalid());
    }
    let sample = |i: usize| word(planes[i % planes.len()].data()[i / planes.len()]);
    let mut out = Vec::new();
    Modular::lossless(bits).still(w, h, layout, sample, &mut out)?;
    Ok(out)
}

/// Encode a standalone lossless JPEG XL grayscale still at 1–24 bits.
pub fn encode_jpeg_xl_gray<T: Copy + Into<u32>>(
    image: &Image<T>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    encode_still(image, bits, 1, |v, _| v.into())
}

/// Encode a standalone lossless JPEG XL sRGB still at 1–24 bits per channel.
pub fn encode_jpeg_xl_rgb<T: Copy + Into<u32>>(
    image: &Image<[T; 3]>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    encode_still(image, bits, 3, |v, c| v[c].into())
}

/// Encode a standalone lossless JPEG XL still with straight sRGB and alpha.
/// All four samples use `bits` significant bits (1–24), including color at zero opacity.
pub fn encode_jpeg_xl_rgba<T: Copy + Into<u32>>(
    image: &Image<[T; 4]>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    encode_still(image, bits, 4, |v, c| v[c].into())
}

/// Encode a standalone lossless JPEG XL still with grayscale and straight alpha.
/// Both samples use `bits` significant bits (1–24).
pub fn encode_jpeg_xl_gray_alpha<T: Copy + Into<u32>>(
    image: &Image<[T; 2]>,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    encode_still(image, bits, 2, |v, c| v[c].into())
}

fn encode_still<P: Copy>(
    image: &Image<P>,
    bits: u16,
    channels: usize,
    component: impl Fn(P, usize) -> u32,
) -> Result<Vec<u8>, CodecError> {
    let (w, h) = (image.width(), image.height());
    encode_samples(w, h, bits, channels, |i| {
        component(image.data()[i / channels], i % channels)
    })
}

/// Encode a lossless 1–24 bit JPEG XL still from interleaved samples.
/// Channel counts 1–4 select gray, gray with straight alpha, sRGB or sRGB
/// with straight alpha. The stride counts samples between row starts.
/// Padding is ignored and may be omitted after the last row.
pub fn encode_jpeg_xl_strided<T: Copy + Into<u32>>(
    samples: &[T],
    width: u32,
    height: u32,
    channels: usize,
    stride: usize,
    bits: u16,
) -> Result<Vec<u8>, CodecError> {
    if !(1..=4).contains(&channels) || height == 0 {
        return Err(invalid());
    }
    let row = (width as usize).checked_mul(channels).ok_or_else(invalid)?;
    let required = stride
        .checked_mul(height as usize - 1)
        .and_then(|n| n.checked_add(row))
        .ok_or_else(invalid)?;
    if row == 0 || stride < row || samples.len() < required {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL input dimensions, stride or buffer length".into(),
        ));
    }
    encode_samples(width, height, bits, channels, |i| {
        samples[i / row * stride + i % row].into()
    })
}

fn encode_samples(
    w: u32,
    h: u32,
    bits: u16,
    channels: usize,
    sample: impl Fn(usize) -> u32 + Copy,
) -> Result<Vec<u8>, CodecError> {
    let count = sample_count(w, h, channels)?;
    if !(1..=24).contains(&bits) || (0..count).any(|i| sample(i) >= (1u32 << bits)) {
        return Err(CodecError::InvalidData(
            "JPEG XL samples must fit the specified 1–24 bit precision".into(),
        ));
    }
    let mut out = Vec::new();
    Modular::lossless(bits).still(w, h, Layout::interleaved(channels), sample, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skewed_histogram_fits_the_prefix_length_limit() {
        // Without rebalancing these Fibonacci weights give a 25-bit code.
        let mut hist = [0; SYMBOLS];
        hist[..2].fill(1);
        for i in 2..26 {
            hist[i] = hist[i - 1] + hist[i - 2];
        }
        let codes = huffman(&hist);
        let mut occupied = [false; 1 << 15];
        for code in &codes[..26] {
            assert!((1..=15).contains(&code.len));
            for slot in occupied
                .iter_mut()
                .skip(code.word as usize)
                .step_by(1 << code.len)
            {
                assert!(!*slot);
                *slot = true;
            }
        }
        assert!(occupied.iter().all(|&slot| slot));
    }
}

#[test]
fn checked_decoder_reads_unprotected_mixed_blending() {
    use super::JpegXlDecoder;
    // Exercise a producer that writes the source fields as specified,
    // without applying the high-level encoder's zero-slot workaround.
    let mut stream = Bits::default();
    let layout = Layout::interleaved(2);
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 25,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    stream
        .header(4, 3, 8, layout, Some((timing, false)))
        .unwrap();
    let layer = LayerHeader {
        size: (4, 3),
        extra_blends: &[JpegXlBlend::Add],
        info: 1.into(),
        ..Default::default()
    };
    stream.frame_header(layout, Some((layer, false)), Some((4, 3)), true);
    let frame = Modular::lossless(8).frame(4, 3, layout, |_| 32, &mut stream);
    stream.append_frame(&frame).unwrap();
    let decoder = JpegXlDecoder::new_checked(&stream.bytes).unwrap();
    let pixels = decoder.rgba_frame(0).unwrap();
    assert_eq!(pixels.data(), &[[32. / 255.; 4]; 12]);
}

#[cfg(test)]
mod replay_tests {
    use super::SavedLayers;

    #[test]
    fn aggregate_replay_limits_layers_and_samples_independently() {
        for (remaining_layers, remaining_samples) in [(65, 660), (66, 659)] {
            let mut saved = SavedLayers {
                remaining_layers,
                remaining_samples,
                ..Default::default()
            };
            saved.save(0, 1, 1, true, 10);
            for i in 1..33 {
                saved.save(i, 1, 2, false, 10);
            }
            assert!(saved.borrow(1, 1).is_none());
            assert_eq!(saved.borrow(1, 0), Some((1, (0..33).collect())));
            assert!(saved.borrow(1, 0).is_none());
            // A fresh, shorter chain still fits until its source changes.
            saved.save(33, 1, 1, false, 10);
            saved.save(34, 1, 2, false, 10);
            assert_eq!(saved.borrow(1, 0), Some((1, vec![33, 34])));
            saved.overwrite(0);
            assert!(saved.borrow(1, 0).is_none());
        }
    }
}

#[test]
fn singleton_color_over_reads_replaced_alpha_source() {
    // Write mixed source fields directly, without the encoder's neutral layer.
    let extras = [Info {
        ty: Channel::Alpha {
            alpha_associated: false,
        },
        dim_shift: 1,
        bit_depth: Depth::IntegerSample { bits_per_sample: 8 },
        ..Default::default()
    }];
    let layout = Layout {
        colors: 1,
        extras: Extras::Explicit(&extras),
        options: Default::default(),
        exp_bits: 0,
        up_shift: 0,
        nearest_mask: 0,
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 25,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let mut stream = Bits::default();
    stream
        .header(2, 8, 8, layout, Some((timing, false)))
        .unwrap();
    for last in [false, true] {
        let layer = LayerHeader {
            size: (2, 8),
            blend: if last {
                JpegXlBlend::Over {
                    alpha: 0,
                    clamp: false,
                }
            } else {
                JpegXlBlend::Replace
            },
            extra_blends: &[JpegXlBlend::Replace],
            references: JpegXlReferences {
                source: 1,
                save_as: 0,
                ..Default::default()
            },
            info: u32::from(last).into(),
            ..Default::default()
        };
        stream.frame_header(layout, Some((layer, false)), Some((2, 8)), last);
        let frame =
            Modular::lossless(8).frame(2, 8, layout, |_| if last { 64 } else { 128 }, &mut stream);
        stream.append_frame(&frame).unwrap();
    }
    let opacity = 1. - (1. - 64. / 255.) * (1. - 128. / 255.);
    let gray = (64. / 255.) * (64. / 255.) / opacity;
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let frame = super::decode_jpeg_xl_frame(&stream.bytes, 0).unwrap();
        assert!((frame.rgba.data()[0][0] - gray).abs() < 0.00001);
        assert!((frame.extras[0].data()[0] - opacity).abs() < 0.00001);
    }
    let decoder = super::JpegXlDecoder::new_checked(&stream.bytes).unwrap();
    let planes = decoder.planar_frame(0).unwrap();
    assert!((planes[0].data()[0] - gray).abs() < 0.00001);
    assert!((planes[1].data()[0] - opacity).abs() < 0.00001);
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn non_alpha_blend_selectors_survive_encoding() {
    use JpegXlBlend::*;
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = Depth::IntegerSample { bits_per_sample: 8 };
    let planes: Vec<_> = (0..13).map(|i| Image::new(5, 7, 12u32 + i * 7)).collect();
    let extras: Vec<_> = (0..12)
        .map(|_| Info {
            ty: Channel::Depth,
            bit_depth: depth,
            ..Default::default()
        })
        .collect();
    for n in [1, 4, 11, 12] {
        let first = JpegXlLayer {
            planes: &planes[..=n],
            origin: (0, 0),
            blend: Replace,
            extra_blends: &[],
            references: Default::default(),
            info: 0u32.into(),
        };
        for alpha in [n as u8 - 1, n as u8] {
            for blend in [Over { alpha, clamp: true }, MulAdd { alpha, clamp: true }] {
                let last = JpegXlLayer {
                    blend,
                    info: 1u32.into(),
                    ..first
                };
                let result = timing.encode_layers((5, 7), &[first, last], depth, &extras[..n]);
                if usize::from(alpha) >= n || alpha > 10 {
                    assert!(result.is_err());
                    continue;
                }
                let bytes = result.unwrap();
                let frame = crate::decode_jpeg_xl_frame(&bytes, 0).unwrap();
                let decoded = crate::JpegXlDecoder::new_checked(&bytes)
                    .unwrap()
                    .planar_frame(0)
                    .unwrap();
                for (plane, reference) in decoded[1..].iter().zip(&frame.extras) {
                    assert!((plane.data()[0] - reference.data()[0]).abs() < 1e-5);
                }
                assert!((decoded[0].data()[0] - frame.rgba.data()[0][0]).abs() < 1e-5);
                let expected = if matches!(blend, Over { .. }) {
                    12.
                } else {
                    24.
                };
                assert!((frame.rgba.data()[0][0] * 255. - expected).abs() < 1e-4);
                let a = planes[n].data()[0] as f32 / 255.;
                let opacity = if matches!(blend, Over { .. }) {
                    1. - (1. - a) * (1. - a)
                } else {
                    a
                };
                assert!((frame.extras[n - 1].data()[0] - opacity).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn replaced_alpha_background_remains_live() {
    use JpegXlBlend::*;
    let extras = Extras::Shared(&[
        Channel::Alpha {
            alpha_associated: false,
        },
        Channel::Depth,
    ]);
    let over = Over {
        alpha: 0,
        clamp: false,
    };
    for color in [false, true] {
        let blends = [Replace, if color { Replace } else { over }];
        let layer = LayerHeader {
            size: (2, 2),
            blend: if color { over } else { Replace },
            extra_blends: &blends,
            references: JpegXlReferences {
                source: 2,
                extra_sources: &[3, 2],
                save_as: 0,
            },
            ..Default::default()
        };
        assert_eq!(layer.live_before(0, (2, 2), extras), 0b0101);
        let mut live = [0; 3];
        let dead = disposable_planes(layer, &mut live, (2, 2), extras);
        assert_eq!(live[1], 1);
        assert_eq!(dead & 1, 0);
        assert_eq!(layer.live_before(0, (3, 3), extras), 0b1100);
    }
}

#[test]
fn nearest_kernel_repeats_exact_cells_on_odd_canvas() {
    let depth = Depth::IntegerSample { bits_per_sample: 8 };
    for factor in [1u32, 2, 4, 8] {
        let width = 33u32.div_ceil(factor);
        let height = 25u32.div_ceil(factor);
        let samples = (0..width * height).map(|i| (i * 83) % 256).collect();
        let planes = [Image::from_data(width, height, samples).unwrap()];
        let bytes = JpegXlModularOptions::default()
            .encode_nearest((33, 25), factor, &planes, depth, &[])
            .unwrap();
        let check = |pixels: Image<[f32; 4]>| {
            assert_eq!((pixels.width(), pixels.height()), (33, 25));
            for (i, pixel) in pixels.data().iter().enumerate() {
                let x = (i as u32 % 33) / factor;
                let y = (i as u32 / 33) / factor;
                let expected = planes[0].data()[(y * width + x) as usize];
                assert_eq!(
                    (pixel[0] * 255.).round() as u32,
                    expected,
                    "{factor}x at {i}"
                );
            }
        };
        check(
            crate::JpegXlDecoder::new(&bytes)
                .unwrap()
                .rgba_frame(0)
                .unwrap(),
        );
        #[cfg(feature = "jpeg-xl-reference")]
        check(crate::decode_jpeg_xl_rgba(&bytes, 0).unwrap());
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn progressive_extra_channels_share_canvas_budget() {
    // RGBA alone fits, but the fifth float plane would exceed 512 MiB.
    let mut stream = Bits::default();
    stream
        .header(5500, 5000, 8, Layout::interleaved(4), None)
        .unwrap();
    stream.bytes.extend([0; 64]);
    let mut decoder = super::JpegXlProgressiveDecoder::with_extra_channels();
    let error = decoder.feed(&stream.bytes).unwrap_err();
    assert!(
        error.to_string().contains("canvas and extra channels"),
        "{error}"
    );
    assert!(decoder.extra_channels().is_empty());
    assert!(decoder.image().is_none());
}
