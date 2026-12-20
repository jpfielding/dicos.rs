//! T.801 M.5.3 and M.11.10, M.11.21–22, primary and supplementary presentations.
use super::super::{ByteReader, Rect, Rendered, Sample};
use super::groups::Extension;
use super::{invalid, next_box, CodecError, DecodeOptions, JpxFile, JpxOrientation};
use std::{collections::BTreeMap, time::Duration};

/// One display update in straight RGBA. Integer samples use 0..=65535.
/// Floating-point colors preserve their range and alpha uses 0..=1.
#[derive(Debug)]
pub struct JpxFrame<S = u16> {
    pub pixels: Vec<[S; 4]>,
    /// Time from the start of this pass, unknown after an indefinite pause
    /// until the next explicit extension start.
    pub start: Option<Duration>,
    /// None requests an indefinite pause. The last still can have zero duration.
    pub duration: Option<Duration>,
}

/// One visible update, without decoding any codestream samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpxFrameInfo {
    /// Time from the start of this pass, unknown after an indefinite pause.
    pub start: Option<Duration>,
    /// None requests a pause for user input.
    pub duration: Option<Duration>,
    /// Whether the completed frame becomes the next background.
    pub persist: bool,
    /// Draws in execution order, excluding skipped layers.
    pub instructions: Vec<JpxInstructionInfo>,
}

/// A resolved draw. Coordinates are in full-resolution samples before reduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpxInstructionInfo {
    /// Zero-based layer index after resolving reuse and group repetition.
    pub layer: usize,
    pub offset: (u32, u32),
    /// Destination size, or None for the oriented crop size.
    pub size: Option<(u32, u32)>,
    /// Source rectangle (left, top, width, height), or None for the whole layer.
    pub crop: Option<(u32, u32, u32, u32)>,
    pub orientation: JpxOrientation,
}

/// A single pass through a JPX presentation. Each pass starts
/// transparent. Restart the iterator for each additional global repetition.
pub struct JpxAnimation<'f, 'a, S = u16> {
    file: &'f JpxFile<'a>,
    dimensions: [u32; 2],
    repeats: u8,
    boxes: &'a [u8],
    set: Option<Set<'a>>,
    reuse: BTreeMap<u64, usize>,
    layers: Layers,
    thread: usize,
    extensions: &'f [Extension<'a>],
    primary: Option<Vec<[S; 4]>>,
    frames_left: Option<usize>,
    time: Option<Duration>,
    position: u64,
    remaining: usize,
    max_bytes: usize,
    options: DecodeOptions,
    background: Vec<[S; 4]>,
    done: bool,
}

// Walk just this group's consecutive layers in each replica. Neither
// header repetition nor instruction repetition expands the stored data.
struct Layers {
    first: usize,
    end: usize,
    stride: usize,
    width: usize,
    used: usize,
}

impl Iterator for Layers {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.first >= self.end {
            return None;
        }
        let index = self.first + self.used;
        self.used += 1;
        if self.used == self.width {
            self.first = self.first.saturating_add(self.stride);
            self.used = 0;
        }
        Some(index)
    }
}

struct Set<'a> {
    flags: u16,
    repeats: u16,
    tick: u32,
    body: &'a [u8],
    cursor: ByteReader<'a>,
}

struct Instruction {
    offset: [u32; 2],
    size: Option<[u32; 2]>,
    persist: bool,
    duration: Option<Duration>,
    life: u32,
    next: u32,
    crop: Option<([u32; 2], [u32; 2])>,
    rotation: u32,
}

