//! Perceptual JPEG XL and reversible JPEG transcoding.
mod distance;
mod grain;
mod gray_float;
mod icc;
mod metadata;
mod tone;
mod tools;
pub use grain::JpegXlGrain;
pub use tools::{JpegXlDecodingSpeed, JpegXlQualityMetric};
mod gain;
pub use gain::{
    JpegXlColorEncoding, JpegXlGainMap, JpegXlGainMapFloats, JpegXlGainMapMetadata,
    JpegXlGainMapPixels,
};
mod near;
mod patches;
mod progression;
mod splines;
mod upsampling;
pub use jixel::CodingTransform as JpegXlCodingTransform;
pub use progression::{JpegXlGroupOrder, JpegXlLossyModular};
pub use upsampling::encode_jpeg_xl_with_upsampling;

pub use jixel::{
    InkConvention as JpegXlInkConvention, Orientation as JpegXlOrientation, Speed as JpegXlSpeed,
};
pub use near::encode_jpeg_xl_near_lossless;

use super::{backend, count, invalid, Frame, LIMIT};
use crate::{
    color::{encode_frames, validate_rgb},
    gray::validate_frames,
    tag, transfer, CodecError, Dataset, DicosError, GrayImage, PixelData, RgbImage, Vr,
};
use std::sync::{Arc, OnceLock};

fn encoder(bits: u16, quality: u8) -> Result<jixel::EncodeConfig, DicosError> {
    if !matches!(bits, 8 | 10 | 12 | 16) || !(1..=100).contains(&quality) {
        return Err(DicosError::Validation(
            "JPEG XL requires 8, 10, 12 or 16 bits and quality 1..=100".into(),
        ));
    }
    Ok(config(quality))
}

fn config(quality: u8) -> jixel::EncodeConfig {
    jixel::EncodeConfig::default()
        .with_num_threads(1)
        // Keep the RGB declaration for bilevel gray artwork, disable alpha
        // template synthesis and stay within jxl-oxide's palette syntax.
        .with_progressive(true)
        .with_glyph_templates(false)
        .with_function_fields_portable(true)
        .with_quality(f32::from(quality))
}

/// Standalone perceptual JPEG XL writer. The quality setting is shared
/// across calls and imposes no absolute error bound on reconstructed color.
pub struct JpegXlPerceptual {
    config: jixel::EncodeConfig,
    explicit_transform: bool,
}

impl JpegXlPerceptual {
    /// Choose a quality from 1 through 100.
    pub fn new(quality: u8) -> Result<Self, CodecError> {
        if !(1..=100).contains(&quality) {
            return Err(CodecError::InvalidData(
                "JPEG XL quality must be 1..=100".into(),
            ));
        }
        Ok(Self {
            config: config(quality),
            explicit_transform: false,
        })
    }

    /// Declare how to display the stored samples without rotating the input.
    /// The default is [JpegXlOrientation::Normal].
    pub fn with_orientation(mut self, orientation: JpegXlOrientation) -> Self {
        self.config = self.config.with_orientation(orientation);
        self
    }

    /// Choose encoder speed versus compression density. The default is
    /// [JpegXlSpeed::Fast]. Apply patch overrides after choosing the speed.
    pub fn with_speed(mut self, speed: JpegXlSpeed) -> Self {
        self.config = self.config.with_speed(speed);
        self
    }

    /// Use HLG-encoded gray or BT.2020 RGB samples with straight, linear alpha
    /// if present. Supply full-range integer codes or normalized float codes.
    /// The display peak controls the HLG system gamma. It must be positive,
    /// at most 65,504 nits and remain positive after binary16 rounding.
    /// Replaces any previous HDR setting and excludes CMYK.
    pub fn with_hlg(self, peak_nits: f32) -> Result<Self, CodecError> {
        self.with_hdr(jixel::ColorEncoding::bt2020_hlg(), peak_nits)
    }

    /// Set the maximum number of encoding threads including the caller.
    /// Defaults to one. The budget is capped at available parallelism and
    /// WebAssembly uses a single thread.
    pub fn with_threads(mut self, threads: std::num::NonZeroUsize) -> Self {
        let available = if cfg!(target_family = "wasm") {
            1
        } else {
            std::thread::available_parallelism().map_or(1, usize::from)
        };
        self.config = self.config.with_num_threads(threads.get().min(available));
        self
    }

    /// Use PQ-encoded gray or BT.2020 RGB samples with straight, linear alpha
    /// if present. Full-scale integer codes and float 1.0 represent 10,000
    /// nits regardless of the declared display peak. Renderers may compress
    /// highlights above that peak. The peak must be positive,
    /// at most 65,504 nits and remain positive after binary16 rounding.
    /// Replaces any previous HDR setting and excludes CMYK.
    pub fn with_pq(self, peak_nits: f32) -> Result<Self, CodecError> {
        self.with_hdr(jixel::ColorEncoding::bt2020_pq(), peak_nits)
    }

