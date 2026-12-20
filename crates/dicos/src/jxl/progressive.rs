//! Incremental presentation through the reference JPEG XL decoder.
use super::{backend, JpegXlAlphaMode, LIMIT};
use crate::{img::Image, CodecError};
use jxl::api::{AlphaMode, Event, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, ProfileLevel};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Reading,
    Preview,
    Frame,
    Finished,
    Failed,
}

/// Decode a JPEG XL image or animation from successive byte slices.
///
/// The decoder reuses a single oriented floating-point RGBA canvas. By default it
/// exposes jxl-rs output directly, without whole-file Modular corrections.
/// Input and the output canvas are each limited to 512 MiB. After a decoding
/// error call [Self::reset] before decoding another stream.
pub struct JpegXlProgressiveDecoder {
    pub(super) decoder: JxlDecoder,
    canvas: Option<Image<[f32; 4]>>,
    // None selects all, an empty list selects only RGBA.
    selection: Option<Vec<usize>>,
    extra_info: Vec<super::JpegXlExtraChannel>,
    extras: Vec<Image<f32>>,
    output: (JpegXlAlphaMode, bool),
    decode_preview: bool,
    reading_preview: bool,
    preview: Option<Image<[f32; 4]>>,
    consumed: usize,
    replay: Option<(Vec<u8>, usize)>,
    // Expected dimensions from the backend's hidden-reference buffer error.
    oversized: Option<(usize, usize)>,
    scanner: Option<Box<jxl_oxide::JxlImage>>,
    frame: Option<(String, Option<std::time::Duration>)>,
    state: State,
}

impl Default for JpegXlProgressiveDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl JpegXlProgressiveDecoder {
    /// Preserve encoded alpha association and render spot colors.
    /// Embedded preview images are skipped.
    pub fn new() -> Self {
        Self::with_output(JpegXlAlphaMode::AsEncoded, true)
    }

    /// Retain consumed input to correct supported Modular animation blends
    /// at each visible frame. Uses the default alpha and spot settings.
    /// Each frame may reparse the prefix. Previews and unrecognized streams
    /// retain the underlying decoder output. If an oversized Modular
    /// reference requires recovery, only complete frames are returned,
    /// and callers may need to drain buffered frames with empty input.
    pub fn with_modular_replay() -> Self {
        Self::with_replay_output(JpegXlAlphaMode::AsEncoded, true)
    }

    /// Decode the RGBA canvas and all extra channels in codestream order.
    /// Preserves encoded alpha association and keeps spot inks separate.
    /// Uses [Self::with_modular_replay] correction and input retention.
    /// The canvas and extra planes together are limited to 512 MiB.
    pub fn with_extra_channels() -> Self {
        Self {
            selection: None,
            ..Self::with_replay_output(JpegXlAlphaMode::AsEncoded, false)
        }
    }

    /// As [Self::with_extra_channels], allocating output planes only for
    /// the listed zero-based source indices. Indices must be strictly
    /// increasing. [Self::feed] checks them against each new image header.
    /// An empty list still decodes RGBA with separate spot inks.
    pub fn with_selected_extra_channels(indices: &[usize]) -> Result<Self, CodecError> {
        super::reference::validate_selection(indices, None)?;
        Ok(Self {
            selection: Some(indices.to_vec()),
            ..Self::with_extra_channels()
        })
    }

    /// As [Self::with_modular_replay], with selectable alpha association
    /// and spot rendering. Alpha conversion follows spot compositing.
    pub fn with_replay_output(alpha: JpegXlAlphaMode, render_spot_colors: bool) -> Self {
        Self {
            replay: Some((Vec::new(), 0)),
            ..Self::with_output(alpha, render_spot_colors)
        }
    }

    /// Choose alpha association and spot compositing for both flushed
    /// previews and completed frames. Disabled spot inks are omitted.
    pub fn with_output(alpha: JpegXlAlphaMode, render_spot_colors: bool) -> Self {
        Self::configured(alpha, render_spot_colors, false)
    }

    /// Decode and retain an optional embedded preview with default output settings.
    /// The preview has a separate 512 MiB limit and is never a visible frame.
    pub fn with_preview() -> Self {
        Self::configured(JpegXlAlphaMode::AsEncoded, true, true)
    }

