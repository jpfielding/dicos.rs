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
#[cfg(all(feature = "jpeg-xl-encode", feature = "jpeg-xl-compression"))]
pub use encode::recompress_jpeg_to_jpeg_xl_with_effort;
#[cfg(feature = "jpeg-xl-encode")]
pub use encode::{
    encode_jpeg_xl_cmyk, encode_jpeg_xl_cmyk_with_convention, encode_jpeg_xl_near_lossless,
    encode_jpeg_xl_with_upsampling, recompress_jpeg_to_jpeg_xl, transcode_jpeg_to_jpeg_xl,
    JpegXlCodingTransform, JpegXlColorEncoding, JpegXlDecodingSpeed, JpegXlGainMap,
    JpegXlGainMapFloats, JpegXlGainMapMetadata, JpegXlGainMapPixels, JpegXlGrain, JpegXlGroupOrder,
    JpegXlInkConvention, JpegXlLossyModular, JpegXlOrientation, JpegXlPerceptual,
    JpegXlQualityMetric, JpegXlSpeed,
};
#[cfg(feature = "jpeg-xl")]
mod modular;
#[cfg(feature = "jpeg-xl")]
pub(crate) use modular::Modular;
#[cfg(feature = "jpeg-xl")]
pub use modular::{
    encode_jpeg_xl_gray, encode_jpeg_xl_gray_alpha, encode_jpeg_xl_planar,
    encode_jpeg_xl_planar_f16, encode_jpeg_xl_planar_f32, encode_jpeg_xl_planar_float_bits,
    encode_jpeg_xl_planar_with_icc, encode_jpeg_xl_planar_with_metadata, encode_jpeg_xl_rgb,
    encode_jpeg_xl_rgba, encode_jpeg_xl_strided, JpegXlBlend, JpegXlLayer, JpegXlModularOptions,
    JpegXlReferences,
};

mod gain_map;
#[cfg(feature = "jpeg-xl-encode")]
mod gain_math;
#[cfg(feature = "jpeg-xl-encode")]
pub use decoder::decode_jpeg_xl_gain_map;
mod gain_profile;
pub use gain_map::{jpeg_xl_gain_map, with_jpeg_xl_gain_map, JpegXlGainMapBundle};
pub use jxl_color::ColourEncoding as JpegXlAlternateColor;
mod parts;
pub use parts::{with_jpeg_xl_codestream_box, with_jpeg_xl_parts};

#[cfg(feature = "jpeg-xl-reference-decode")]
mod basic_info;
mod decoder;
#[cfg(feature = "jpeg-xl-reference-decode")]
pub use basic_info::JpegXlBasicInfo;
#[cfg(feature = "jpeg-xl-reference-decode")]
mod preview;
#[cfg(feature = "jpeg-xl-reference-decode")]
mod profiles;
#[cfg(feature = "jpeg-xl-reference-decode")]
mod progressive;
#[cfg(feature = "jpeg-xl-reference-decode")]
mod seek;
#[cfg(feature = "jpeg-xl-reference-decode")]
pub use preview::decode_jpeg_xl_preview;
#[cfg(feature = "jpeg-xl-reference-decode")]
pub use progressive::JpegXlProgressiveDecoder;
#[cfg(feature = "jpeg-xl-reference-decode")]
pub use seek::JpegXlFrameIndex;
#[cfg(feature = "jpeg-xl-reference-decode")]
mod reference;
pub use decoder::{
    JpegXlAlphaMode, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlFrameInfo, JpegXlHdrType, JpegXlRegion, JpegXlToneMapping,
};
#[cfg(feature = "jpeg-xl-reference-decode")]
pub use reference::{
    decode_jpeg_xl_extra_channel, decode_jpeg_xl_extra_channel_into, decode_jpeg_xl_frame,
    decode_jpeg_xl_frames, decode_jpeg_xl_frames_with_selected_extra_channels, decode_jpeg_xl_rgba,
    decode_jpeg_xl_rgba_into, JpegXlFrame,
};

fn read_image(data: &[u8]) -> Result<JxlImage, CodecError> {
    read_image_inner(data, false)
}

fn image_reader() -> jxl_oxide::UninitializedJxlImage {
    // Another Cargo dependency may enable the backend's global Rayon pool.
    let builder = JxlImage::builder();
    #[cfg(any(not(feature = "threads"), target_family = "wasm"))]
    let builder = builder.pool(jxl_oxide::JxlThreadPool::none());
    builder
        .alloc_tracker(AllocTracker::with_limit(LIMIT))
        .build_uninit()
}