    /// Set display peak, black level and linear threshold without changing
    /// the transfer function. A later HLG or PQ call replaces only the peak.
    pub fn with_tone_mapping(
        mut self,
        tone: &super::JpegXlToneMapping,
    ) -> Result<Self, CodecError> {
        let [peak, minimum, threshold] = super::modular::tone::checked(tone)?;
        self.config = self
            .config
            .with_intensity_target(peak.to_f32())
            .with_min_nits(minimum.to_f32())
            .with_relative_to_max_display(tone.relative_to_max_display)
            .with_linear_below(threshold.to_f32());
        Ok(self)
    }

    fn hdr_transfer(&self) -> bool {
        matches!(
            self.config.color_encoding.transfer,
            jixel::TransferFunction::Smpte2084 | jixel::TransferFunction::Hlg
        )
    }

    fn with_hdr(self, encoding: jixel::ColorEncoding, peak_nits: f32) -> Result<Self, CodecError> {
        self.require_no_icc()?;
        // Use the same peak for the transfer function and the binary16 header.
        let peak = half::f16::from_f32(peak_nits).to_f32();
        if !peak.is_finite()
            || peak <= 0.
            || peak < self.config.min_nits
            || peak_nits > half::f16::MAX.to_f32()
        {
            return Err(CodecError::InvalidData(
                "JPEG XL peak must fit positive finite binary16 and cover the black level".into(),
            ));
        }
        Ok(Self {
            config: self
                .config
                .with_color_encoding(encoding)
                .with_intensity_target(peak),
            ..self
        })
    }