    fn configured(alpha: JpegXlAlphaMode, render_spot_colors: bool, decode_preview: bool) -> Self {
        let mut options = JxlDecoderOptions::default();
        options.skip_preview = !decode_preview;
        options.alpha_mode = match alpha {
            JpegXlAlphaMode::AsEncoded => AlphaMode::AsIs,
            JpegXlAlphaMode::Premultiplied => AlphaMode::Premultiplied,
            JpegXlAlphaMode::Straight => AlphaMode::Unpremultiplied,
        };
        options.render_spot_colors = render_spot_colors;
        options.max_profile_level = ProfileLevel::Main10;
        options.sample_limit = Some(LIMIT / size_of::<f32>());
        Self {
            decoder: JxlDecoder::new(options),
            canvas: None,
            selection: Some(Vec::new()),
            extra_info: Vec::new(),
            extras: Vec::new(),
            output: (alpha, render_spot_colors),
            decode_preview,
            reading_preview: false,
            preview: None,
            consumed: 0,
            replay: None,
            oversized: None,
            scanner: None,
            frame: None,
            state: State::Reading,
        }
    }

    /// Start another stream, retaining output settings, Modular replay mode
    /// and backend scratch allocations. Any unfinished frame is discarded.
    pub fn reset(&mut self) {
        if self.oversized.is_some() {
            *self = Self {
                selection: self.selection.take(),
                ..Self::with_replay_output(self.output.0, self.output.1)
            };
            return;
        }
        self.decoder.reset();
        self.canvas = None;
        self.extras.clear();
        self.extra_info.clear();
        self.reading_preview = false;
        self.preview = None;
        self.consumed = 0;
        if let Some(replay) = &mut self.replay {
            *replay = Default::default();
        }
        self.frame = None;
        self.state = State::Reading;
    }