impl<'a> Set<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, CodecError> {
        let mut br = ByteReader::new(bytes);
        let flags = br.read_u16()?;
        let repeats = br.read_u16()?;
        let tick = br.read_u32()?;
        let body = &bytes[8..];
        if (flags == 0) != body.is_empty() {
            return Err(invalid());
        }

        // Normalize to T.801 (2023) Tables M.38 and M.40. The 2002
        // M.38 used bit 2 for LIFE and had no rotation. Older versions
        // of this crate used bits 4/5 for crop/rotation. Prefer the
        // current layout whenever both strides divide the instruction set.
        let fits = |bits: u16| {
            let stride = (bits & 0x0b).count_ones() * 8
                + 16 * u32::from(bits & 0x20 != 0)
                + 4 * u32::from(bits & 0x40 != 0);
            stride == 0 || body.len() % stride as usize == 0
        };
        let flags = if flags & !0x6b == 0 && fits(flags) {
            flags
        } else if flags & !0x27 == 0 && flags & 4 != 0 {
            (flags & !4) | 8
        } else if flags & !0x3b == 0 {
            (flags & 0x0b) | ((flags & 0x30) << 1)
        } else {
            return Err(invalid());
        };
        if !fits(flags) {
            return Err(invalid());
        }
        Ok(Self {
            flags,
            repeats,
            tick,
            body,
            cursor: ByteReader::new(body),
        })
    }

    fn read(&mut self) -> Result<Option<Instruction>, CodecError> {
        if self.cursor.remaining() == 0 {
            if self.repeats == 0 || self.body.is_empty() {
                return Ok(None);
            }
            if self.repeats != u16::MAX {
                self.repeats -= 1;
            }
            self.cursor = ByteReader::new(self.body);
        }
        let mut pair =
            || -> Result<_, CodecError> { Ok([self.cursor.read_u32()?, self.cursor.read_u32()?]) };
        let offset = (self.flags & 1 != 0)
            .then(&mut pair)
            .transpose()?
            .unwrap_or_default();
        let size = (self.flags & 2 != 0).then(&mut pair).transpose()?;
        let [timing, next] = if self.flags & 8 != 0 {
            pair()?
        } else {
            [1 << 31, 0]
        };
        let crop = if self.flags & 0x20 != 0 {
            Some((pair()?, pair()?))
        } else {
            None
        };
        let rotation = if self.flags & 0x40 != 0 {
            self.cursor.read_u32()?
        } else {
            0
        };
        if !matches!(rotation, 0..=4 | 16..=20) || next > 0x7fff_ffff {
            return Err(invalid());
        }
        let life = timing & 0x7fff_ffff;
        let duration = (life != 0x7fff_ffff)
            .then(|| Duration::from_millis(u64::from(life) * u64::from(self.tick)));
        Ok(Some(Instruction {
            offset,
            size,
            persist: timing >> 31 != 0,
            life,
            duration,
            next,
            crop,
            rotation,
        }))
    }
}

impl<'a> JpxFile<'a> {
    /// Read the primary Composition box, or None if absent. The byte budget
    /// applies per layer decode. The instruction budget covers the entire
    /// pass, including skips, repeats and zero-duration instructions.
    /// Reduction applies to the layer wavelet grids and the canvas. Sample
    /// limits and instruction coordinates refer to full resolution.
    pub fn animation(
        &self,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
    ) -> Result<Option<JpxAnimation<'_, 'a>>, CodecError> {
        self.start(max_bytes, max_instructions, options, u16::MAX_SAMPLES)
    }

    /// Play the primary composition with floating-point source-over blending.
    /// Mixed integer and floating-point layers are supported. See
    /// [Self::decode_layer_rgba_f32] for sample ranges.
    pub fn animation_f32(
        &self,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
    ) -> Result<Option<JpxAnimation<'_, 'a, f32>>, CodecError> {
        self.start(max_bytes, max_instructions, options, u32::MAX_SAMPLES)
    }