    /// Encode gray, gray-alpha, RGB or RGBA pixels at 8, 10, 12 or 16 bits.
    /// Alpha is straight. Exactly replicated values may be stored at lower precision.
    pub fn encode<const N: usize>(
        &self,
        image: &crate::img::Image<[u16; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.validate_progression(N)?;
        self.validate_icc(N)?;
        let samples = checked_samples(image, bits)?;
        self.finish_tone(encode_integer(
            samples,
            image.width(),
            image.height(),
            N,
            bits,
            &self.config,
        )?)
    }

    /// Encode perceptual CMYK with the matching CMYK ICC profile. Supply
    /// 8-, 10-, 12- or 16-bit ink amounts, with zero indicating no ink.
    /// All four channels may change, including the black separation.
    /// HLG and PQ settings are incompatible with CMYK.
    pub fn encode_cmyk(
        &self,
        image: &crate::img::Image<[u16; 4]>,
        bits: u16,
        profile: &[u8],
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_cmyk_with_convention(image, bits, profile, JpegXlInkConvention::Amount)
    }

    /// As [Self::encode_cmyk], accepting either ink amounts or inverted
    /// samples. Use [JpegXlInkConvention::Inverted] for native JPEG XL
    /// separations, where zero means full ink.
    pub fn encode_cmyk_with_convention(
        &self,
        image: &crate::img::Image<[u16; 4]>,
        bits: u16,
        profile: &[u8],
        convention: JpegXlInkConvention,
    ) -> Result<Vec<u8>, CodecError> {
        self.validate_direct_transform()?;
        self.require_no_icc()?;
        self.validate_progression(4)?;
        if self.hdr_transfer() {
            return Err(CodecError::InvalidData(
                "JPEG XL CMYK cannot use HLG or PQ".into(),
            ));
        }
        // Direct CMY avoids the renderer's three-channel YCbCr truncation
        // path, which assumes a no-op ICC transform has at most 3 outputs.
        let config = self
            .config
            .clone()
            .with_coding_transform(jixel::CodingTransform::Rgb);
        self.finish_tone(encode_cmyk(image, bits, profile, convention, &config)?)
    }

    /// Encode normalized gray, gray-alpha, RGB or RGBA as binary16 or binary32 color.
    /// All inputs must be finite and in 0..=1. Straight alpha is quantized
    /// to 16-bit integer opacity. Gray-alpha always uses VarDCT, even if lossy
    /// Modular is requested. Use Modular for unbounded float samples.
    pub fn encode_float<const N: usize>(
        &self,
        image: &crate::img::Image<[f32; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.validate_progression(N)?;
        self.validate_icc(N)?;
        super::sample_count(image.width(), image.height(), N)?;
        let samples = image.data().as_flattened();
        if samples.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(CodecError::InvalidData(
                "JPEG XL perceptual samples must be in 0..=1".into(),
            ));
        }
        if N == 2 {
            return self.encode_gray_alpha_float(samples, image.width(), image.height(), bits);
        }
        self.encode_float_samples(image, bits)
    }

    /// Encode extended linear sRGB as binary16 or binary32 VarDCT.
    /// Color samples must be in -0.5..=7.5. Gray is stored as replicated RGB.
    /// Straight gray-alpha or RGBA opacity must be in 0..=1. It is quantized
    /// to 16 bits
    /// and coded losslessly by default. Colors behind zero opacity may change.
    /// Direct RGB coding preserves negative values and highlight headroom.
    /// HLG, PQ and lossy Modular settings are incompatible with this method.
    pub fn encode_linear_float<const N: usize>(
        &self,
        image: &crate::img::Image<[f32; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        self.validate_direct_transform()?;
        self.require_no_icc()?;
        self.validate_progression(N)?;
        super::sample_count(image.width(), image.height(), N)?;
        if self.hdr_transfer() || self.config.lossy_modular != JpegXlLossyModular::Off {
            return Err(CodecError::InvalidData(
                "extended linear JPEG XL requires VarDCT without HLG or PQ".into(),
            ));
        }
        for pixel in image.data() {
            let colors = if N <= 2 { 1 } else { 3 };
            if pixel.iter().take(colors).any(|v| !(-0.5..=7.5).contains(v))
                || (matches!(N, 2 | 4) && !(0.0..=1.0).contains(&pixel[N - 1]))
            {
                return Err(CodecError::InvalidData(
                    "invalid extended linear JPEG XL sample or opacity".into(),
                ));
            }
        }
        let linear = Self {
            config: self
                .config
                .clone()
                .with_color_encoding(jixel::ColorEncoding::srgb_linear())
                .with_alpha_distance(self.config.alpha_distance.unwrap_or(0.0))
                .with_coding_transform(jixel::CodingTransform::Rgb),
            explicit_transform: true,
        };
        if N == 1 {
            // Declare RGB in the codestream so every decoder returns three lanes.
            super::sample_count(image.width(), image.height(), 3)?;
            let pixels = image.data().iter().map(|p| [p[0]; 3]).collect();
            let rgb = crate::img::Image::from_data(image.width(), image.height(), pixels)
                .ok_or_else(invalid)?;
            return linear.encode_float_samples(&rgb, bits);
        }
        if N == 2 {
            super::sample_count(image.width(), image.height(), 4)?;
            let pixels = image
                .data()
                .iter()
                .map(|p| [p[0], p[0], p[0], p[1]])
                .collect();
            let rgba = crate::img::Image::from_data(image.width(), image.height(), pixels)
                .ok_or_else(invalid)?;
            return linear.encode_float_samples(&rgba, bits);
        }
        linear.encode_float_samples(image, bits)
    }

    fn encode_float_samples<const N: usize>(
        &self,
        image: &crate::img::Image<[f32; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        let samples = image.data().as_flattened();
        let (w, h) = (image.width() as usize, image.height() as usize);
        let config = &self.config;
        let bytes = match (N, bits) {
            (1, 16) => jixel::encode_image_gray_f16(samples, w, h, config),
            (1, 32) => jixel::encode_image_gray_f32(samples, w, h, config),
            (3, 16) => jixel::encode_image_f16(samples, w, h, config),
            (3, 32) => jixel::encode_image_f32(samples, w, h, config),
            (4, 16) => jixel::encode_image_with_alpha_f16(samples, w, h, config),
            (4, 32) => jixel::encode_image_with_alpha_f32(samples, w, h, config),
            _ => {
                return Err(CodecError::InvalidData(
                    "expected 16- or 32-bit gray, RGB or RGBA".into(),
                ))
            }
        }
        .map_err(|e| backend(Box::new(e)))?;
        self.finish_tone(bytes)
    }
}

fn checked_samples<const N: usize>(
    image: &crate::img::Image<[u16; N]>,
    bits: u16,
) -> Result<&[u16], CodecError> {
    super::sample_count(image.width(), image.height(), N)?;
    let samples = image.data().as_flattened();
    if !matches!(N, 1..=4)
        || !matches!(bits, 8 | 10 | 12 | 16)
        || samples.iter().any(|&v| u32::from(v) >= (1 << bits))
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG XL channels, precision or sample".into(),
        ));
    }
    Ok(samples)
}

fn encode_integer(
    samples: &[u16],
    width: u32,
    height: u32,
    channels: usize,
    bits: u16,
    config: &jixel::EncodeConfig,
) -> Result<Vec<u8>, CodecError> {
    let (w, h) = (width as usize, height as usize);
    match (channels, bits) {
        (_, 8) => {
            let pixels: Vec<u8> = samples.iter().map(|&x| x as u8).collect();
            match channels {
                1 => jixel::encode_image_gray(&pixels, w, h, config),
                2 => jixel::encode_image_gray_alpha(&pixels, w, h, config),
                3 => jixel::encode_image(&pixels, w, h, config),
                4 => jixel::encode_image_with_alpha(&pixels, w, h, config),
                _ => return Err(invalid()),
            }
        }
        (1, 10) => jixel::encode_image_gray_10bit(samples, w, h, config),
        (1, 12) => jixel::encode_image_gray_12bit(samples, w, h, config),
        (1, 16) => jixel::encode_image_gray_16bit(samples, w, h, config),
        (2, 10) => jixel::encode_image_gray_alpha_10bit(samples, w, h, config),
        (2, 12) => jixel::encode_image_gray_alpha_12bit(samples, w, h, config),
        (2, 16) => jixel::encode_image_gray_alpha_16bit(samples, w, h, config),
        (3, 10) => jixel::encode_image_10bit(samples, w, h, config),
        (3, 12) => jixel::encode_image_12bit(samples, w, h, config),
        (3, 16) => jixel::encode_image_16bit(samples, w, h, config),
        (4, 10) => jixel::encode_image_with_alpha_10bit(samples, w, h, config),
        (4, 12) => jixel::encode_image_with_alpha_12bit(samples, w, h, config),
        (4, 16) => jixel::encode_image_with_alpha_16bit(samples, w, h, config),
        _ => return Err(invalid()),
    }
    .map_err(|e| backend(Box::new(e)))
}

