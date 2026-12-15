//! Standalone JPEG XL images and DICOM still frames (DICOM PS3.5 §§8.2.15 and A.4.12).
use crate::{tag, transfer, Codec, CodecError, Dataset, DicosError, GrayImage, PixelData, Vr};
use jxl_oxide::{
    frame::Encoding, image::BitDepth, AllocTracker, JpegReconstructionStatus, JxlImage, PixelFormat,
};
use std::io::Write;

const LIMIT: usize = 512 << 20;

fn backend(source: Box<dyn std::error::Error + Send + Sync>) -> CodecError {
    CodecError::Backend {
        codec: "JPEG XL",
        source,
    }
}

fn invalid() -> CodecError {
    CodecError::InvalidData("JPEG XL frame disagrees with image layout or transfer syntax".into())
}

fn count(w: u32, h: u32, channels: usize) -> Result<usize, CodecError> {
    if w > u16::MAX.into() || h > u16::MAX.into() || !matches!(channels, 1 | 3) {
        return Err(invalid());
    }
    sample_count(w, h, channels)
}

fn sample_count(w: u32, h: u32, channels: usize) -> Result<usize, CodecError> {
    if w == 0
        || h == 0
        || !(1..=259).contains(&channels)
        || u64::from(w) * u64::from(h) > (LIMIT / 4 / channels) as u64
    {
        return Err(invalid());
    }
    Ok(w as usize * h as usize * channels)
}

#[cfg(feature = "jpeg-xl-encode")]
mod encode;
#[cfg(feature = "jpeg-xl-encode")]
pub use encode::{encode_jpeg_xl_cmyk, JpegXlPerceptual};
mod modular;
pub(crate) use modular::Modular;
pub use modular::{
    encode_jpeg_xl_gray, encode_jpeg_xl_gray_alpha, encode_jpeg_xl_planar,
    encode_jpeg_xl_planar_f16, encode_jpeg_xl_planar_f32, encode_jpeg_xl_planar_float_bits,
    encode_jpeg_xl_planar_with_metadata, encode_jpeg_xl_rgb, encode_jpeg_xl_rgba, JpegXlBlend,
    JpegXlLayer, JpegXlReferences,
};

mod decoder;
pub use decoder::{
    JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType,
    JpegXlFrameInfo,
};

fn read_image(data: &[u8]) -> Result<JxlImage, CodecError> {
    // Read every box, including reconstruction metadata after the last frame.
    let mut decoder = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(LIMIT))
        .build_uninit();
    let consumed = decoder.feed_bytes(data).map_err(backend)?;
    if !matches!(&data[consumed..], [] | [0]) {
        return Err(invalid());
    }
    let jxl_oxide::InitializeResult::Initialized(mut image) =
        decoder.try_init().map_err(backend)?
    else {
        return Err(invalid());
    };
    image.finalize().map_err(backend)?;
    if !image.is_loading_done() || image.num_loaded_keyframes() == 0 {
        return Err(CodecError::InvalidData("incomplete JPEG XL image".into()));
    }
    Ok(image)
}

// A lookup-table profile cannot be represented by the decoder's
// built-in color encodings. XYB has no device samples to pass through.
fn needs_linear_fallback(image: &JxlImage) -> Result<bool, CodecError> {
    if !image.image_header().metadata.xyb_encoded {
        return Ok(false);
    }
    let Some(icc) = image.original_icc() else {
        return Ok(false);
    };
    let profile =
        jxl_oxide::ColorEncodingWithProfile::with_icc(icc).map_err(|e| backend(Box::new(e)))?;
    Ok(!profile.icc_profile().is_empty())
}

fn prepare_render(image: &mut JxlImage) -> Result<(), CodecError> {
    if needs_linear_fallback(image)? {
        use jxl_oxide::{color::TransferFunction, EnumColourEncoding, RenderingIntent};
        let mut color = if image.pixel_format().is_grayscale() {
            EnumColourEncoding::gray_srgb(RenderingIntent::Relative)
        } else {
            EnumColourEncoding::srgb(RenderingIntent::Relative)
        };
        color.tf = TransferFunction::Linear;
        image.request_color_encoding(color);
    }
    Ok(())
}