    fn start<S>(
        &self,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
        sample_limit: u64,
    ) -> Result<Option<JpxAnimation<'_, 'a, S>>, CodecError> {
        let Some(mut boxes) = self.composition else {
            return Ok(None);
        };
        if options.reduce > 32 {
            return Err(invalid());
        }
        let (kind, payload) = next_box(&mut boxes)?;
        if &kind != b"copt" || payload.len() != 9 {
            return Err(invalid());
        }
        let mut br = ByteReader::new(payload);
        let height = br.read_u32()?;
        let width = br.read_u32()?;
        let repeats = br.read_u8()?;
        let area = u64::from(width) * u64::from(height);
        let limit = sample_limit.min(options.max_samples.unwrap_or(usize::MAX) as u64);
        if area == 0 || area > limit / 4 {
            return Err(CodecError::InvalidData(
                "invalid JPX canvas or sample limit exceeded".into(),
            ));
        }
        let screen = Rect::origin(width, height).reduced(options.reduce.into());
        Ok(Some(JpxAnimation {
            file: self,
            dimensions: [screen.width(), screen.height()],
            repeats,
            boxes,
            set: None,
            reuse: BTreeMap::new(),
            layers: Layers {
                first: 0,
                end: if self.layer_headers.is_empty() {
                    self.top_streams
                } else {
                    self.layer_headers.len()
                },
                stride: 1,
                width: 1,
                used: 0,
            },
            thread: 0,
            extensions: &[],
            primary: None,
            frames_left: None,
            time: Some(Duration::ZERO),
            position: 0,
            remaining: max_instructions,
            max_bytes,
            options,
            background: Vec::new(),
            done: false,
        }))
    }

    /// Number of global presentation threads offered by the extensions.
    /// Zero means only primary playback is available via [Self::animation].
    pub fn presentation_count(&self) -> usize {
        self.extensions
            .iter()
            .map(|ext| ext.threads.len())
            .max()
            .unwrap_or(0)
    }

    /// Play a zero-based global presentation, including its primary prefix.
    /// The instruction limit is shared by the prefix and all extensions.
    pub fn presentation(
        &self,
        index: usize,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
    ) -> Result<JpxAnimation<'_, 'a>, CodecError> {
        self.start_presentation(
            index,
            max_bytes,
            max_instructions,
            options,
            u16::MAX_SAMPLES,
        )
    }

    /// Floating-point counterpart of [Self::presentation].
    pub fn presentation_f32(
        &self,
        index: usize,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
    ) -> Result<JpxAnimation<'_, 'a, f32>, CodecError> {
        self.start_presentation(
            index,
            max_bytes,
            max_instructions,
            options,
            u32::MAX_SAMPLES,
        )
    }

    fn start_presentation<S>(
        &self,
        index: usize,
        max_bytes: usize,
        max_instructions: usize,
        options: DecodeOptions,
        sample_limit: u64,
    ) -> Result<JpxAnimation<'_, 'a, S>, CodecError> {
        if index >= self.presentation_count() {
            return Err(invalid());
        }
        let mut animation = self
            .start(max_bytes, max_instructions, options, sample_limit)?
            .ok_or_else(invalid)?;
        animation.thread = index;
        animation.extensions = active(&self.extensions);
        Ok(animation)
    }
}

fn active<'f, 'a>(mut extensions: &'f [Extension<'a>]) -> &'f [Extension<'a>] {
    while extensions.first().is_some_and(|ext| ext.threads.is_empty()) {
        extensions = &extensions[1..];
    }
    extensions
}