fn replicated(bits: u16, samples: &[u16]) -> bool {
    bits == 16 && samples.iter().all(|x| x % 257 == 0)
}

fn encode(
    samples: &[u16],
    width: u32,
    height: u32,
    channels: usize,
    bits: u16,
    config: &jixel::EncodeConfig,
) -> Result<Vec<u8>, CodecError> {
    count(width, height, channels)?;
    // jixel reduces replicated 8-bit words to an 8-bit codestream. Keep
    // the declared 16-bit precision using reversible Modular for that frame.
    if replicated(bits, samples) {
        let mut out = Vec::new();
        super::Modular::lossless(bits).encode(
            width,
            height,
            channels,
            |i| u32::from(samples[i]),
            &mut out,
        )?;
        return Ok(out);
    }
    let bytes = encode_integer(samples, width, height, channels, bits, config)?;
    // Check the actual coded precision and channel count before installing
    // metadata. The encoder can select a smaller representation for simple images.
    if Frame::read(&bytes, width, height, channels, transfer::JPEG_XL)?.bits != bits {
        return Err(invalid());
    }
    Ok(bytes)
}

impl Dataset {
    /// Encode unsigned grayscale using perceptual JPEG XL (VarDCT).
    /// Accepts 8, 10, 12 or 16 bits. Quality 1..=100 has no absolute error bound.
    /// Frames containing only replicated 8-bit words use reversible 16-bit Modular.
    pub fn set_jpeg_xl_perceptual_gray_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        bits: u16,
        quality: u8,
    ) -> Result<(), DicosError> {
        let config = encoder(bits, quality)?;
        let (w, h) = validate_frames(frames, bits, false)?;
        if frames.iter().all(|f| replicated(bits, f.data())) {
            return self.set_gray_frames(frames, bits, transfer::JPEG_XL);
        }
        let pd = encode_frames(frames, |f, out| {
            *out = encode(f.data(), w, h, 1, bits, &config)?;
            Ok(())
        })?;
        self.record_lossy("ISO_18181_1", frames[0].num_pixels(), bits, &pd)?;
        self.install_gray(w, h, bits, false, transfer::JPEG_XL, pd);
        Ok(())
    }

    /// Encode unsigned RGB using perceptual JPEG XL (VarDCT).
    /// Accepts 8, 10, 12 or 16 bits. Quality 1..=100 has no absolute error bound.
    /// Frames containing only replicated 8-bit words use reversible 16-bit Modular.
    pub fn set_jpeg_xl_perceptual_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        bits: u16,
        quality: u8,
    ) -> Result<(), DicosError> {
        let mut config = encoder(bits, quality)?;
        let (w, h) = validate_rgb(frames, bits)?;
        // A single DICOM image must have the same photometry on every frame.
        let expanded = frames
            .iter()
            .filter(|f| replicated(bits, bytemuck::cast_slice(f.data())))
            .count();
        if expanded == frames.len() {
            return self.set_rgb_frames(frames, bits, transfer::JPEG_XL);
        }
        let rgb = expanded != 0;
        if rgb {
            config = config.with_coding_transform(jixel::CodingTransform::Rgb);
        }
        let pd = encode_frames(frames, |f, out| {
            *out = encode(bytemuck::cast_slice(f.data()), w, h, 3, bits, &config)?;
            Ok(())
        })?;
        self.record_lossy("ISO_18181_1", 3 * frames[0].num_pixels(), bits, &pd)?;
        self.install_rgb(w, h, bits, transfer::JPEG_XL, pd);
        if !rgb {
            self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "XYB");
        }
        Ok(())
    }

    /// Transcode JPEG Baseline frames to JPEG XL JPEG Recompression.
    /// Verify exact JPEG recovery for every frame before replacing any data.
    /// Preserves instance identity, photometry and lossy compression history.
    pub fn recompress_jpeg_baseline(&mut self) -> Result<(), DicosError> {
        if self.transfer_syntax().uid() != transfer::JPEG_BASELINE {
            return Err(DicosError::UnsupportedTransferSyntax(
                self.transfer_syntax().uid().into(),
            ));
        }
        let uid = transfer::JPEG_XL_JPEG_RECOMPRESSION;
        let channels = self.get_u16(tag::SAMPLES_PER_PIXEL).ok_or_else(invalid)?;
        let w = self.columns().ok_or_else(invalid)?;
        let h = self.rows().ok_or_else(invalid)?;
        count(w.into(), h.into(), channels.into())?;
        if !matches!(
            self.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("RGB" | "YBR_FULL_422" | "MONOCHROME2")
        ) {
            return Err(DicosError::Validation(
                "JPEG XL JPEG Recompression requires MONOCHROME2, RGB or YBR_FULL_422".into(),
            ));
        }
        let config = jixel::JpegTranscodeConfig::default().with_num_threads(1);
        let sources = self.encapsulated_sources()?;
        crate::jpeg_header::validate_frames(self, transfer::JPEG_BASELINE, 8, sources)?;
        let mut frames = Vec::with_capacity(sources.len());
        for jpeg in sources {
            if jpeg.len() > LIMIT {
                return Err(invalid().into());
            }
            let i = crate::codec_registry::jpeg_sof_index(jpeg).ok_or_else(invalid)?;
            let deferred = jpeg.get(i + 4..i + 6) != Some(h.to_be_bytes().as_slice());
            let mut bytes = if deferred {
                self.verbatim_jpeg(jpeg, i, Some(h))?
            } else {
                jixel::encode_jpeg_lossless_with_config(jpeg, &config)
                    .map_err(|e| backend(Box::new(e)))?
            };
            let (original, ycbcr) = self.reconstruct(&bytes, uid)?;
            if original != *jpeg {
                bytes = self.verbatim_jpeg(jpeg, i, None)?;
            }
            let expect_ycbcr =
                self.get_string(tag::PHOTOMETRIC_INTERPRETATION) == Some("YBR_FULL_422");
            if channels == 3 && expect_ycbcr != ycbcr {
                let mut source = jpeg.clone();
                source[i + 4..i + 6].copy_from_slice(&h.to_be_bytes());
                correct_transform(&mut bytes, &source, expect_ycbcr, &config)?;
                let (restored, actual) = self.reconstruct(&bytes, uid)?;
                if restored != *jpeg || actual != expect_ycbcr {
                    return Err(DicosError::Validation(
                        "cannot preserve JPEG color transform and original bytes".into(),
                    ));
                }
            }
            frames.push(bytes);
        }
        self.replace_pixel_storage(uid, Vr::OB, PixelData::encapsulated(frames, vec![]));
        Ok(())
    }

    fn verbatim_jpeg(
        &self,
        jpeg: &[u8],
        sof: usize,
        height: Option<u16>,
    ) -> Result<Vec<u8>, DicosError> {
        verbatim_jpeg(jpeg, sof, height, None, DicosError::Validation, |data| {
            self.reconstruct(data, transfer::JPEG_XL_JPEG_RECOMPRESSION)
                .is_ok_and(|(source, _)| source == jpeg)
        })
    }
}