struct Frame {
    image: JxlImage,
    bits: u16,
    channels: usize,
}

impl Frame {
    fn read(data: &[u8], w: u32, h: u32, channels: usize, uid: &str) -> Result<Self, CodecError> {
        count(w, h, channels)?;
        let image = read_image(data)?;
        if (image.width(), image.height()) != (w, h) {
            return Err(invalid());
        }
        Self::from_image(image, channels, uid)
    }

    fn from_image(image: JxlImage, channels: usize, uid: &str) -> Result<Self, CodecError> {
        let meta = &image.image_header().metadata;
        let BitDepth::IntegerSample { bits_per_sample } = meta.bit_depth else {
            return Err(invalid());
        };
        let bits = bits_per_sample as u16;
        if image.num_loaded_keyframes() != 1
            || meta.animation.is_some()
            || !meta.ec_info.is_empty()
            || !(1..=24).contains(&bits)
            || !matches!(
                (channels, image.pixel_format()),
                (1, PixelFormat::Gray) | (3, PixelFormat::Rgb)
            )
            || (channels == 3 && bits < 8)
        {
            return Err(invalid());
        }
        let header = image.frame_header(0).ok_or_else(invalid)?;
        if uid == transfer::JPEG_XL_LOSSLESS
            && (meta.xyb_encoded
                || header.encoding != Encoding::Modular
                || header.do_ycbcr
                || header.upsampling != 1
                || header.restoration_filter.gab.enabled()
                || header.restoration_filter.epf.enabled())
        {
            return Err(invalid());
        }
        if uid == transfer::JPEG_XL_JPEG_RECOMPRESSION
            && (bits != 8
                || !matches!(
                    image.jpeg_reconstruction_status(),
                    JpegReconstructionStatus::Available
                ))
        {
            return Err(invalid());
        }
        Ok(Self {
            image,
            bits,
            channels,
        })
    }

    fn samples<T>(mut self, word: impl Fn(u32) -> T) -> Result<Vec<T>, CodecError> {
        prepare_render(&mut self.image)?;
        if self.bits as usize > std::mem::size_of::<T>() * 8 {
            return Err(invalid());
        }
        let n = sample_count(self.image.width(), self.image.height(), self.channels)?;
        let render = self.image.render_frame(0).map_err(backend)?;
        let mut stream = render.stream();
        if stream.channels() as usize != self.channels
            || (stream.width(), stream.height()) != (self.image.width(), self.image.height())
        {
            return Err(invalid());
        }
        // The stream normalizes integer samples to [0,1]. Restore the coded
        // range. The monochrome reader handles two’s-complement sign extension.
        let max = (1u32 << self.bits) - 1;
        let mut samples = Vec::with_capacity(n);
        let mut buf = [0f32; 4096];
        while samples.len() < n {
            let len = stream.write_to_buffer(&mut buf);
            if len == 0 || len > n - samples.len() {
                return Err(invalid());
            }
            samples.extend(
                buf[..len]
                    .iter()
                    .map(|&v| word((f64::from(v.clamp(0., 1.)) * f64::from(max)).round() as u32)),
            );
        }
        Ok(samples)
    }
}