impl<'f, 'a, S: Copy> JpxAnimation<'f, 'a, S> {
    /// Canvas width and height in samples after reduction.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.dimensions[0], self.dimensions[1])
    }

    /// Additional complete plays requested after this pass, or None for forever.
    pub fn repetitions(&self) -> Option<u8> {
        (self.repeats != u8::MAX).then_some(self.repeats)
    }

    fn instruction(&mut self) -> Result<Option<(usize, Instruction)>, CodecError> {
        loop {
            if let Some(set) = &mut self.set {
                if let Some(inst) = set.read()? {
                    let Some(index) = self
                        .reuse
                        .remove(&self.position)
                        .or_else(|| self.layers.next())
                    else {
                        return Ok(None);
                    };
                    self.remaining = self.remaining.checked_sub(1).ok_or_else(|| {
                        CodecError::InvalidData("JPX instruction limit exceeded".into())
                    })?;
                    if inst.next != 0 {
                        let at = self
                            .position
                            .checked_add(u64::from(inst.next))
                            .ok_or_else(invalid)?;
                        if self.reuse.insert(at, index).is_some() {
                            return Err(invalid());
                        }
                    }
                    self.position += 1;
                    return Ok(Some((index, inst)));
                }
            }
            if self.boxes.is_empty() {
                return Ok(None);
            }
            let (kind, body) = next_box(&mut self.boxes)?;
            match &kind {
                b"inst" => self.set = Some(Set::parse(body)?),
                b"copt" | b"cref" => return Err(invalid()),
                _ => {}
            }
        }
    }

    /// Select the zero-based nth remaining frame, rendering earlier frames
    /// for their persistent backgrounds. Unlike Iterator::nth this propagates
    /// errors in skipped frames. The next call resumes after the selection.
    pub fn nth_frame(&mut self, n: usize) -> Result<Option<JpxFrame<S>>, CodecError>
    where
        Self: Iterator<Item = Result<JpxFrame<S>, CodecError>>,
    {
        for _ in 0..n {
            if self.next().transpose()?.is_none() {
                return Ok(None);
            }
        }
        self.next().transpose()
    }

    /// Inspect the remaining frames without loading layer data or allocating
    /// a canvas. Instruction and timing limits still apply. Geometry relative
    /// to layer bounds and sample values are checked only during rendering.
    pub fn into_timeline(
        mut self,
    ) -> impl Iterator<Item = Result<JpxFrameInfo, CodecError>> + use<'f, 'a, S> {
        self.background = Vec::new();
        self.primary = None;
        std::iter::from_fn(move || {
            if self.done {
                return None;
            }
            let result = self.advance(|_, layer, inst, info| {
                use JpxOrientation::*;
                let orientation = match inst.rotation {
                    0 | 1 => Identity,
                    2 => Rotate90,
                    3 => Rotate180,
                    4 => Rotate270,
                    16 | 17 => FlipHorizontal,
                    18 => Transpose,
                    19 => FlipVertical,
                    20 => Transverse,
                    _ => return Err(invalid()),
                };
                info.instructions.push(JpxInstructionInfo {
                    layer,
                    offset: inst.offset.into(),
                    size: inst.size.map(Into::into),
                    crop: inst.crop.map(|([x, y], [w, h])| (x, y, w, h)),
                    orientation,
                });
                Ok(())
            });
            self.done = !matches!(result, Ok(Some(_)));
            result.transpose()
        })
    }

    fn advance(
        &mut self,
        mut visit: impl FnMut(&Self, usize, &Instruction, &mut JpxFrameInfo) -> Result<(), CodecError>,
    ) -> Result<Option<JpxFrameInfo>, CodecError> {
        loop {
            let mut frame = None;
            while let Some((index, inst)) = self.instruction()? {
                if !inst.persist && inst.life == 0 {
                    continue;
                }
                let info = frame.get_or_insert_with(|| JpxFrameInfo {
                    start: self.time,
                    duration: None,
                    persist: false,
                    instructions: Vec::new(),
                });
                info.duration = inst.duration;
                info.persist = inst.persist;
                visit(self, index, &inst, info)?;
                if inst.life != 0 {
                    break;
                }
            }
            if let Some(mut frame) = frame {
                if let Some(left) = &mut self.frames_left {
                    *left = left.checked_sub(1).ok_or_else(invalid)?;
                }
                // LIFE-START truncates earlier frames, including indefinite pauses.
                if let (Some(time), Some(ext)) = (self.time, self.extensions.first()) {
                    let limit = Duration::from_millis(ext.start_ms.into()).saturating_sub(time);
                    frame.duration = Some(frame.duration.unwrap_or(limit).min(limit));
                }
                self.time = match (self.time, frame.duration) {
                    (Some(time), Some(duration)) => {
                        Some(time.checked_add(duration).ok_or_else(invalid)?)
                    }
                    _ => None,
                };
                return Ok(Some(frame));
            }
            if self.frames_left.is_some_and(|left| left != 0) {
                return Err(invalid());
            }
            let Some((ext, rest)) = self.extensions.split_first() else {
                return Ok(None);
            };
            self.extensions = active(rest);
            // Each group inherits only the persistent primary background.
            match &self.primary {
                Some(primary) => self.background.clone_from(primary),
                None if !self.extensions.is_empty() => self.primary = Some(self.background.clone()),
                None => {}
            }
            let group = &ext.threads[self.thread.min(ext.threads.len() - 1)];
            self.layers = Layers {
                first: ext.layers.start + group.layers.start,
                end: ext.layers.end,
                stride: ext.layer_headers.len(),
                width: group.layers.len(),
                used: 0,
            };
            self.boxes = group.instructions;
            self.set = None;
            self.reuse.clear();
            self.position = 0;
            self.time = Some(Duration::from_millis(ext.start_ms.into()));
            self.frames_left = (ext.frames != 0).then_some(ext.frames);
        }
    }
}

