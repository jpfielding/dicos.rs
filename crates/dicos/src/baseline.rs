//! 8-bit JPEG Baseline for the frame registry and dataset writer.
use crate::{
    codec_registry::{jpeg_dimensions, validate_baseline_marker},
    jpeg::{backend, decoder},
    CodecError,
};
use oxiarc_jpeg::{
    CodingProcess, ColorSpace, EncodeOptions, Encoder, InputColor, RestartInterval, Subsampling,
};
use std::io::Write;

/// Chroma sampling in the JPEG codestream for full-range YCbCr.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JpegBaselineSampling {
    /// Full chroma resolution.
    S444,
    /// Half horizontal chroma resolution.
    #[default]
    S422,
    /// Half horizontal and vertical chroma resolution.
    S420,
    /// Half vertical chroma resolution.
    S440,
    /// Quarter horizontal chroma resolution.
    S411,
}

/// JPEG Baseline encoding controls shared by grayscale, RGB and YBR frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct JpegBaselineOptions {
    /// Quality from 1 to 100. Even 100 is lossy.
    pub quality: u8,
    /// YCbCr sampling. Grayscale and independent RGB ignore this setting.
    pub sampling: JpegBaselineSampling,
    /// Number of minimum coded units between restart markers. Zero disables them.
    pub restart_interval: u16,
    /// Generate Huffman tables from each frame's symbol frequencies.
    pub optimize_huffman: bool,
}

impl Default for JpegBaselineOptions {
    fn default() -> Self {
        Self::new(90)
    }
}

impl JpegBaselineOptions {
    /// Use standard Huffman tables and no restart markers.
    pub const fn new(quality: u8) -> Self {
        Self {
            quality,
            sampling: JpegBaselineSampling::S422,
            restart_interval: 0,
            optimize_huffman: false,
        }
    }

    fn encoder_options(self) -> Result<EncodeOptions, CodecError> {
        if !(1..=100).contains(&self.quality) {
            return Err(CodecError::InvalidData(
                "JPEG quality must be in 1..=100".into(),
            ));
        }
        Ok(EncodeOptions {
            quality: self.quality,
            // Otherwise low qualities can use 16-bit quantizers and emit SOF1.
            force_baseline: true,
            restart_interval: RestartInterval::Mcus(self.restart_interval),
            optimize_huffman: self.optimize_huffman,
            ..Default::default()
        })
    }
}

/// Color representation stored by the JPEG Baseline encoder.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JpegBaselineColor {
    /// Convert to YCbCr with 4:2:2 sampling unless overridden by [`JpegBaselineOptions::sampling`].
    #[default]
    YbrFull422,
    /// Encode R, G and B independently at full resolution.
    Rgb,
}

impl JpegBaselineColor {
    pub(crate) fn encode(
        self,
        frame: &crate::RgbImage,
        input: InputColor,
        options: &JpegBaselineOptions,
        out: &mut Vec<u8>,
    ) -> Result<(), crate::DicosError> {
        let (w, h) = jpeg_dimensions(frame.width(), frame.height())?;
        let (space, subsampling) = match self {
            Self::YbrFull422 => (
                ColorSpace::Ycbcr,
                match options.sampling {
                    JpegBaselineSampling::S444 => Subsampling::S444,
                    JpegBaselineSampling::S422 => Subsampling::S422,
                    JpegBaselineSampling::S420 => Subsampling::S420,
                    JpegBaselineSampling::S440 => Subsampling::S440,
                    JpegBaselineSampling::S411 => Subsampling::S411,
                },
            ),
            Self::Rgb => (ColorSpace::Rgb, Subsampling::S444),
        };
        let opts = EncodeOptions {
            jpeg_color_space: Some(space),
            subsampling,
            ..options.encoder_options()?
        };
        Encoder::with_options(out, opts)
            .encode_u16(bytemuck::cast_slice(frame.data()), w, h, input)
            .map_err(backend("JPEG Baseline"))?;
        Ok(())
    }
}

pub(crate) fn encode_gray(
    pixels: &[u16],
    width: u32,
    height: u32,
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_gray_with_options(pixels, width, height, &JpegBaselineOptions::default(), out)
}

fn encode_gray_with_options(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &JpegBaselineOptions,
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    let (w, h) = jpeg_dimensions(width, height)?;
    if pixels.iter().any(|&v| v > 255) {
        return Err(CodecError::InvalidData(
            "JPEG Baseline requires 8-bit samples".into(),
        ));
    }
    Encoder::with_options(out, options.encoder_options()?)
        .encode_u16(pixels, w, h, InputColor::Luma)
        .map_err(backend("JPEG Baseline"))
}

pub(crate) fn decode_gray(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let (w, h) = jpeg_dimensions(width, height)?;
    Ok((decode_samples(data, w, h, 1, 8)?, width, height))
}

pub(crate) fn decode_samples(
    data: &[u8],
    w: u16,
    h: u16,
    channels: u8,
    bits: u16,
) -> Result<Vec<u16>, CodecError> {
    validate_baseline_marker(data)?;
    let name = "JPEG Baseline";
    let resolved = crate::jpeg_header::resolve_heights(data)?;
    let mut dec = decoder(&resolved, w, h, channels, 0xc0, None);
    let info = dec.read_info().map_err(backend(name))?;
    if (info.width, info.height) != (w, h)
        || info.num_components != channels
        || u16::from(info.precision) != bits
        || info.process != CodingProcess::Baseline
        || bits != 8
        || info.entropy != oxiarc_jpeg::EntropyCoding::Huffman
    {
        return Err(CodecError::InvalidData(
            "JPEG frame disagrees with process or image layout".into(),
        ));
    }
    let samples = dec.decode_u16().map_err(backend(name))?;
    if samples.len() != usize::from(w) * usize::from(h) * usize::from(channels) {
        return Err(CodecError::InvalidData("wrong JPEG sample count".into()));
    }
    Ok(samples)
}

impl crate::Dataset {
    /// Encode unsigned 8-bit monochrome frames at quality 1 through 100.
    /// Even quality 100 is lossy. Preserves MONOCHROME1 when present.
    pub fn set_jpeg_baseline_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        quality: u8,
    ) -> Result<(), crate::DicosError> {
        self.set_jpeg_baseline_frames_with_options(frames, &JpegBaselineOptions::new(quality))
    }

    /// Encode unsigned 8-bit monochrome with optional restarts and optimized tables.
    pub fn set_jpeg_baseline_frames_with_options(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        options: &JpegBaselineOptions,
    ) -> Result<(), crate::DicosError> {
        let (w, h) = crate::gray::validate_frames(frames, 8, false)?;
        let pd = crate::color::encode_frames(frames, |f, out| {
            encode_gray_with_options(f.data(), w, h, options, out)?;
            Ok(())
        })?;
        self.record_lossy("ISO_10918_1", frames[0].num_pixels(), 8, &pd)?;
        self.install_gray(w, h, 8, false, crate::transfer::JPEG_BASELINE, pd);
        Ok(())
    }
}