#[test]
#[cfg(feature = "jpeg-xl")]
fn decoder_pool_follows_feature_and_target() {
    let bytes = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 30u16), 8).unwrap();
    assert_eq!(
        read_image(&bytes).unwrap().pool().is_multithreaded(),
        cfg!(all(feature = "threads", not(target_family = "wasm")))
    );
}

fn read_image_inner(data: &[u8], prefix: bool) -> Result<JxlImage, CodecError> {
    let mut decoder = image_reader();
    let consumed = decoder.feed_bytes(data).map_err(backend)?;
    if !prefix && !matches!(&data[consumed..], [] | [0]) {
        return Err(invalid());
    }
    let jxl_oxide::InitializeResult::Initialized(mut image) =
        decoder.try_init().map_err(backend)?
    else {
        return Err(invalid());
    };
    // Only the incremental renderer may use already loaded keyframes
    // before the final frame and trailing boxes arrive.
    if prefix && image.num_loaded_keyframes() > 0 {
        return Ok(image);
    }
    image.finalize().map_err(backend)?;
    if !image.is_loading_done() || image.num_loaded_keyframes() == 0 {
        return Err(CodecError::InvalidData("incomplete JPEG XL image".into()));
    }
    Ok(image)
}

// A lookup-table profile cannot be represented by the decoder's
// built-in color encodings. XYB has no device samples to pass through.
fn xyb_profile(
    image: &JxlImage,
) -> Result<Option<jxl_oxide::ColorEncodingWithProfile>, CodecError> {
    if !image.image_header().metadata.xyb_encoded {
        return Ok(None);
    }
    image
        .original_icc()
        .map(|icc| {
            jxl_oxide::ColorEncodingWithProfile::with_icc(icc).map_err(|e| backend(Box::new(e)))
        })
        .transpose()
}

// Return the same target for explicit canvas replay as for backend rendering.
fn prepare_render(
    image: &mut JxlImage,
) -> Result<Option<jxl_oxide::EnumColourEncoding>, CodecError> {
    use jxl_color::{ColourEncoding, EnumColourEncoding, RenderingIntent, TransferFunction};
    let metadata = &image.image_header().metadata;
    if !metadata.xyb_encoded {
        return Ok(None);
    }
    if let ColourEncoding::Enum(color) = &metadata.colour_encoding {
        return Ok(Some(color.clone()));
    }
    let profile = xyb_profile(image)?.ok_or_else(invalid)?;
    if let ColourEncoding::Enum(color) = profile.encoding() {
        return Ok(Some(color.clone()));
    }
    // A device LUT cannot be approximated by a linear blending space.
    if (0..image.num_loaded_frames()).any(|i| {
        image.frame(i).is_some_and(|frame| {
            frame.header().blending_info.mode != jxl_oxide::frame::BlendMode::Replace
        })
    }) {
        return Err(CodecError::Unsupported(
            "JPEG XL blending requires the original ICC color space".into(),
        ));
    }
    let mut color = if image.pixel_format().is_grayscale() {
        EnumColourEncoding::gray_srgb(RenderingIntent::Relative)
    } else {
        EnumColourEncoding::srgb(RenderingIntent::Relative)
    };
    color.tf = TransferFunction::Linear;
    image.request_color_encoding(color.clone());
    Ok(Some(color))
}