/// Recompress an 8-bit grayscale or three-component sequential or progressive
/// JPEG into JPEG XL, returning bytes only after exact JPEG reconstruction.
/// Color interpretation follows the source JPEG markers.
/// A DNL marker may supply or revise the height of a sequential JPEG.
/// Progressive JPEG requires the SOF2 and DNL heights to agree.
pub fn recompress_jpeg_to_jpeg_xl(jpeg: &[u8]) -> Result<Vec<u8>, CodecError> {
    transcode(jpeg, true, None)
}

/// Like [recompress_jpeg_to_jpeg_xl], with Brotli effort 0 (fastest) to 11
/// (slowest) for JPEG reconstruction data. Coefficients are unchanged.
#[cfg(feature = "jpeg-xl-compression")]
pub fn recompress_jpeg_to_jpeg_xl_with_effort(
    jpeg: &[u8],
    effort: u8,
) -> Result<Vec<u8>, CodecError> {
    if effort > 11 {
        return Err(CodecError::InvalidData(
            "expected Brotli effort 0 through 11".into(),
        ));
    }
    transcode(jpeg, true, Some(effort))
}

/// Transfer quantized JPEG coefficients into JPEG XL without embedding the
/// data required to reconstruct the source file. Accepts 8-bit grayscale or
/// three-component sequential and progressive JPEG, including arithmetic
/// coding. Arbitrary JPEG markers and trailing data can be lost.
/// Use [recompress_jpeg_to_jpeg_xl] for byte-exact recovery.
pub fn transcode_jpeg_to_jpeg_xl(jpeg: &[u8]) -> Result<Vec<u8>, CodecError> {
    transcode(jpeg, false, None)
}

