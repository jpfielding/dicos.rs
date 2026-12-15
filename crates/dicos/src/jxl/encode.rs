//! Perceptual JPEG XL and reversible JPEG Baseline transcoding.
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
        })
    }

    /// Encode gray, gray-alpha, RGB or RGBA pixels at 8, 10, 12 or 16 bits.
    /// Alpha is straight. Exactly replicated values may be stored at lower precision.
    pub fn encode<const N: usize>(
        &self,
        image: &crate::img::Image<[u16; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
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
        encode_integer(
            samples,
            image.width(),
            image.height(),
            N,
            bits,
            &self.config,
        )
    }

    /// Encode perceptual CMYK with the matching CMYK ICC profile. Supply
    /// 8-, 10-, 12- or 16-bit ink amounts, with zero indicating no ink.
    /// All four channels may change, including the black separation.
    pub fn encode_cmyk(
        &self,
        image: &crate::img::Image<[u16; 4]>,
        bits: u16,
        profile: &[u8],
    ) -> Result<Vec<u8>, CodecError> {
        // Direct CMY avoids the renderer's three-channel YCbCr truncation
        // path, which assumes a no-op ICC transform has at most 3 outputs.
        let config = self
            .config
            .clone()
            .with_coding_transform(jixel::CodingTransform::Rgb);
        encode_cmyk(image, bits, profile, &config)
    }

    /// Encode normalized gray, RGB or RGBA as binary16 or binary32 color.
    /// All inputs must be finite and in 0..=1. Straight alpha is quantized
    /// to 16-bit integer opacity. Use Modular for unbounded float samples.
    pub fn encode_float<const N: usize>(
        &self,
        image: &crate::img::Image<[f32; N]>,
        bits: u16,
    ) -> Result<Vec<u8>, CodecError> {
        super::sample_count(image.width(), image.height(), N)?;
        let samples = image.data().as_flattened();
        if samples.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(CodecError::InvalidData(
                "JPEG XL perceptual samples must be in 0..=1".into(),
            ));
        }
        let (w, h) = (image.width() as usize, image.height() as usize);
        let config = &self.config;
        match (N, bits) {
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
        .map_err(|e| backend(Box::new(e)))
    }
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
        let mismatch =
            || DicosError::Validation("JPEG XL reconstruction changed the source JPEG".into());
        let (masked, restore) = preserve_unused_bytes(jpeg, sof, height).ok_or_else(mismatch)?;
        let stored = restore.stored.clone();
        let config = jixel::JpegTranscodeConfig::default()
            .with_num_threads(1)
            .with_brotli_compression(Box::new(restore));
        let mut bytes = jixel::encode_jpeg_lossless_with_config(&masked, &config)
            .map_err(|e| backend(Box::new(e)))?;
        let exact = |data: &[u8]| {
            self.reconstruct(data, transfer::JPEG_XL_JPEG_RECOMPRESSION)
                .is_ok_and(|(source, _)| source == jpeg)
        };
        if height.is_some() {
            let range = find_box(&bytes, b"jbrd")?;
            let end = range
                .end
                .checked_sub(*stored.get().ok_or_else(mismatch)?)
                .ok_or_else(mismatch)?;
            let fields = bytes.get_mut(range.start + 8..end).ok_or_else(mismatch)?;
            remove_synthetic_sof(fields)?;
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
}

// JBRD starts with one grayscale flag and six bits per marker through EOI.
// Only the encoder needed the extra SOF0 with resolved height. Its preceding
// verbatim segment already contains the original SOF0, including its height.
fn remove_synthetic_sof(fields: &mut [u8]) -> Result<(), CodecError> {
    let mut bit = 1;
    let mut verbatim = false;
    while let Some(pair) = fields.get(bit / 8..bit / 8 + 2) {
        let marker = (u16::from_le_bytes([pair[0], pair[1]]) >> (bit % 8)) & 63;
        if marker == 0 && verbatim {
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
// also normally rebuilds SOF0 with the resolved height. Store the original
// bytes in inter-marker data and mask only the encoder's temporary input.
fn preserve_unused_bytes(
    jpeg: &[u8],
    sof: usize,
    height: Option<u16>,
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
            0xc0 if height.is_some() => {
                let mut fixed = jpeg[sof - 1..end].to_vec();
                fixed[5..7].copy_from_slice(&height?.to_be_bytes());
                resolved = Some(fixed);
            }
            0xdc if height.is_some() => {}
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
            stored: Arc::default(),
        },
    ))
}

struct Verbatim {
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
    let config = jixel::EncodeConfig::default()
        .with_num_threads(1)
        .with_lossless(true);
    encode_cmyk(image, bits, profile, &config)
}

fn encode_cmyk(
    image: &crate::img::Image<[u16; 4]>,
    bits: u16,
    profile: &[u8],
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
        jixel::encode_image_cmyk(
            &samples,
            w,
            h,
            profile,
            jixel::InkConvention::Amount,
            config,
        )
    } else {
        jixel::encode_image_cmyk_16bit(
            samples,
            w,
            h,
            bits as u8,
            profile,
            jixel::InkConvention::Amount,
            config,
        )
    }
    .map_err(|e| backend(Box::new(e)))
}