fn gray_hlg(color: &jxl_color::EnumColourEncoding) -> bool {
    color.colour_space == jxl_color::ColourSpace::Grey
        && color.tf == jxl_color::TransferFunction::Hlg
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
        if self.bits as usize > std::mem::size_of::<T>() * 8 {
            return Err(invalid());
        }
        let n = sample_count(self.image.width(), self.image.height(), self.channels)?;
        let max = (1u32 << self.bits) - 1;
        let quantize =
            |&v: &f32| word((f64::from(v.clamp(0., 1.)) * f64::from(max)).round() as u32);
        let target = prepare_render(&mut self.image)?;
        if target.as_ref().is_some_and(decoder::direct_transfer) {
            // Frame::from_image excludes extra channels and animation.
            let decoder = JpegXlDecoder::from_prepared(self.image, Vec::new(), target, None)?;
            let planes = decoder.planar_frame(0)?;
            if planes.len() != self.channels
                || planes.iter().any(|p| p.data().len() != n / self.channels)
            {
                return Err(invalid());
            }
            let mut samples = Vec::with_capacity(n);
            for i in 0..n / self.channels {
                samples.extend(planes.iter().map(|p| quantize(&p.data()[i])));
            }
            return Ok(samples);
        }
        let render = self.image.render_frame(0).map_err(backend)?;
        let mut stream = render.stream();
        if stream.channels() as usize != self.channels
            || (stream.width(), stream.height()) != (self.image.width(), self.image.height())
        {
            return Err(invalid());
        }
        // The stream normalizes integer samples to [0,1]. Restore the coded
        // range. The monochrome reader handles two’s-complement sign extension.
        let mut samples = Vec::with_capacity(n);
        let mut buf = [0f32; 4096];
        while samples.len() < n {
            let len = stream.write_to_buffer(&mut buf);
            if len == 0 || len > n - samples.len() {
                return Err(invalid());
            }
            samples.extend(buf[..len].iter().map(quantize));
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
        let linear_fallback =
            xyb_profile(&frame.image)?.is_some_and(|p| !p.icc_profile().is_empty());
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
        let (jpeg, ycbcr) = reconstruct_jpeg(data, |bytes| {
            Ok(self.jxl_frame(bytes, channels, uid)?.image)
        })?;
        Ok((jpeg, channels == 3 && ycbcr))
    }
}

/// Restore the original JPEG bitstream from a standalone JPEG XL container.
/// Requires JPEG reconstruction data. This preserves progressive scans and
/// metadata without rendering pixels. Input and output are each limited to 512 MiB.
pub fn reconstruct_jpeg_from_jpeg_xl(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    if data.len() > LIMIT || crate::jxl_header::container(data, &mut [], true).is_none() {
        return Err(CodecError::InvalidData(
            "expected a JPEG XL container with JPEG reconstruction data".into(),
        ));
    }
    reconstruct_jpeg(data, |bytes| {
        let image = read_image(bytes)?;
        let channels = if image.pixel_format().is_grayscale() {
            1
        } else {
            3
        };
        count(image.width(), image.height(), channels)?;
        if image.num_loaded_frames() != 1 || image.image_header().metadata.animation.is_some() {
            return Err(CodecError::InvalidData(
                "expected a single JPEG XL frame".into(),
            ));
        }
        Ok(image)
    })
    .map(|(jpeg, _)| jpeg)
}

fn reconstruct_jpeg(
    data: &[u8],
    read: impl Fn(&[u8]) -> Result<JxlImage, CodecError>,
) -> Result<(Vec<u8>, bool), CodecError> {
    let mut image = read(data)?;
    if !matches!(
        image.jpeg_reconstruction_status(),
        JpegReconstructionStatus::Available
    ) {
        return Err(CodecError::InvalidData(
            "JPEG reconstruction unavailable".into(),
        ));
    }
    if image
        .frame_header(0)
        .is_some_and(|h| h.encoding == Encoding::VarDct && h.flags == Default::default())
    {
        let offset = image.frame_offset(0).ok_or_else(invalid)?;
        drop(image);
        image = read(&skip_smoothing(data, offset)?)?;
    }
    let header = image.frame_header(0).ok_or_else(invalid)?;
    let mut output = JpegOutput::default();
    image.reconstruct_jpeg(&mut output).map_err(backend)?;
    Ok((output.0, header.do_ycbcr))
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
    #[cfg(not(feature = "jpeg-xl"))]
    fn encode(&self, _img: &GrayImage<u16>, _w: &mut dyn Write) -> Result<(), CodecError> {
        Err(CodecError::Unsupported(
            "JPEG XL encoding requires the jpeg-xl feature".into(),
        ))
    }
    #[cfg(feature = "jpeg-xl")]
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

/// A borrowed JPEG XL container box without its size and type header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegXlBox<'a> {
    pub kind: [u8; 4],
    pub payload: &'a [u8],
}