fn transcode(jpeg: &[u8], reconstruct: bool, effort: Option<u8>) -> Result<Vec<u8>, CodecError> {
    if jpeg.len() > LIMIT {
        return Err(CodecError::InvalidData("oversized source JPEG".into()));
    }
    let header = crate::jpeg_markers::read_header(jpeg)?;
    let arithmetic = matches!(header.marker, 0xc9 | 0xca);
    if header.precision != 8
        || !(matches!(header.marker, 0xc0..=0xc2) || arithmetic && !reconstruct)
    {
        return Err(CodecError::Unsupported(
            "expected 8-bit sequential or progressive JPEG".into(),
        ));
    }
    let sof = crate::codec_registry::jpeg_sof_index(jpeg).ok_or_else(invalid)?;
    let mut rest = &jpeg[sof - 1..];
    crate::jpeg_header::next(&mut rest, false).ok_or_else(invalid)?;
    let mut deferred = None;
    let mut first = true;
    let mut after_first = false;
    loop {
        let start = jpeg.len() - rest.len();
        let segment = crate::jpeg_header::next(&mut rest, false).ok_or_else(invalid)?;
        let allow_dnl = std::mem::take(&mut after_first);
        match segment.code {
            0xd9 if !first => break,
            0xda => after_first = std::mem::take(&mut first),
            0xdc if allow_dnl => {
                let bytes = segment.body.try_into().map_err(|_| invalid())?;
                deferred = Some((u16::from_be_bytes(bytes), start..jpeg.len() - rest.len()));
            }
            0xcc if arithmetic => (),
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => (),
            _ => return Err(invalid()),
        }
    }
    count(
        header.width.into(),
        deferred.as_ref().map_or(header.height, |v| v.0).into(),
        header.components.len(),
    )?;
    let config = jixel::JpegTranscodeConfig::default()
        .with_num_threads(1)
        .with_jpeg_reconstruction(reconstruct);
    if !reconstruct {
        // The backend expects the final height in SOF. Without reconstruction
        // data we can resolve DNL even for progressive scans.
        let mut fixed;
        let source = if let Some((height, range)) = deferred {
            fixed = jpeg.to_vec();
            fixed[sof + 4..sof + 6].copy_from_slice(&height.to_be_bytes());
            fixed.drain(range);
            &fixed[..]
        } else {
            jpeg
        };
        return jixel::encode_jpeg_lossless_with_config(source, &config)
            .map_err(|e| backend(Box::new(e)));
    }
    let exact = |bytes: &[u8]| {
        super::reconstruct_jpeg_from_jpeg_xl(bytes).is_ok_and(|original| original == jpeg)
    };
    if let Some((height, _)) = deferred {
        // Reconstruction derives the progressive entropy mode from SOF2.
        // A verbatim SOF2 cannot signal it, while a structural SOF2 always
        // writes the resolved height rather than the original declaration.
        let replacement = (height != header.height).then_some(height);
        if header.marker == 0xc2 && replacement.is_some() {
            return Err(CodecError::Unsupported(
                "progressive JPEG XL reconstruction cannot change the SOF2 height".into(),
            ));
        }
        return verbatim_jpeg(
            jpeg,
            sof,
            replacement,
            effort,
            CodecError::InvalidData,
            exact,
        );
    }
    #[cfg(feature = "jpeg-xl-compression")]
    let config = match effort {
        Some(level) => config.with_brotli_compression(Box::new(metadata::MetadataBrotli(level))),
        None => config,
    };
    let bytes =
        jixel::encode_jpeg_lossless_with_config(jpeg, &config).map_err(|e| backend(Box::new(e)))?;
    if exact(&bytes) {
        return Ok(bytes);
    }
    drop(bytes);
    verbatim_jpeg(jpeg, sof, None, effort, CodecError::InvalidData, exact)
}

fn verbatim_jpeg<E: From<CodecError>>(
    jpeg: &[u8],
    sof: usize,
    height: Option<u16>,
    effort: Option<u8>,
    validation: impl Fn(String) -> E,
    exact: impl Fn(&[u8]) -> bool,
) -> Result<Vec<u8>, E> {
    let mismatch = || validation("JPEG XL reconstruction changed the source JPEG".into());
    let (masked, restore) =
        preserve_unused_bytes(jpeg, sof, height, effort).ok_or_else(mismatch)?;
    let stored = restore.stored.clone();
    let config = jixel::JpegTranscodeConfig::default()
        .with_num_threads(1)
        .with_brotli_compression(Box::new(restore));
    let mut bytes = jixel::encode_jpeg_lossless_with_config(&masked, &config)
        .map_err(|e| backend(Box::new(e)))?;
    if height.is_some() {
        let range = find_box(&bytes, b"jbrd")?;
        let end = range
            .end
            .checked_sub(*stored.get().ok_or_else(mismatch)?)
            .ok_or_else(mismatch)?;
        let fields = bytes.get_mut(range.start + 8..end).ok_or_else(mismatch)?;
        remove_synthetic_sof(fields, jpeg[sof])?;
        // The fields end in 0..7 padding bits. Removing six marker bits
        // may leave a whole padding byte. Accept only an exact recovery.
        if fields.last() == Some(&0) && !exact(&bytes) {
            bytes.remove(end - 1);
            bytes[range.start..range.start + 4]
                .copy_from_slice(&((range.len() - 1) as u32).to_be_bytes());
        }
    }
    if !exact(&bytes) {
        return Err(mismatch());
    }
    Ok(bytes)
}