impl<S: CanvasSample> Iterator for JpxAnimation<'_, '_, S> {
    type Item = Result<JpxFrame<S>, CodecError>;
    fn next(&mut self) -> Option<Self::Item> {
        self.next_frame(None)
    }
}

// Only the two sample types returned by the playback constructors can render.
#[allow(private_bounds)]
impl<'f, 'a, S: CanvasSample> JpxAnimation<'f, 'a, S> {
    /// Play the remaining frames using caller-provided reads for unbound
    /// external ranges, as in [JpxFile::codestream_with_ranges]. The byte
    /// budget applies per layer. A read error terminates playback.
    pub fn with_ranges<R>(
        mut self,
        mut read: R,
    ) -> impl Iterator<Item = Result<JpxFrame<S>, CodecError>> + use<'f, 'a, S, R>
    where
        R: FnMut(&str, u64, &mut [u8]) -> std::io::Result<()>,
    {
        std::iter::from_fn(move || self.next_frame(Some(&mut read)))
    }

    fn next_frame(
        &mut self,
        mut read: Option<&mut super::RangeReader<'_>>,
    ) -> Option<Result<JpxFrame<S>, CodecError>> {
        if self.done {
            return None;
        }
        let mut canvas = None;
        let result = self
            .advance(|pass, index, inst, _| {
                let image = S::render(
                    pass.file,
                    index,
                    pass.max_bytes,
                    pass.options,
                    read.as_deref_mut(),
                )?;
                let pixels = canvas.get_or_insert_with(|| {
                    if pass.background.is_empty() {
                        vec![[S::default(); 4]; (pass.dimensions[0] * pass.dimensions[1]) as usize]
                    } else {
                        pass.background.clone()
                    }
                });
                inst.draw(&image, pass.options.reduce.into(), pixels, pass.dimensions)
            })
            .map(|frame| {
                frame.map(|info| {
                    // M.5.3.2.1: the closing instruction controls persistence for
                    // the entire update, including preceding zero-life draws.
                    let pixels = canvas.unwrap();
                    // A terminal zero-life still has no following canvas.
                    if info.persist
                        && (!self.extensions.is_empty()
                            || !self.boxes.is_empty()
                            || self
                                .set
                                .as_ref()
                                .is_some_and(|set| set.repeats != 0 || set.cursor.remaining() != 0))
                    {
                        self.background.clone_from(&pixels);
                    }
                    JpxFrame {
                        pixels,
                        start: info.start,
                        duration: info.duration,
                    }
                })
            });
        if !matches!(result, Ok(Some(_))) {
            self.done = true;
        }
        result.transpose()
    }
}

