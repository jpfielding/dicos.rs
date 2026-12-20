//! Seekable presentation of JPEG XL animations.
use super::{backend, invalid, reference, JpegXlAlphaMode, LIMIT};
use crate::{img::Image, CodecError};
use jxl::api::{
    Event, JxlColorType, JxlDecoder, JxlDecoderOptions, ProfileLevel, VisibleFrameInfo,
};

/// A visible-frame index over borrowed JPEG XL bytes.
///
/// Construction scans frame headers without rendering the animation. A successful
/// scan does not validate compressed pixels. The decoder reuses reference frames
/// between requests. Modular blend corrections can still replay earlier layers.
pub struct JpegXlFrameIndex<'a> {
    data: &'a [u8],
    frames: Vec<VisibleFrameInfo>,
    info: super::JpegXlBasicInfo,
    pub(super) decoder: JxlDecoder,
    selection: Option<Vec<usize>>,
    header_len: usize,
    extra_info: std::cell::OnceCell<Vec<super::JpegXlExtraChannel>>,
    fallback: Option<Box<super::JpegXlDecoder>>,
    recovered_keys: Vec<bool>,
    replayed: Option<(usize, Vec<Image<f32>>)>,
    primary: std::cell::OnceCell<Option<super::JpegXlDecoder>>,
    width: usize,
    height: usize,
}

impl<'a> JpegXlFrameIndex<'a> {
    /// Index a complete still image or animation in a raw stream or container.
    pub fn new(data: &'a [u8]) -> Result<Self, CodecError> {
        let mut input = data;
        let (decoder, width, height, _) =
            reference::prepare::<[f32; 4]>(&mut input, None, false, JxlColorType::Rgba)?;
        let header_len = data.len() - input.len();
        let mut options = JxlDecoderOptions::default();
        options.max_profile_level = ProfileLevel::Main10;
        options.sample_limit = Some(LIMIT / size_of::<f32>());
        options.scan_frames_only = true;
        let mut scanner = JxlDecoder::new(options);
        let mut input = data;
        let mut index_bytes = 0;
        let mut counted = 0;
        loop {
            let event = match scanner.process(&mut input, None, None) {
                Ok(event) => event,
                Err(error @ jxl::error::Error::InvalidOutputBufferSize(..)) => {
                    let primary = reference::repair_decoder(data, &decoder);
                    let last = primary
                        .as_ref()
                        .map_or(0, |p| p.frame_count().saturating_sub(1));
                    reference::oversized(backend(Box::new(error)), primary.as_ref(), last)?;
                    let primary = primary.ok_or_else(invalid)?;
                    if !primary.image.is_loading_done() {
                        return Err(invalid());
                    }
                    return Ok(Self {
                        data,
                        frames: Vec::new(),
                        info: super::basic_info::info(decoder.basic_info().ok_or_else(invalid)?),
                        decoder,
                        selection: None,
                        header_len,
                        extra_info: std::cell::OnceCell::new(),
                        recovered_keys: Self::keyframes(&primary)?,
                        fallback: Some(Box::new(primary)),
                        replayed: None,
                        primary: std::cell::OnceCell::new(),
                        width,
                        height,
                    });
                }
                Err(error) => return Err(backend(Box::new(error))),
            };
            let frames = scanner.scanned_frames();
            for frame in &frames[counted..] {
                index_bytes += size_of::<VisibleFrameInfo>() + frame.name.len();
                if index_bytes > LIMIT {
                    return Err(invalid());
                }
            }
            counted = frames.len();
            match event {
                Event::Complete => break,
                Event::NeedMoreInput { .. } => return Err(invalid()),
                Event::FrameComplete {
                    has_more_frames: false,
                } => break,
                _ => (),
            }
        }
        let frames = scanner.scanned_frames();
        if !frames.last().is_some_and(|f| f.is_last) {
            return Err(invalid());
        }
        Ok(Self {
            data,
            frames: frames.to_vec(),
            info: super::basic_info::info(decoder.basic_info().ok_or_else(invalid)?),
            decoder,
            selection: None,
            header_len,
            extra_info: std::cell::OnceCell::new(),
            recovered_keys: Vec::new(),
            fallback: None,
            replayed: None,
            primary: std::cell::OnceCell::new(),
            width,
            height,
        })
    }

    /// Animation time base and loop count, if present in the image header.
    pub fn animation(&self) -> Option<super::JpegXlAnimation> {
        super::reference::animation(&self.decoder)
    }

    /// Oriented display width and height in pixels.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    /// Number of visible frames, excluding hidden reference layers.
    pub fn len(&self) -> usize {
        self.fallback
            .as_ref()
            .map_or(self.frames.len(), |p| p.frame_count())
    }