#[cfg(feature = "jpeg-xl-compression")]
impl<'a> JpegXlBox<'a> {
    /// Return the original type and payload, borrowing uncompressed boxes.
    /// The output limit in bytes applies to both forms and is capped at 512 MiB.
    /// A compressed box must contain exactly one standard Brotli stream.
    pub fn decoded(
        self,
        limit: usize,
    ) -> Result<([u8; 4], std::borrow::Cow<'a, [u8]>), CodecError> {
        use brotli::{BrotliDecompressStream, BrotliResult, BrotliState, HeapAlloc};
        use std::borrow::Cow;

        let limit = limit.min(LIMIT);
        let oversized = || CodecError::InvalidData("JPEG XL box exceeds output limit".into());
        if self.kind != *b"brob" {
            if self.payload.len() > limit {
                return Err(oversized());
            }
            return Ok((self.kind, Cow::Borrowed(self.payload)));
        }
        let (kind, input) = self.payload.split_first_chunk::<4>().ok_or_else(invalid)?;
        if kind[..3].eq_ignore_ascii_case(b"jxl") || matches!(kind, b"ftyp" | b"jbrd" | b"brob") {
            return Err(CodecError::InvalidData(
                "reserved compressed JPEG XL box type".into(),
            ));
        }
        // A buffered Read adapter can consume bytes beyond the stream end.
        let mut state = BrotliState::new_strict(
            HeapAlloc::default(),
            HeapAlloc::default(),
            HeapAlloc::default(),
        );
        let mut remaining = input.len();
        let mut offset = 0;
        let mut total = 0;
        let mut buf = [0; 8192];
        let mut output = Vec::new();
        loop {
            let mut available = buf.len().min(limit - output.len() + 1);
            let mut written = 0;
            let result = BrotliDecompressStream(
                &mut remaining,
                &mut offset,
                input,
                &mut available,
                &mut written,
                &mut buf,
                &mut total,
                &mut state,
            );
            if written > limit - output.len() {
                return Err(oversized());
            }
            output.extend_from_slice(&buf[..written]);
            match result {
                BrotliResult::ResultSuccess if remaining == 0 => {
                    return Ok((*kind, Cow::Owned(output)))
                }
                BrotliResult::NeedsMoreOutput if written != 0 => (),
                _ => {
                    return Err(CodecError::InvalidData(
                        "invalid JPEG XL Brotli stream".into(),
                    ))
                }
            }
        }
    }
}

/// Iterate all top-level boxes in file order, including structural boxes.
/// Raw codestreams have no boxes. Compressed boxes retain their `brob` type
/// and encoded payload. This checks framing only and stops after one error.
pub fn jpeg_xl_boxes(mut data: &[u8]) -> impl Iterator<Item = Result<JpegXlBox<'_>, CodecError>> {
    let container = data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n");
    let mut done = data.starts_with(&[255, 10]);
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        done = true;
        if !container {
            return Some(Err(invalid()));
        }
        let Some((header, size)) = crate::jxl_header::box_lengths(data) else {
            return Some(Err(CodecError::InvalidData(
                "invalid JPEG XL box length".into(),
            )));
        };
        let (item, tail) = data.split_at(size);
        data = tail;
        done = tail.is_empty();
        Some(Ok(JpegXlBox {
            kind: item[4..8].try_into().unwrap(),
            payload: &item[header..],
        }))
    })
}