    /// Consume input until a visible frame completes or more bytes are needed.
    /// Inspect [Self::frame_complete] before calling again. Pass any unconsumed
    /// suffix to the next call, including an empty slice to drain buffered
    /// frames. Zero bytes consumed without a frame means more input is needed.
    /// Once [Self::is_finished] is true, further calls consume zero bytes.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<usize, CodecError> {
        if self.is_finished() {
            return Ok(0);
        }
        if self.state == State::Failed {
            return Err(failed());
        }
        if self.frame_complete() {
            self.frame = None;
        }
        // Fail closed if processing or canvas setup fails.
        self.state = State::Failed;
        let mut input = &chunk[..chunk.len().min(LIMIT - self.consumed)];
        let offered = input.len();
        if self.oversized.is_some() {
            return self.scan_replay(chunk);
        }
        let next = loop {
            let target = if self.reading_preview {
                &mut self.preview
            } else {
                &mut self.canvas
            };
            let event = match target {
                Some(canvas) => with_buffers(canvas, &mut self.extras, |buffers| {
                    self.decoder.process(&mut input, Some(buffers), None)
                }),
                None => self.decoder.process(&mut input, None, None),
            };
            let event = match event {
                Ok(event) => event,
                Err(jxl::error::Error::InvalidOutputBufferSize(_, _, w, h, ..))
                    if self.replay.is_some() && self.animation().is_some() =>
                {
                    self.oversized = Some((w, h));
                    return self.scan_replay(chunk);
                }
                Err(e) => return Err(backend(Box::new(e))),
            };
            match event {
                Event::BasicInfo => {
                    let info = self.decoder.basic_info().ok_or_else(failed)?;
                    let (w, h) = info.size;
                    if w == 0 || h == 0 || h > LIMIT / size_of::<[f32; 4]>() / w {
                        return Err(CodecError::InvalidData(
                            "JPEG XL canvas exceeds size limit".into(),
                        ));
                    }
                    if let Some((pw, ph)) = info.preview_size.filter(|_| self.decode_preview) {
                        let (pw, ph) = if info.orientation.is_transposing() {
                            (ph, pw)
                        } else {
                            (pw, ph)
                        };
                        if pw == 0 || ph == 0 || ph > LIMIT / size_of::<[f32; 4]>() / pw {
                            return Err(CodecError::InvalidData(
                                "JPEG XL preview exceeds size limit".into(),
                            ));
                        }
                        self.preview = Some(Image::new(pw as u32, ph as u32, [0.; 4]));
                        self.reading_preview = true;
                    }
                    let count = info.extra_channels.len();
                    if let Some((prefix, _)) = self.replay.as_mut().filter(|_| count != 0) {
                        // The replay buffer holds earlier chunks. This chunk
                        // is committed only after the backend stops reading.
                        let prior = prefix.len();
                        prefix.extend_from_slice(&chunk[..offered - input.len()]);
                        self.extra_info = super::basic_info::extra_info(prefix)
                            .filter(|channels| channels.len() == count)
                            .unwrap_or_default();
                        prefix.truncate(prior);
                    }
                    let (format, selected) =
                        super::reference::output_format(count, self.selection.as_deref(), w, h)?;
                    self.extras = (0..selected)
                        .map(|_| Image::new(w as u32, h as u32, 0.))
                        .collect();
                    self.decoder
                        .set_pixel_format(format)
                        .map_err(|e| backend(Box::new(e)))?;
                    self.canvas = Some(Image::new(w as u32, h as u32, [0.; 4]));
                }
                Event::FrameHeader if self.reading_preview => continue,
                Event::FrameComplete { .. } if self.reading_preview => {
                    self.reading_preview = false;
                }
                Event::FrameHeader => {
                    let header = self.decoder.frame_header().ok_or_else(failed)?;
                    let duration = header
                        .duration
                        .map(|ms| std::time::Duration::try_from_secs_f64(ms / 1000.))
                        .transpose()
                        .map_err(|_| failed())?;
                    self.frame = Some((header.name, duration));
                }
                Event::FrameComplete { has_more_frames } => {
                    break if has_more_frames {
                        State::Frame
                    } else {
                        State::Finished
                    };
                }
                Event::NeedMoreInput { .. } => {
                    if offered < chunk.len() {
                        return Err(CodecError::InvalidData(
                            "JPEG XL input exceeds size limit".into(),
                        ));
                    }
                    break State::Reading;
                }
                Event::Complete => return Err(failed()),
            }
        };
        let n = offered - input.len();
        if let Some((data, index)) = &mut self.replay {
            if self
                .decoder
                .basic_info()
                .is_some_and(|i| i.animation.is_none())
            {
                *data = Vec::new();
            } else {
                data.extend_from_slice(&chunk[..n]);
                if matches!(next, State::Frame | State::Finished) {
                    let canvas = self.canvas.as_mut().ok_or_else(failed)?;
                    super::reference::repair_progressive(
                        data,
                        &self.decoder,
                        *index,
                        self.output,
                        None,
                        canvas.data_mut(),
                        (self.selection.as_deref(), &mut self.extras),
                    )?;
                    *index += 1;
                }
                if next == State::Finished {
                    *data = Vec::new();
                }
            }
        }
        self.state = next;
        self.consumed += n;
        Ok(n)
    }

    // Even jxl-rs scan-only mode checks hidden buffer dimensions. Use the
    // Modular parser to track complete frames without reparsing every byte.
    fn scan_replay(&mut self, chunk: &[u8]) -> Result<usize, CodecError> {
        let timing = self.animation().ok_or_else(failed)?;
        let (data, index) = self.replay.as_mut().ok_or_else(failed)?;
        let input = &chunk[..chunk.len().min(LIMIT - data.len())];
        let used = if let Some(image) = self.scanner.as_mut() {
            if image.num_loaded_keyframes() > *index {
                0
            } else {
                image.feed_bytes(input).map_err(backend)?
            }
        } else {
            let mut reader = jxl_oxide::JxlImage::builder()
                .alloc_tracker(jxl_oxide::AllocTracker::with_limit(LIMIT))
                .build_uninit();
            let old = data.len();
            data.extend_from_slice(input);
            let used = reader
                .feed_bytes(data)
                .map_err(backend)?
                .checked_sub(old)
                .ok_or_else(failed)?;
            data.truncate(old);
            let jxl_oxide::InitializeResult::Initialized(image) =
                reader.try_init().map_err(backend)?
            else {
                return Err(failed());
            };
            self.scanner = Some(Box::new(image));
            used
        };
        data.extend_from_slice(&input[..used]);
        self.consumed += used;
        let image = self.scanner.as_ref().ok_or_else(failed)?;
        if image.num_loaded_keyframes() <= *index {
            if input.len() < chunk.len() {
                return Err(failed());
            }
            self.state = State::Reading;
            return Ok(used);
        }
        let frame = image.frame_header(*index).ok_or_else(failed)?;
        let seconds = f64::from(frame.duration) * f64::from(timing.ticks_per_second_denominator)
            / f64::from(timing.ticks_per_second_numerator);
        let duration = std::time::Duration::try_from_secs_f64(seconds).map_err(|_| failed())?;
        let canvas = self.canvas.as_mut().ok_or_else(failed)?;
        super::reference::repair_progressive(
            data,
            &self.decoder,
            *index,
            self.output,
            self.oversized,
            canvas.data_mut(),
            (self.selection.as_deref(), &mut self.extras),
        )?;
        self.frame = Some((frame.name.as_str().to_owned(), Some(duration)));
        *index += 1;
        self.state = if frame.is_last {
            *data = Vec::new();
            self.scanner = None;
            State::Finished
        } else {
            State::Frame
        };
        Ok(used)
    }

    /// Render the current partial frame if the codestream allows it.
    /// Returns true only when new pixels are available. A preview can
    /// contain incomplete regions and does not establish frame completion.
    pub fn flush(&mut self) -> Result<bool, CodecError> {
        if self.state == State::Failed {
            return Err(failed());
        }
        if self.oversized.is_some() || self.reading_preview || self.frame_complete() {
            return Ok(false);
        }
        let Some(canvas) = &mut self.canvas else {
            return Ok(false);
        };
        let dirty = with_buffers(canvas, &mut self.extras, |buffers| {
            self.decoder.flush_pixels(buffers, None)
        })
        .map_err(|e| {
            self.state = State::Failed;
            backend(Box::new(e))
        })?;
        if dirty {
            self.state = State::Preview;
        }
        Ok(dirty)
    }

    /// Completed embedded preview, available until reset when using [Self::with_preview].
    pub fn preview(&self) -> Option<&Image<[f32; 4]>> {
        if self.reading_preview {
            None
        } else {
            self.preview.as_ref()
        }
    }

    /// Animation time base and loop count, if present in the image header.
    pub fn animation(&self) -> Option<super::JpegXlAnimation> {
        super::reference::animation(&self.decoder)
    }

    /// Oriented canvas size once the basic image header is available.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        self.canvas
            .as_ref()
            .map(|image| (image.width(), image.height()))
    }

    /// Name from the current visible frame header, possibly empty.
    pub fn frame_name(&self) -> Option<&str> {
        self.frame.as_ref().map(|(name, _)| name.as_str())
    }

    /// Playback duration of the current animation frame. Stills have no duration.
    pub fn frame_duration(&self) -> Option<std::time::Duration> {
        self.frame.as_ref()?.1
    }

    /// Borrow the latest flushed preview or completed frame until the next feed.
    pub fn image(&self) -> Option<&Image<[f32; 4]>> {
        match self.state {
            State::Preview | State::Frame | State::Finished => self.canvas.as_ref(),
            _ => None,
        }
    }

    /// Source descriptor by zero-based codestream index, including unselected
    /// planes. Available after the header in replay and extra-channel modes
    /// when the Modular header parser recognizes the stream, until reset.
    pub fn extra_channel_info(&self, index: usize) -> Option<&super::JpegXlExtraChannel> {
        self.extra_info.get(index)
    }

    /// Full-resolution extra planes for [Self::image], including any alpha.
    /// Selected planes follow the requested order. Empty without an extra
    /// channel constructor or when no image is available.
    pub fn extra_channels(&self) -> &[Image<f32>] {
        if self.image().is_some() {
            &self.extras
        } else {
            &[]
        }
    }

    /// Whether the current image is a complete visible frame.
    pub fn frame_complete(&self) -> bool {
        matches!(self.state, State::Frame | State::Finished)
    }

    /// Whether the last visible frame has completed.
    pub fn is_finished(&self) -> bool {
        self.state == State::Finished
    }

    /// Check for truncation after draining frames. Trailing container metadata
    /// is outside the image stream and is not validated.
    pub fn finish(&self) -> Result<(), CodecError> {
        match self.state {
            State::Finished => Ok(()),
            State::Failed => Err(failed()),
            _ => Err(CodecError::InvalidData("incomplete JPEG XL image".into())),
        }
    }
}

fn failed() -> CodecError {
    CodecError::InvalidData("invalid JPEG XL decoder state".into())
}

fn with_buffers<R>(
    canvas: &mut Image<[f32; 4]>,
    extras: &mut [Image<f32>],
    render: impl FnOnce(&mut [JxlOutputBuffer<'_>]) -> R,
) -> R {
    let height = canvas.height() as usize;
    let stride = canvas.width() as usize * size_of::<f32>();
    let rgba = JxlOutputBuffer::new(
        bytemuck::cast_slice_mut(canvas.data_mut()),
        height,
        4 * stride,
    );
    if extras.is_empty() {
        return render(&mut [rgba]);
    }
    let mut buffers = Vec::with_capacity(1 + extras.len());
    buffers.push(rgba);
    buffers.extend(extras.iter_mut().map(|plane| {
        JxlOutputBuffer::new(bytemuck::cast_slice_mut(plane.data_mut()), height, stride)
    }));
    render(&mut buffers)
}