    /// Whether the index contains no visible frames.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// UTF-8 frame name, empty if unnamed.
    pub fn frame_name(&self, index: usize) -> Option<&str> {
        if let Some(p) = &self.fallback {
            return Some(p.frame_info(index)?.name);
        }
        Some(&self.frames.get(index)?.name)
    }

    /// Display duration in animation ticks.
    pub fn duration_ticks(&self, index: usize) -> Option<u32> {
        if let Some(p) = &self.fallback {
            return Some(p.frame_info(index)?.duration_ticks);
        }
        Some(self.frames.get(index)?.duration_ticks)
    }

    /// Whether seeking here can restore the reference slots without
    /// decoding an earlier visible frame. Hidden layers may still be needed.
    pub fn is_keyframe(&self, index: usize) -> Option<bool> {
        self.frames
            .get(index)
            .map(|frame| frame.is_keyframe)
            .or_else(|| self.recovered_keys.get(index).copied())
    }

    fn keyframes(primary: &super::JpegXlDecoder) -> Result<Vec<bool>, CodecError> {
        let mut flags = Vec::with_capacity(primary.frame_count());
        // Bits 0–3 represent reference slots, 4–7 low-frequency slots.
        // Track which populated slots still depend on an earlier visible frame.
        let mut populated = 0u16;
        let mut earlier = 0u16;
        for i in 0..primary.image.num_loaded_frames() {
            let h = primary.image.frame(i).ok_or_else(invalid)?.header();
            let write = if h.can_reference() {
                1 << h.save_as_reference
            } else if h.lf_level != 0 {
                1 << (3 + h.lf_level)
            } else {
                0
            };
            let mut reads = if h.flags.patches() { 0xf } else { 0 };
            if h.flags.use_lf_frame() {
                reads |= 1 << (4 + h.lf_level);
            }
            let (color, extras) = primary.blends(i, h);
            let modes = std::iter::once(color).chain(extras);
            if h.frame_type.is_normal_frame()
                && (h.have_crop
                    || modes
                        .clone()
                        .any(|b| b.mode != jxl_oxide::frame::BlendMode::Replace))
            {
                for b in modes {
                    reads |= 1 << b.source;
                }
            }
            populated |= write;
            if h.is_keyframe() {
                // A seek also restores slots kept for future frames.
                flags.push(earlier & (!write | reads) == 0);
                earlier = populated;
            } else if earlier & reads == 0 {
                earlier &= !write;
            } else {
                earlier |= write;
            }
        }
        Ok(flags)
    }

    /// Byte offset of the frame header in the original file.
    pub fn file_offset(&self, index: usize) -> Option<u64> {
        if let Some(p) = &self.fallback {
            let raw = p.image.frame_by_keyframe(index)?.index();
            let mut offset = p.image.frame_offset(raw)?;
            if self.data.starts_with(&[0xff, 0x0a]) {
                return Some(offset as u64);
            }
            let mut pos = 0;
            while pos < self.data.len() {
                let data = &self.data[pos..];
                let (header, len) = crate::jxl_header::box_lengths(data)?;
                let skip = match &data[4..8] {
                    b"jxlc" => header,
                    b"jxlp" => header + 4,
                    _ => len,
                };
                let payload = len.checked_sub(skip)?;
                if offset < payload {
                    return Some((pos + skip + offset) as u64);
                }
                offset -= payload;
                pos += len;
            }
            return None;
        }
        Some(self.frames.get(index)?.file_offset)
    }

    /// Render a zero-based visible frame, decoding dependencies as needed.
    /// Discard the index after a pixel decoding error.
    pub fn rgba_frame(&mut self, index: usize) -> Result<Image<[f32; 4]>, CodecError> {
        Ok(self.render(index, None)?.rgba)
    }

    /// Seek to a visible frame and return all planes in codestream order,
    /// including alpha. Spot inks remain separate, as in [super::decode_jpeg_xl_frame].
    /// Switching between this and [Self::rgba_frame] resets cached references.
    /// Discard the index after a pixel decoding error.
    pub fn frame(&mut self, index: usize) -> Result<reference::JpegXlFrame, CodecError> {
        let indices: Vec<_> = (0..self.info.extra_channel_count).collect();
        self.render(index, Some(&indices))
    }

    /// Render RGBA and selected full-resolution extras in codestream order.
    /// Indices must be strictly increasing. Spot inks remain separate even
    /// with an empty selection. Changing the selection resets cached references.
    pub fn frame_with_selected_extra_channels(
        &mut self,
        index: usize,
        indices: &[usize],
    ) -> Result<reference::JpegXlFrame, CodecError> {
        reference::validate_selection(indices, Some(self.info.extra_channel_count))?;
        self.render(index, Some(indices))
    }

