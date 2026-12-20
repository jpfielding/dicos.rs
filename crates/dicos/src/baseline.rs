//! 8-bit JPEG Baseline for the frame registry and dataset writer.
use crate::{
    codec_registry::{jpeg_dimensions, validate_baseline_marker},
    jpeg::{backend, decoder},
    CodecError,
};
use oxiarc_jpeg::CodingProcess;
#[cfg(feature = "color-jpeg")]
use oxiarc_jpeg::{
    ColorSpace, EncodeOptions, InputColor, QuantTable, QuantTableSource, RestartInterval,
    Subsampling,
};
#[cfg(feature = "color-jpeg")]
use std::io::Write;

#[cfg(feature = "color-jpeg")]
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
    /// Quarter-height chroma.
    S441,
    /// Quarter-width, half-height chroma.
    S410,
    /// Half-width, quarter-height chroma.
    S24,
}

#[cfg(feature = "color-jpeg")]
/// JPEG Baseline encoding controls shared by grayscale, RGB and YBR frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct JpegBaselineOptions {
    /// Quality from 1 to 100. Even 100 is lossy.
    pub quality: u8,
    /// Input smoothing strength, 0 (off) through 100. As in cjpeg, this
    /// filters full-resolution and 2×2 downsampled components only.
    pub smoothing: u8,
    /// Optional 8×8 tables in natural row-major order, with entries in 1..=255.
    /// Table 0 serves grayscale, all independent RGB channels and Y. Table 1
    /// serves Cb and Cr. Explicit tables bypass quality scaling, but quality
    /// must still be valid. By default quality scales the Annex K tables.
    pub quant_tables: Option<[[u8; 64]; 2]>,
    /// YCbCr sampling. Grayscale and independent RGB ignore this setting.
    pub sampling: JpegBaselineSampling,
    /// Number of minimum coded units between restart markers. Zero disables them.
    pub restart_interval: u16,
    /// MCU rows per restart, capped at 65535 MCUs. Leave `restart_interval` zero.
    pub restart_rows: u16,
    /// Generate Huffman tables from each frame's symbol frequencies.
    pub optimize_huffman: bool,
}

#[cfg(feature = "color-jpeg")]
impl Default for JpegBaselineOptions {
    fn default() -> Self {
        Self::new(90)
    }
}

#[cfg(feature = "color-jpeg")]
impl JpegBaselineOptions {
    /// Use standard Huffman tables and no restart markers.
    pub const fn new(quality: u8) -> Self {
        Self {
            quality,
            smoothing: 0,
            quant_tables: None,
            sampling: JpegBaselineSampling::S422,
            restart_interval: 0,
            restart_rows: 0,
            optimize_huffman: false,
        }
    }

    fn encoder_options(self) -> Result<EncodeOptions, CodecError> {
        if !(1..=100).contains(&self.quality) {
            return Err(CodecError::InvalidData(
                "JPEG quality must be in 1..=100".into(),
            ));
        }
        let quant_tables = match self.quant_tables {
            None => QuantTableSource::AnnexK,
            Some(tables) => {
                if tables.iter().flatten().any(|&v| v == 0) {
                    return Err(CodecError::InvalidData(
                        "JPEG Baseline quantizers must be in 1..=255".into(),
                    ));
                }
                let [luma, chroma] = tables.map(|t| QuantTable::from_natural(t.map(u16::from)));
                QuantTableSource::Custom(Box::new([Some(luma), Some(chroma), None, None]))
            }
        };
        let downsampling = match self.smoothing {
            0 => oxiarc_jpeg::Downsampling::Box,
            1..=100 => oxiarc_jpeg::Downsampling::Smooth(self.smoothing),
            _ => {
                return Err(CodecError::InvalidData(
                    "JPEG smoothing must be in 0..=100".into(),
                ))
            }
        };
        Ok(EncodeOptions {
            downsampling,
            quant_tables,
            quality: self.quality,
            // Otherwise low qualities can use 16-bit quantizers and emit SOF1.
            force_baseline: true,
            restart_interval: match (self.restart_interval, self.restart_rows) {
                (n, 0) => RestartInterval::Mcus(n),
                (0, n) => RestartInterval::McuRows(n),
                _ => {
                    return Err(CodecError::InvalidData(
                        "choose JPEG restart rows or MCUs, not both".into(),
                    ))
                }
            },
            optimize_huffman: self.optimize_huffman,
            ..Default::default()
        })
    }
}