// JBRD starts with one grayscale flag and six bits per marker through EOI.
// Only the encoder needed the extra SOF with resolved height. Its preceding
// verbatim segment already contains the original SOF, including its height.
fn remove_synthetic_sof(fields: &mut [u8], sof: u8) -> Result<(), CodecError> {
    let mut bit = 1;
    let mut verbatim = false;
    while let Some(pair) = fields.get(bit / 8..bit / 8 + 2) {
        let marker = (u16::from_le_bytes([pair[0], pair[1]]) >> (bit % 8)) & 63;
        if marker == u16::from(sof - 0xc0) && verbatim {
            let i = bit / 8;
            let mask = (1u8 << (bit % 8)) - 1;
            let prefix = fields[i] & mask;
            for j in i..fields.len() {
                fields[j] = (fields[j] >> 6) | (fields.get(j + 1).copied().unwrap_or(0) << 2);
            }
            fields[i] = (fields[i] & !mask) | prefix;
            return Ok(());
        }
        if marker == 0xd9 - 0xc0 {
            break;
        }
        verbatim = marker == 63;
        bit += 6;
    }
    Err(invalid())
}

// jixel regenerates unused grayscale quantizers from the active one and
// miscounts a redundant stuffed FF after the last entropy-coded byte. JBRD
// also normally rebuilds SOF with the resolved height. Store the original
// bytes in inter-marker data and mask only the encoder's temporary input.
fn preserve_unused_bytes(
    jpeg: &[u8],
    sof: usize,
    height: Option<u16>,
    _effort: Option<u8>,
) -> Option<(Vec<u8>, Verbatim)> {
    let mut masked = jpeg.to_vec();
    let mut original = Vec::new();
    let mut rest = jpeg.strip_prefix(&[0xff, 0xd8])?;
    let mut resolved = None;
    let active = *jpeg.get(sof + 11)?;
    loop {
        let start = jpeg.len() - rest.len();
        let seg = crate::jpeg_header::next(&mut rest, false)?;
        let end = jpeg.len() - rest.len();
        match seg.code {
            0xd9 => break,
            0xc0..=0xc2 if height.is_some() => {
                if resolved.is_some() || seg.body.len() < 6 {
                    return None;
                }
                let mut fixed = jpeg[sof - 1..end].to_vec();
                fixed[5..7].copy_from_slice(&height?.to_be_bytes());
                resolved = Some(fixed);
            }
            0xdc => {}
            0xdb if jpeg[sof + 8] == 1
                && seg.body.len() == 65
                && seg.body[0] < 4
                && seg.body[0] != active => {}
            0xda if seg.entropy.ends_with(&[0xff, 0]) => {
                original.extend_from_slice(&jpeg[end - 2..end]);
                masked[end - 2..end].fill(1);
                continue;
            }
            _ => continue,
        }
        original.extend_from_slice(&jpeg[start..end]);
        masked[start..end].fill(1);
    }
    if let Some(fixed) = resolved {
        let pos = sof - 1 + fixed.len();
        masked.splice(pos..pos, fixed);
    }
    if original.is_empty() {
        return None;
    }
    Some((
        masked,
        Verbatim {
            original,
            tail: rest.len(),
            #[cfg(feature = "jpeg-xl-compression")]
            effort: _effort,
            stored: Arc::default(),
        },
    ))
}

struct Verbatim {
    #[cfg(feature = "jpeg-xl-compression")]
    effort: Option<u8>,
    original: Vec<u8>,
    tail: usize,
    stored: Arc<OnceLock<usize>>,
}
impl jixel::BrotliCompression for Verbatim {
    fn compress(&self, data: &[u8]) -> Result<Vec<u8>, jixel::EncodeError> {
        let mut payload = data.to_vec();
        if let Some(end) = payload.len().checked_sub(self.tail) {
            if let Some(start) = end.checked_sub(self.original.len()) {
                if payload[start..end].iter().all(|&x| x == 1) {
                    payload[start..end].copy_from_slice(&self.original);
                }
            }
        }
        #[cfg(feature = "jpeg-xl-compression")]
        if let Some(level) = self.effort {
            let out = metadata::MetadataBrotli(level).compress(&payload)?;
            let _ = self.stored.set(out.len());
            return Ok(out);
        }
        // RFC 7932 §§9.1–9.2. WBITS=16, uncompressed 16-bit length
        // meta-blocks followed by the final empty block.
        let mut out = Vec::new();
        for chunk in payload.chunks(65536) {
            let header = ((chunk.len() as u32 - 1) << 3) | (1 << 19);
            let header = if out.is_empty() { header << 1 } else { header };
            out.extend_from_slice(&header.to_le_bytes()[..3]);
            out.extend_from_slice(chunk);
        }
        out.push(if payload.is_empty() { 6 } else { 3 });
        let _ = self.stored.set(out.len());
        Ok(out)
    }
}