    /// Source descriptor by codestream index, independent of output selection.
    /// Returns None if the header parser cannot read the descriptor.
    pub fn extra_channel_info(&self, index: usize) -> Option<&super::JpegXlExtraChannel> {
        if index >= self.info.extra_channel_count {
            return None;
        }
        self.extra_info
            .get_or_init(|| {
                super::basic_info::extra_info(&self.data[..self.header_len])
                    .filter(|v| v.len() == self.info.extra_channel_count)
                    .unwrap_or_default()
            })
            .get(index)
    }

    /// Render as in [Self::rgba_frame], converting RGB after blending and spot compositing.
    pub fn rgba_frame_with_alpha(
        &mut self,
        index: usize,
        mode: JpegXlAlphaMode,
    ) -> Result<Image<[f32; 4]>, CodecError> {
        let mut rgba = self.rgba_frame(index)?;
        mode.convert(&mut rgba, self.info.alpha_associated);
        Ok(rgba)
    }

    /// Render as in [Self::frame], converting RGB only. Extra planes are unchanged.
    pub fn frame_with_alpha(
        &mut self,
        index: usize,
        mode: JpegXlAlphaMode,
    ) -> Result<reference::JpegXlFrame, CodecError> {
        let mut frame = self.frame(index)?;
        mode.convert(&mut frame.rgba, self.info.alpha_associated);
        Ok(frame)
    }

    /// Properties of the indexed header before pixel decoding.
    pub fn basic_info(&self) -> &super::JpegXlBasicInfo {
        &self.info
    }

    fn replay_frame(
        &mut self,
        index: usize,
        selection: Option<&[usize]>,
    ) -> Result<reference::JpegXlFrame, CodecError> {
        let primary = self.fallback.as_ref().ok_or_else(invalid)?;
        let extras = selection.unwrap_or_default().len();
        if index >= primary.frame_count()
            || self.width * self.height > LIMIT / size_of::<f32>() / (4 + extras)
        {
            return Err(invalid());
        }
        if self.replayed.as_ref().is_none_or(|(i, _)| *i != index) {
            // Release the previous canvas before replay allocates references.
            self.replayed = None;
            self.replayed = Some((index, primary.replay_planes(index)?));
        }
        let (_, planes) = self.replayed.as_ref().ok_or_else(invalid)?;
        Ok(reference::replayed_frame(primary, planes, selection))
    }

    fn render(
        &mut self,
        index: usize,
        selection: Option<&[usize]>,
    ) -> Result<reference::JpegXlFrame, CodecError> {
        if self.fallback.is_some() {
            return self.replay_frame(index, selection);
        }
        let target = self.frames.get(index).ok_or_else(invalid)?.seek_target;
        if self.selection.as_deref() != selection {
            let (format, _) = reference::output_format(
                self.info.extra_channel_count,
                Some(selection.unwrap_or_default()),
                self.width,
                self.height,
            )?;
            let mut input = self.data;
            let mut decoder = reference::prepare_header(&mut input, selection.is_some())?;
            decoder
                .set_pixel_format(format)
                .map_err(|e| backend(Box::new(e)))?;
            self.decoder = decoder;
            self.selection = selection.map(<[usize]>::to_vec);
        }
        let offset = self
            .decoder
            .start_new_frame(target)
            .map_err(|e| backend(Box::new(e)))?;
        let offset = usize::try_from(offset).map_err(|_| invalid())?;
        let mut input = self.data.get(offset..).ok_or_else(invalid)?;
        let shape = (self.width, self.height, selection.unwrap_or_default().len());
        let result = reference::read_frame(&mut self.decoder, &mut input, 0, shape);
        let primary = self
            .primary
            .get_or_init(|| reference::repair_decoder(self.data, &self.decoder));
        let ((mut rgba, mut extras), _) = match result {
            Ok(frame) => frame,
            Err(error) => {
                reference::oversized(error, primary.as_ref(), index)?;
                // A failed render invalidates the backend seek cache.
                self.fallback = self.primary.take().flatten().map(Box::new);
                return self.replay_frame(index, selection);
            }
        };
        reference::repair(
            primary.as_ref(),
            index,
            None,
            selection.is_some(),
            |channel, lane, values| {
                if let Some(lane) = lane {
                    reference::copy_lane(lane, rgba.data_mut(), values);
                }
                if let Some(c) = channel.and_then(|c| selection?.binary_search(&c).ok()) {
                    extras[c].data_mut().copy_from_slice(values);
                }
            },
        )?;
        Ok(reference::JpegXlFrame { rgba, extras })
    }
}