#[cfg(feature = "color-jpeg")]
/// Color representation stored by the JPEG Baseline encoder.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JpegBaselineColor {
    /// Convert to YCbCr with 4:2:2 sampling unless overridden by [`JpegBaselineOptions::sampling`].
    #[default]
    YbrFull422,
    /// Encode R, G and B independently at full resolution.
    Rgb,
}

#[cfg(feature = "color-jpeg")]
impl JpegBaselineColor {
    pub(crate) fn encode(
        self,
        frame: &crate::RgbImage,
        input: InputColor,
        options: &JpegBaselineOptions,
        metadata: Option<&crate::jpeg_markers::Metadata>,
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
                    JpegBaselineSampling::S441 => {
                        Subsampling::Custom([(1, 4), (1, 1), (1, 1), (1, 1)])
                    }
                    JpegBaselineSampling::S410 => {
                        Subsampling::Custom([(4, 2), (1, 1), (1, 1), (1, 1)])
                    }
                    JpegBaselineSampling::S24 => {
                        Subsampling::Custom([(2, 4), (1, 1), (1, 1), (1, 1)])
                    }
                },
            ),
            Self::Rgb => (ColorSpace::Rgb, Subsampling::S444),
        };
        let opts = EncodeOptions {
            jpeg_color_space: Some(space),
            subsampling,
            ..options.encoder_options()?
        };
        crate::jpeg::encoder(out, opts, metadata)?
            .encode_u16(bytemuck::cast_slice(frame.data()), w, h, input)
            .map_err(backend("JPEG Baseline"))?;
        Ok(())
    }
}

#[cfg(feature = "color-jpeg")]
pub(crate) fn encode_gray(
    pixels: &[u16],
    width: u32,
    height: u32,
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_gray_with_options(
        pixels,
        width,
        height,
        &JpegBaselineOptions::default(),
        None,
        out,
    )
}

#[cfg(feature = "color-jpeg")]
fn encode_gray_with_options(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &JpegBaselineOptions,
    metadata: Option<&crate::jpeg_markers::Metadata>,
    out: &mut dyn Write,
) -> Result<(), CodecError> {
    let (w, h) = jpeg_dimensions(width, height)?;
    if pixels.iter().any(|&v| v > 255) {
        return Err(CodecError::InvalidData(
            "JPEG Baseline requires 8-bit samples".into(),
        ));
    }
    crate::jpeg::encoder(out, options.encoder_options()?, metadata)?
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

#[cfg(feature = "color-jpeg")]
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
        self.set_jpeg_baseline_frames_with_metadata(frames, options, &Default::default())
    }

    /// Encode monochrome frames with the same application markers and comments in each image.
    pub fn set_jpeg_baseline_frames_with_metadata(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        options: &JpegBaselineOptions,
        metadata: &crate::jpeg_markers::Metadata,
    ) -> Result<(), crate::DicosError> {
        let (w, h) = crate::gray::validate_frames(frames, 8, false)?;
        let pd = crate::color::encode_frames(frames, |f, out| {
            encode_gray_with_options(f.data(), w, h, options, Some(metadata), out)?;
            Ok(())
        })?;
        self.record_lossy("ISO_10918_1", frames[0].num_pixels(), 8, &pd)?;
        self.install_gray(w, h, 8, false, crate::transfer::JPEG_BASELINE, pd);
        Ok(())
    }
}