// libjxl can enable adaptive LF smoothing for grayscale and RGB JPEG recompression.
// jxl-jbr requires SkipAdaptiveLFSmoothing even though this display filter
// never changes the quantized JPEG coefficients. In a reconstruction-only
// copy, expand the regular VarDCT frame's zero U64 flags to encode 0x80.
// The eight extra bits leave all later fields at the same bit alignment.
fn skip_smoothing(data: &[u8], mut offset: usize) -> Result<Vec<u8>, CodecError> {
    let mut start = 0;
    while let Some(header) = data.get(start..).and_then(|s| s.get(..8)) {
        let size = u32::from_be_bytes(header[..4].try_into().unwrap());
        let (header_len, len) =
            crate::jxl_header::box_lengths(&data[start..]).ok_or_else(invalid)?;
        let end = start + len;
        let payload = match &header[4..] {
            b"jxlc" => start + header_len,
            b"jxlp" => start + header_len + 4,
            _ => {
                start = end;
                continue;
            }
        };
        let part = end.checked_sub(payload).ok_or_else(invalid)?;
        if offset >= part {
            offset -= part;
            start = end;
            continue;
        }
        let at = payload + offset;
        if data[at] & 0x3f != 0 {
            return Err(invalid());
        }
        let mut copy = data.to_vec();
        match size {
            0 => {}
            1 => copy[start + 8..start + 16].copy_from_slice(&(len as u64 + 1).to_be_bytes()),
            _ => copy[start..start + 4]
                .copy_from_slice(&size.checked_add(1).ok_or_else(invalid)?.to_be_bytes()),
        }
        // U64 selector 2 stores 17 + u(8), following four frame header bits.
        let flags = ((128u16 - 17) << 6) | (2 << 4);
        copy[at] = (flags >> 8) as u8 | (data[at] & 0xc0);
        copy.insert(at, flags as u8);
        return Ok(copy);
    }
    Err(invalid())
}

// Keep the output bound separate from the decoder's working memory budget.
#[derive(Default)]
struct JpegOutput(Vec<u8>);

