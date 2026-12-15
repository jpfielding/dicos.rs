//! Perceptual JPEG XL and reversible JPEG Baseline transcoding.
use super::{backend, count, invalid, Frame, LIMIT};
use crate::{
    color::{encode_frames, validate_rgb},
    gray::validate_frames,
    tag, transfer, CodecError, Dataset, DicosError, GrayImage, PixelData, RgbImage, Vr,
};

fn encoder(bits: u16, quality: u8) -> Result<jixel::EncodeConfig, DicosError> {
    if !matches!(bits, 8 | 10 | 12 | 16) || !(1..=100).contains(&quality) {
        return Err(DicosError::Validation(
            "JPEG XL requires 8, 10, 12 or 16 bits and quality 1..=100".into(),
        ));
    }
    Ok(jixel::EncodeConfig::default()
        .with_num_threads(1)
        // Keep the RGB declaration for bilevel gray artwork, disable alpha
        // template synthesis and stay within jxl-oxide's palette syntax.
        .with_progressive(true)
        .with_glyph_templates(false)
        .with_function_fields_portable(true)
        .with_quality(f32::from(quality)))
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
    let (w, h) = (width as usize, height as usize);
    let bytes = match (channels, bits) {
        (_, 8) => {
            let pixels: Vec<u8> = samples.iter().map(|&x| x as u8).collect();
            if channels == 1 {
                jixel::encode_image_gray(&pixels, w, h, config)
            } else {
                jixel::encode_image(&pixels, w, h, config)
            }
        }
        (1, 10) => jixel::encode_image_gray_10bit(samples, w, h, config),
        (1, 12) => jixel::encode_image_gray_12bit(samples, w, h, config),
        (1, 16) => jixel::encode_image_gray_16bit(samples, w, h, config),
        (3, 10) => jixel::encode_image_10bit(samples, w, h, config),
        (3, 12) => jixel::encode_image_12bit(samples, w, h, config),
        (3, 16) => jixel::encode_image_16bit(samples, w, h, config),
        _ => return Err(invalid()),
    }
    .map_err(|e| backend(Box::new(e)))?;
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
            // Header validation above bounds the encoded dimensions. The
            // transcoder also requires a height in SOF0 rather than a later DNL.
            let i = crate::codec_registry::jpeg_sof_index(jpeg).ok_or_else(invalid)?;
            if jpeg.len() > LIMIT || jpeg.get(i + 4..i + 6) != Some(h.to_be_bytes().as_slice()) {
                return Err(invalid().into());
            }
            let mut bytes = jixel::encode_jpeg_lossless_with_config(jpeg, &config)
                .map_err(|e| backend(Box::new(e)))?;
            let (original, ycbcr) = self.reconstruct(&bytes, uid)?;
            if original != *jpeg {
                let mismatch = || {
                    DicosError::Validation("JPEG XL reconstruction changed the source JPEG".into())
                };
                let (masked, restore) = preserve_unused_bytes(jpeg, i).ok_or_else(mismatch)?;
                let retry = jixel::JpegTranscodeConfig::default()
                    .with_num_threads(1)
                    .with_brotli_compression(Box::new(restore));
                bytes = jixel::encode_jpeg_lossless_with_config(&masked, &retry)
                    .map_err(|e| backend(Box::new(e)))?;
                if self.reconstruct(&bytes, uid)?.0 != *jpeg {
                    return Err(mismatch());
                }
            }
            let expect_ycbcr =
                self.get_string(tag::PHOTOMETRIC_INTERPRETATION) == Some("YBR_FULL_422");
            if channels == 3 && expect_ycbcr != ycbcr {
                correct_transform(&mut bytes, jpeg, expect_ycbcr, &config)?;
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
}

// jixel 0.5.16 regenerates unused grayscale quantizers from the active one
// and miscounts a redundant stuffed FF after the last entropy-coded byte.
// Retry using JBRD's verbatim inter-marker data for these regions. Mask them
// only in the encoder input and restore them in the reconstruction payload.
// The caller still requires a byte-for-byte match before accepting the result.
fn preserve_unused_bytes(jpeg: &[u8], sof: usize) -> Option<(Vec<u8>, Verbatim)> {
    let mut masked = jpeg.to_vec();
    let mut original = Vec::new();
    if jpeg[sof + 8] == 1 {
        let active = *jpeg.get(sof + 11)?;
        let mut pos = 2;
        while let Some(header) = jpeg.get(pos..pos + 5) {
            if header[0] != 0xff || header[1] == 0xda {
                break;
            }
            let len = usize::from(u16::from_be_bytes([header[2], header[3]]));
            let end = pos + 2 + len;
            if len < 2 || end > jpeg.len() {
                return None;
            }
            if header[1] == 0xdb && len == 67 && header[4] < 4 && header[4] != active {
                original.extend_from_slice(&jpeg[pos..end]);
                masked[pos..end].fill(1);
            }
            pos = end;
        }
    }
    let tail = usize::from(jpeg.ends_with(&[0xff, 0xd9, 0]));
    if jpeg[..jpeg.len() - tail].ends_with(&[0xff, 0, 0xff, 0xd9]) {
        let pos = jpeg.len() - tail - 4;
        original.extend_from_slice(&jpeg[pos..pos + 2]);
        masked[pos..pos + 2].fill(1);
    }
    if original.is_empty() {
        return None;
    }
    Some((masked, Verbatim { original, tail }))
}

struct Verbatim {
    original: Vec<u8>,
    tail: usize,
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
    let target = codestream_box(bytes)?;
    let source = codestream_box(&encoded)?;
    bytes.splice(target, encoded[source].iter().copied());
    Ok(())
}

// jixel outputs one jxlc and uses ordinary 32-bit lengths for all boxes.
fn codestream_box(data: &[u8]) -> Result<std::ops::Range<usize>, CodecError> {
    let mut pos = 0;
    while let Some(header) = data.get(pos..).and_then(|v| v.get(..8)) {
        let (_, size) = crate::jxl_header::box_lengths(&data[pos..]).ok_or_else(invalid)?;
        if &header[4..] == b"jxlc" {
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
    let config = jixel::EncodeConfig::default()
        .with_num_threads(1)
        .with_lossless(true);
    let (w, h) = (image.width() as usize, image.height() as usize);
    if bits == 8 {
        let samples: Vec<_> = samples.iter().map(|&s| s as u8).collect();
        jixel::encode_image_cmyk(
            &samples,
            w,
            h,
            profile,
            jixel::InkConvention::Amount,
            &config,
        )
    } else {
        jixel::encode_image_cmyk_16bit(
            samples,
            w,
            h,
            bits as u8,
            profile,
            jixel::InkConvention::Amount,
            &config,
        )
    }
    .map_err(|e| backend(Box::new(e)))
}