/// Insert opaque application boxes in slice order before existing metadata
/// and image data. Repeated types are allowed. Use [with_jpeg_xl_metadata]
/// for Exif and XML. Structural and compression boxes are reserved.
pub fn with_jpeg_xl_boxes(data: &[u8], boxes: &[JpegXlBox<'_>]) -> Result<Vec<u8>, CodecError> {
    metadata_boxes(data, None, None, boxes, plain_box)
}

fn plain_box(
    out: &mut Vec<u8>,
    kind: &[u8; 4],
    prefix: &[u8],
    bytes: &[u8],
) -> Result<(), CodecError> {
    out.extend_from_slice(&((bytes.len() + prefix.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(prefix);
    out.extend_from_slice(bytes);
    Ok(())
}

/// Add uncompressed Exif and XML (typically XMP) boxes to a standalone image.
/// Supply Exif bytes beginning at the TIFF header. Payload contents are opaque.
/// Existing boxes of the requested type are rejected to avoid ambiguity.
/// Raw codestreams are wrapped in a Level 10 container.
pub fn with_jpeg_xl_metadata(
    data: &[u8],
    exif: Option<&[u8]>,
    xml: Option<&[u8]>,
) -> Result<Vec<u8>, CodecError> {
    metadata_boxes(data, exif, xml, &[], plain_box)
}

/// Like [with_jpeg_xl_metadata], but wrap each supplied box in a Brotli
/// compressed `brob` box. The type stays outside the compressed stream.
/// Both uncompressed input and the resulting container must fit in 512 MiB.
#[cfg(feature = "jpeg-xl-compression")]
pub fn with_jpeg_xl_compressed_metadata(
    data: &[u8],
    exif: Option<&[u8]>,
    xml: Option<&[u8]>,
) -> Result<Vec<u8>, CodecError> {
    metadata_boxes(data, exif, xml, &[], compressed_box)
}

/// Like [with_jpeg_xl_boxes], but compress each payload in a separate `brob` box.
#[cfg(feature = "jpeg-xl-compression")]
pub fn with_jpeg_xl_compressed_boxes(
    data: &[u8],
    boxes: &[JpegXlBox<'_>],
) -> Result<Vec<u8>, CodecError> {
    metadata_boxes(data, None, None, boxes, compressed_box)
}

#[cfg(feature = "jpeg-xl-compression")]
fn compressed_box(
    out: &mut Vec<u8>,
    kind: &[u8; 4],
    prefix: &[u8],
    bytes: &[u8],
) -> Result<(), CodecError> {
    use std::io::Read;
    let start = out.len();
    out.extend_from_slice(b"\0\0\0\0brob");
    out.extend_from_slice(kind);
    brotli::CompressorReader::new(prefix.chain(bytes), 4096, 5, 20)
        .read_to_end(out)
        .map_err(|e| backend(Box::new(e)))?;
    if out.len() > LIMIT {
        return Err(invalid());
    }
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    Ok(())
}

fn metadata_boxes(
    data: &[u8],
    exif: Option<&[u8]>,
    xml: Option<&[u8]>,
    boxes: &[JpegXlBox<'_>],
    write_box: impl Fn(&mut Vec<u8>, &[u8; 4], &[u8], &[u8]) -> Result<(), CodecError>,
) -> Result<Vec<u8>, CodecError> {
    let mut len = data
        .len()
        .saturating_add(exif.map_or(0, <[u8]>::len))
        .saturating_add(xml.map_or(0, <[u8]>::len));
    for item in boxes {
        if item.kind[..3].eq_ignore_ascii_case(b"jxl")
            || matches!(&item.kind, b"ftyp" | b"jbrd" | b"brob" | b"Exif" | b"xml ")
        {
            return Err(CodecError::InvalidData("reserved JPEG XL box type".into()));
        }
        len = len.saturating_add(8).saturating_add(item.payload.len());
    }
    // Level 10 container header, Exif header with TIFF offset and XML header.
    const OVERHEAD: usize = 49 + 12 + 8;
    if len > LIMIT - OVERHEAD || exif == Some(&[]) {
        return Err(CodecError::InvalidData(
            "empty Exif or oversized JPEG XL file".into(),
        ));
    }
    let decoder = JpegXlDecoder::new(data)?;
    if (exif.is_some() && decoder.exif()?.is_some()) || (xml.is_some() && decoder.xml().is_some()) {
        return Err(CodecError::InvalidData("duplicate JPEG XL metadata".into()));
    }
    drop(decoder);
    let mut out = Vec::with_capacity(len + OVERHEAD);
    let mut codestream_header = Vec::new();
    let tail = if data.starts_with(&[0xff, 0x0a]) {
        parts::level10(&mut out, data.len())?;
        codestream_header = out.split_off(out.len() - 8);
        data
    } else {
        // Skip the signature, file type and optional level declaration.
        let mut offset = 12;
        for kind in [b"ftyp", b"jxll"] {
            let header = data.get(offset..offset + 8).ok_or_else(invalid)?;
            if &header[4..] != kind {
                if kind == b"ftyp" {
                    return Err(invalid());
                }
                break;
            }
            let (_, size) = crate::jxl_header::box_lengths(&data[offset..]).ok_or_else(invalid)?;
            if size < 8 || size > data.len() - offset {
                return Err(invalid());
            }
            offset += size;
        }
        out.extend_from_slice(&data[..offset]);
        &data[offset..]
    };
    for item in boxes {
        write_box(&mut out, &item.kind, &[], item.payload)?;
    }
    if let Some(bytes) = exif {
        write_box(&mut out, b"Exif", &[0; 4], bytes)?;
    }
    if let Some(bytes) = xml {
        write_box(&mut out, b"xml ", &[], bytes)?;
    }
    if out.len() > LIMIT - tail.len() - codestream_header.len() {
        return Err(CodecError::InvalidData("oversized JPEG XL file".into()));
    }
    out.extend_from_slice(&codestream_header);
    out.extend_from_slice(tail);
    Ok(out)
}