// JPEGs without unambiguous color markers need the DICOM interpretation.
// Supply that hint to the coefficient encoder only. Keep the original JBRD
// and metadata boxes, replacing just the codestream box from the second run.
fn correct_transform(
    bytes: &mut Vec<u8>,
    jpeg: &[u8],
    ycbcr: bool,
    config: &jixel::JpegTranscodeConfig,
) -> Result<(), CodecError> {
    let mut marked = jpeg.to_vec();
    if !ycbcr {
        // Any APP0 takes priority over Adobe in jixel. Temporarily use APP15.
        let mut pos = 2;
        while let Some(&[0xff, marker, hi, lo]) = marked.get(pos..pos + 4) {
            if marker == 0xda {
                break;
            }
            if marker == 0xe0 {
                marked[pos + 1] = 0xef;
            }
            pos += 2 + usize::from(u16::from_be_bytes([hi, lo]));
        }
    }
    let mut adobe = *b"\xff\xee\x00\x0eAdobe\x00\x64\0\0\0\0\0";
    adobe[15] = u8::from(ycbcr);
    marked.splice(2..2, adobe);
    let encoded = jixel::encode_jpeg_lossless_with_config(&marked, config)
        .map_err(|e| backend(Box::new(e)))?;
    let target = find_box(bytes, b"jxlc")?;
    let source = find_box(&encoded, b"jxlc")?;
    bytes.splice(target, encoded[source].iter().copied());
    Ok(())
}

// jixel outputs one jxlc and uses ordinary 32-bit lengths for all boxes.
fn find_box(data: &[u8], name: &[u8; 4]) -> Result<std::ops::Range<usize>, CodecError> {
    let mut pos = 0;
    while let Some(header) = data.get(pos..).and_then(|v| v.get(..8)) {
        let (_, size) = crate::jxl_header::box_lengths(&data[pos..]).ok_or_else(invalid)?;
        if &header[4..] == name {
            return Ok(pos..pos + size);
        }
        pos += size;
    }
    Err(invalid())
}

/// Encode a standalone lossless CMYK image at 8, 10, 12 or 16 bits per
/// channel. Supply ink amounts (zero means no ink) and the matching CMYK ICC
/// profile. JPEG XL stores the inverted amounts in C, M, Y and black planes.
pub fn encode_jpeg_xl_cmyk(
    image: &crate::img::Image<[u16; 4]>,
    bits: u16,
    profile: &[u8],
) -> Result<Vec<u8>, CodecError> {
    encode_jpeg_xl_cmyk_with_convention(image, bits, profile, JpegXlInkConvention::Amount)
}

/// Losslessly encode CMYK in the supplied ink convention. Pass
/// [JpegXlInkConvention::Inverted] for samples with zero indicating full ink.
/// The convention applies to all four channels, including black.
pub fn encode_jpeg_xl_cmyk_with_convention(
    image: &crate::img::Image<[u16; 4]>,
    bits: u16,
    profile: &[u8],
    convention: JpegXlInkConvention,
) -> Result<Vec<u8>, CodecError> {
    let config = jixel::EncodeConfig::default()
        .with_num_threads(1)
        .with_lossless(true);
    encode_cmyk(image, bits, profile, convention, &config)
}

fn encode_cmyk(
    image: &crate::img::Image<[u16; 4]>,
    bits: u16,
    profile: &[u8],
    convention: JpegXlInkConvention,
    config: &jixel::EncodeConfig,
) -> Result<Vec<u8>, CodecError> {
    super::sample_count(image.width(), image.height(), 4)?;
    if profile.len() < 132
        || profile.len() > LIMIT
        || profile[..4] != (profile.len() as u32).to_be_bytes()
        || &profile[16..20] != b"CMYK"
        || &profile[36..40] != b"acsp"
    {
        return Err(CodecError::InvalidData(
            "expected a CMYK ICC profile".into(),
        ));
    }
    let samples = image.data().as_flattened();
    if !matches!(bits, 8 | 10 | 12 | 16) || samples.iter().any(|&s| u32::from(s) >= 1u32 << bits) {
        return Err(CodecError::InvalidData(
            "expected 8, 10, 12 or 16 bit CMYK samples".into(),
        ));
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    if bits == 8 {
        let samples: Vec<_> = samples.iter().map(|&s| s as u8).collect();
        jixel::encode_image_cmyk(&samples, w, h, profile, convention, config)
    } else {
        jixel::encode_image_cmyk_16bit(samples, w, h, bits as u8, profile, convention, config)
    }
    .map_err(|e| backend(Box::new(e)))
}