impl Write for JpegOutput {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > LIMIT - self.0.len() {
            return Err(std::io::Error::other(
                "JPEG reconstruction exceeds size limit",
            ));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Dataset {
    fn jxl_frame(&self, data: &[u8], channels: usize, uid: &str) -> Result<Frame, CodecError> {
        let frame = Frame::read(
            data,
            self.columns().unwrap_or(0).into(),
            self.rows().unwrap_or(0).into(),
            channels,
            uid,
        )?;
        let recompressed = uid == transfer::JPEG_XL_JPEG_RECOMPRESSION;
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        let allocated = self.bits_allocated().unwrap_or(0);
        let layout = match channels {
            1 => {
                (photo == Some("MONOCHROME2") || (!recompressed && photo == Some("MONOCHROME1")))
                    && !self.contains(tag::PLANAR_CONFIGURATION)
                    && matches!(self.pixel_representation(), Some(0 | 1))
            }
            3 => {
                self.get_u16(tag::PLANAR_CONFIGURATION) == Some(0)
                    && self.pixel_representation() == Some(0)
                    && (matches!(photo, Some("RGB" | "XYB"))
                        || photo
                            == Some(if recompressed {
                                "YBR_FULL_422"
                            } else {
                                "YBR_RCT"
                            }))
            }
            _ => false,
        };
        if !layout
            || !matches!(allocated, 1 | 8 | 16 | 24)
            || frame.bits > allocated
            || self.get_u16(tag::BITS_STORED) != Some(frame.bits)
            || self.get_u16(tag::HIGH_BIT) != Some(frame.bits - 1)
            || (recompressed && (allocated != 8 || self.pixel_representation() != Some(0)))
        {
            return Err(invalid());
        }
        Ok(frame)
    }

    #[cfg(feature = "icc")]
    pub(crate) fn jxl_srgb_frame(
        &self,
        index: usize,
        mut conversion: Option<rusty_icc::Transform>,
    ) -> Result<crate::RgbImage, DicosError> {
        use jxl_oxide::{EnumColourEncoding, RenderingIntent};

        if self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(3) {
            return Err(invalid().into());
        }
        let data = self
            .encapsulated_sources()?
            .get(index)
            .ok_or_else(invalid)?;
        let mut frame = self.jxl_frame(data, 3, self.transfer_syntax().uid())?;
        let linear_fallback = needs_linear_fallback(&frame.image)?;
        let image = &mut frame.image;
        // Linear fallback samples are not in the original device space.
        // Convert XYB directly, without an intermediate device transform.
        if linear_fallback || conversion.is_none() {
            conversion = match image.original_icc() {
                Some(profile) if !image.image_header().metadata.xyb_encoded => {
                    Some(crate::icc::rgb_transform(profile)?)
                }
                _ => {
                    image.request_color_encoding(EnumColourEncoding::srgb(
                        RenderingIntent::Relative,
                    ));
                    None
                }
            };
        }
        let render = image.render_frame(0).map_err(backend)?;
        let mut stream = render.stream();
        if stream.channels() != 3
            || (stream.width(), stream.height()) != (image.width(), image.height())
        {
            return Err(invalid().into());
        }
        crate::icc::render_float(image.width(), image.height(), conversion.as_ref(), |buf| {
            if stream.write_to_buffer(buf) != buf.len() {
                return Err(invalid().into());
            }
            Ok(())
        })
    }

    pub(crate) fn jxl_samples<T>(
        &self,
        data: &[u8],
        channels: usize,
        word: impl Fn(u32) -> T,
    ) -> Result<Vec<T>, CodecError> {
        self.jxl_frame(data, channels, self.transfer_syntax().uid())?
            .samples(word)
    }

    /// Return the ICC profile embedded in a JPEG XL frame without rendering
    /// its pixels. Predefined color encodings have no embedded profile.
    /// The dataset's own ICC Profile attribute is available via [Self::icc_profile].
    pub fn jpeg_xl_icc_profile(&self, index: usize) -> Result<Option<Vec<u8>>, DicosError> {
        let syntax = self.transfer_syntax();
        if !syntax.is_jpeg_xl() {
            return Err(DicosError::UnsupportedTransferSyntax(syntax.uid().into()));
        }
        let data = self
            .encapsulated_sources()?
            .get(index)
            .ok_or_else(invalid)?;
        let channels = self.get_u16(tag::SAMPLES_PER_PIXEL).ok_or_else(invalid)?;
        let frame = self.jxl_frame(data, usize::from(channels), syntax.uid())?;
        Ok(frame.image.original_icc().map(<[u8]>::to_vec))
    }

    /// Recover the original JPEG bytes from a JPEG XL frame with reconstruction data.
    /// This preserves JPEG markers, metadata and entropy-coded bytes.
    pub fn reconstruct_jpeg_frame(&self, index: usize) -> Result<Vec<u8>, DicosError> {
        let data = self.jpeg_sources()?.get(index).ok_or_else(invalid)?;
        self.reconstruct(data, self.transfer_syntax().uid())
            .map(|(jpeg, _)| jpeg)
    }

    /// Restore every original JPEG Baseline frame without decoding pixels or
    /// repeating lossy compression. Preserves instance identity and compression
    /// history. On error, including progressive JPEG, the dataset is unchanged.
    pub fn restore_jpeg_baseline(&mut self) -> Result<(), DicosError> {
        let sources = self.jpeg_sources()?;
        if self.bits_allocated() != Some(8)
            || self.get_u16(tag::BITS_STORED) != Some(8)
            || self.pixel_representation() != Some(0)
        {
            return Err(invalid().into());
        }
        let mut frames = Vec::with_capacity(sources.len());
        let mut ycbcr = None;
        for data in sources {
            let (jpeg, transform) = self.reconstruct(data, self.transfer_syntax().uid())?;
            if ycbcr
                .replace(transform)
                .is_some_and(|previous| previous != transform)
            {
                return Err(invalid().into());
            }
            frames.push(jpeg);
        }
        crate::jpeg_header::validate_frames(self, transfer::JPEG_BASELINE, 8, &frames)?;
        // JPEG itself can leave component meaning unspecified (PS3.5 §8.2.1).
        // Preserve explicit Baseline photometry, even when libjxl guessed a
        // different transform for an unmarked stream.
        if matches!(
            self.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("XYB" | "YBR_RCT")
        ) {
            let photo = if ycbcr.ok_or_else(invalid)? {
                "YBR_FULL_422"
            } else {
                "RGB"
            };
            self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        }
        self.replace_pixel_storage(
            transfer::JPEG_BASELINE,
            Vr::OB,
            PixelData::encapsulated(frames, vec![]),
        );
        Ok(())
    }

    fn jpeg_sources(&self) -> Result<&[Vec<u8>], DicosError> {
        if !matches!(
            self.transfer_syntax().uid(),
            transfer::JPEG_XL_JPEG_RECOMPRESSION | transfer::JPEG_XL
        ) {
            return Err(DicosError::UnsupportedTransferSyntax(
                self.transfer_syntax().uid().into(),
            ));
        }
        self.encapsulated_sources()
    }

    fn encapsulated_sources(&self) -> Result<&[Vec<u8>], DicosError> {
        let frames = self
            .pixel_data()
            .and_then(PixelData::encapsulated_frames)
            .ok_or_else(invalid)?;
        let count = match self.get(tag::NUMBER_OF_FRAMES) {
            Some(e) => e.value.as_u32().ok_or_else(invalid)?,
            None => 1,
        };
        if frames.is_empty() || frames.len() != count as usize {
            return Err(invalid().into());
        }
        Ok(frames)
    }

    fn reconstruct(&self, data: &[u8], uid: &str) -> Result<(Vec<u8>, bool), DicosError> {
        let channels = usize::from(self.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or(0));
        let mut frame = self.jxl_frame(data, channels, uid)?;
        if matches!(
            frame.image.jpeg_reconstruction_status(),
            JpegReconstructionStatus::Available
        ) && frame
            .image
            .frame_header(0)
            .is_some_and(|h| h.encoding == Encoding::VarDct && h.flags == Default::default())
        {
            let offset = frame.image.frame_offset(0).ok_or_else(invalid)?;
            drop(frame);
            frame = self.jxl_frame(&skip_smoothing(data, offset)?, channels, uid)?;
        }
        let header = frame.image.frame_header(0).ok_or_else(invalid)?;
        let mut output = JpegOutput::default();
        frame.image.reconstruct_jpeg(&mut output).map_err(backend)?;
        Ok((output.0, channels == 3 && header.do_ycbcr))
    }
}

pub(crate) enum Adapter {
    Frame(&'static str),
    Sniffed,
}
impl Codec for Adapter {
    fn name(&self) -> &str {
        "JPEG XL"
    }
    fn transfer_syntax_uid(&self) -> &str {
        match self {
            Self::Frame(uid) => uid,
            Self::Sniffed => transfer::JPEG_XL,
        }
    }
    fn encode(&self, img: &GrayImage<u16>, w: &mut dyn Write) -> Result<(), CodecError> {
        if self.transfer_syntax_uid() == transfer::JPEG_XL_JPEG_RECOMPRESSION {
            return Err(CodecError::Unsupported(
                "JPEG recompression requires a JPEG bitstream".into(),
            ));
        }
        if matches!(self, Self::Frame(_)) {
            count(img.width(), img.height(), 1)?;
        }
        let mut bytes = Vec::new();
        Modular::lossless(16).encode(
            img.width(),
            img.height(),
            1,
            |i| u32::from(img.data()[i]),
            &mut bytes,
        )?;
        w.write_all(&bytes)?;
        Ok(())
    }
    fn decode(&self, data: &[u8], w: u32, h: u32) -> Result<GrayImage<u16>, CodecError> {
        let frame = match self {
            Self::Frame(uid) => Frame::read(data, w, h, 1, uid)?,
            Self::Sniffed => {
                let image = read_image(data)?;
                let (width, height) = (image.width(), image.height());
                if (w != 0 && w != width) || (h != 0 && h != height) {
                    return Err(invalid());
                }
                let n = sample_count(width, height, 1)?;
                if (w == 0 || h == 0) && n > (64 << 20) / size_of::<u16>() {
                    return Err(CodecError::InvalidData(
                        "inferred JPEG XL output exceeds 64 MiB".into(),
                    ));
                }
                Frame::from_image(image, 1, transfer::JPEG_XL)?
            }
        };
        GrayImage::from_data(
            frame.image.width(),
            frame.image.height(),
            frame.samples(|v| v as u16)?,
        )
        .ok_or_else(invalid)
    }
}