impl Instruction {
    fn draw<S: CanvasSample>(
        &self,
        image: &Rendered<S, 4>,
        shift: u32,
        canvas: &mut [[S; 4]],
        screen: [u32; 2],
    ) -> Result<(), CodecError> {
        let bounds = image.bounds;
        let source = bounds.reduced(shift);
        let ([left, top], [w, h]) = self
            .crop
            .unwrap_or(([0; 2], [bounds.width(), bounds.height()]));
        if w == 0
            || h == 0
            || w > bounds.width().saturating_sub(left)
            || h > bounds.height().saturating_sub(top)
            || source.is_empty()
            || image.pixels.len() as u64 != source.area()
        {
            return Err(invalid());
        }
        let rot = self.rotation & 15;
        let oriented = |w, h| if matches!(rot, 2 | 4) { [h, w] } else { [w, h] };
        let size = self.size.unwrap_or_else(|| oriented(w, h));
        if size.contains(&0) {
            return Err(invalid());
        }
        // The instruction uses full-resolution layer coordinates. Reduce both
        // absolute crop endpoints to keep the codestream's sampling phase.
        let x0 = bounds.x0 + left;
        let y0 = bounds.y0 + top;
        let crop = Rect {
            x0,
            y0,
            x1: x0 + w,
            y1: y0 + h,
        }
        .reduced(shift);
        // Extend the nearest edge sample when a magnified crop is narrower
        // than a reduced sample and falls between two grid points.
        let left = (crop.x0 - source.x0).min(source.width() - 1);
        let top = (crop.y0 - source.y0).min(source.height() - 1);
        let w = crop.width().max(1);
        let h = crop.height().max(1);
        let [rw, rh] = oriented(w, h);

        // An unclipped destination can extend beyond u32::MAX. Keep the
        // original scale when clipping and round adjacent edges identically.
        let axis = |offset: u32, size: u32| {
            let scale = 1u64 << shift;
            let start = u64::from(offset).div_ceil(scale);
            let end = (u64::from(offset) + u64::from(size)).div_ceil(scale);
            (start as u32, (end - start) as u32)
        };
        let (ox, width) = axis(self.offset[0], size[0]);
        let (oy, height) = axis(self.offset[1], size[1]);
        if width == 0 || height == 0 {
            return Ok(());
        }
        // Sample at destination pixel centers, clipping only the destination.
        let map = |x: u32, src: u32, dst: u32| {
            ((u64::from(x) * u64::from(src) + u64::from(src) / 2) / u64::from(dst)) as u32
        };
        for y in 0..height.min(screen[1].saturating_sub(oy)) {
            let v = map(y, rh, height);
            for x in 0..width.min(screen[0].saturating_sub(ox)) {
                let mut u = map(x, rw, width);
                if self.rotation & 16 != 0 {
                    u = rw - 1 - u;
                }
                let (sx, sy) = match rot {
                    2 => (v, h - 1 - u),
                    3 => (w - 1 - u, h - 1 - v),
                    4 => (w - 1 - v, u),
                    _ => (u, v),
                };
                let src = image.pixels[((top + sy) * source.width() + left + sx) as usize];
                let dst = &mut canvas[((oy + y) * screen[0] + ox + x) as usize];
                S::composite(dst, src, image.max as u64);
            }
        }
        Ok(())
    }
}

trait CanvasSample: Copy + Default {
    fn render(
        file: &JpxFile<'_>,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        read: Option<&mut super::RangeReader<'_>>,
    ) -> Result<Rendered<Self, 4>, CodecError>;
    fn composite(dst: &mut [Self; 4], src: [Self; 4], max: u64);
}

impl CanvasSample for u16 {
    fn render(
        file: &JpxFile<'_>,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        read: Option<&mut super::RangeReader<'_>>,
    ) -> Result<Rendered<Self, 4>, CodecError> {
        let mut read = read;
        let layer = file.layer(index, max_bytes, &mut read)?;
        file.render_layer(index, &layer, opts, read)
    }

    fn composite(dst: &mut [Self; 4], src: [Self; 4], max: u64) {
        over(dst, src, max)
    }
}

impl CanvasSample for f32 {
    fn render(
        file: &JpxFile<'_>,
        index: usize,
        max_bytes: usize,
        opts: DecodeOptions,
        read: Option<&mut super::RangeReader<'_>>,
    ) -> Result<Rendered<Self, 4>, CodecError> {
        let mut read = read;
        let layer = file.layer(index, max_bytes, &mut read)?;
        file.render_float(index, &layer, opts, read)
    }

    fn composite(dst: &mut [Self; 4], src: [Self; 4], _max: u64) {
        if src[3] == 0. {
            return;
        }
        // Avoid evaluating the color of a transparent background, including NaNs.
        if src[3] == 1. || dst[3] == 0. {
            *dst = src;
            return;
        }
        let a = f64::from(src[3]);
        let back = f64::from(dst[3]) * (1. - a);
        let alpha = a + back;
        for c in 0..3 {
            dst[c] = ((f64::from(src[c]) * a + f64::from(dst[c]) * back) / alpha) as f32;
        }
        dst[3] = alpha as f32;
    }
}

// Straight source-over with one rounding step per output channel.
fn over(dst: &mut [u16; 4], src: [u16; 4], max: u64) {
    const FULL: u64 = u16::MAX as u64;
    let a = u64::from(src[3]);
    if a == 0 {
        return;
    }
    let back = u64::from(dst[3]) * (max - a);
    let alpha = a * FULL + back;
    for c in 0..3 {
        let value = u64::from(src[c]) * a * FULL * FULL + u64::from(dst[c]) * back * max;
        dst[c] = ((value + alpha * max / 2) / (alpha * max)) as u16;
    }
    dst[3] = ((alpha + max / 2) / max) as u16;
}

#[cfg(test)]
mod tests {
    use super::{over, Set};

    fn instructions(flags: u16, words: &[u32]) -> Vec<u8> {
        let mut bytes = flags.to_be_bytes().to_vec();
        bytes.extend([0, 0, 0, 0, 0, 5]);
        bytes.extend(words.iter().flat_map(|word| word.to_be_bytes()));
        bytes
    }

    #[test]
    fn current_and_legacy_instruction_layouts() {
        for (flags, rotation) in [(0x68, 18), (0x38, 18), (0x24, 0)] {
            let mut words = vec![0x8000_0003, 2, 1, 2, 4, 5];
            if rotation != 0 {
                words.push(rotation);
            }
            let bytes = instructions(flags, &words);
            let mut set = Set::parse(&bytes).unwrap();
            let inst = set.read().unwrap().unwrap();
            assert_eq!(inst.duration.unwrap().as_millis(), 15);
            assert!(inst.persist);
            assert_eq!(inst.next, 2);
            assert_eq!(inst.crop, Some(([1, 2], [4, 5])));
            assert_eq!(inst.rotation, rotation);
            assert!(set.read().unwrap().is_none());
        }
    }

    #[test]
    fn current_crop_wins_over_four_legacy_rotations() {
        let bytes = instructions(0x20, &[1, 2, 3, 4]);
        let mut set = Set::parse(&bytes).unwrap();
        let inst = set.read().unwrap().unwrap();
        assert_eq!(inst.crop, Some(([1, 2], [3, 4])));
        assert_eq!(inst.rotation, 0);
        assert!(set.read().unwrap().is_none());
        for flags in [0x20, 0x40] {
            let bytes = instructions(flags, &[18]);
            let mut set = Set::parse(&bytes).unwrap();
            assert_eq!(set.read().unwrap().unwrap().rotation, 18);
        }
    }

    #[test]
    fn inconsistent_or_truncated_layouts_are_rejected() {
        for flags in [0x0c, 0x14, 0x44, 0x50, 0x80] {
            assert!(Set::parse(&instructions(flags, &[0; 8])).is_err());
        }
        for flags in [0x04, 0x24, 0x28, 0x60, 0x68] {
            assert!(Set::parse(&instructions(flags, &[0])).is_err());
        }
    }

    #[test]
    fn straight_alpha_keeps_precision_at_full_range() {
        let mut pixel = [65535; 4];
        over(&mut pixel, [65535; 4], 65535);
        assert_eq!(pixel, [65535; 4]);
        pixel = [0, 0, 65535, 43690];
        over(&mut pixel, [255, 0, 0, 85], 255);
        assert_eq!(pixel, [28086, 0, 37449, 50972]);
        over(&mut pixel, [255, 255, 255, 0], 255);
        assert_eq!(pixel, [28086, 0, 37449, 50972]);
    }
}
