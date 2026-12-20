//! JPEG Extended and retired T.81 processes.
//!
//! [DICOM PS3.5 Table 8.2.1-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
//! limits the Extended transfer syntax to unsigned monochrome. Use
//! `Dataset::set_jpeg_extended_frames` for DICOM. The SOF1 color functions
//! operate on standalone JPEG streams.
mod abbreviated;
mod arithmetic;
pub use arithmetic::{ArithmeticConditioning, ComponentConditioning};
mod coefficient_writer;
mod crop;
mod entropy;
pub use entropy::{ComponentHuffman, HuffmanDefinition};
#[cfg(feature = "jpeg-extended")]
mod forward;
mod insert;
mod native_decode;
#[cfg(feature = "jpeg-extended")]
mod native_encode;
pub use native_decode::{
    decode_native_planes, decode_native_planes_with_method, decode_native_planes_with_scan_limit,
    DctMethod,
};
mod packed;
pub use packed::{PackedRgb, RgbFormat};
mod palette;
pub use palette::{IndexedRgb, PaletteDither, PaletteMode};
mod precision;
mod progressive;
mod qslots;
pub use qslots::ComponentQuantization;
mod region;
mod rgb565;
pub use region::*;
pub use rgb565::*;
mod roll;
mod schedule;
mod skip;
mod wipe;
pub use insert::{insert_coefficients, InsertMode};
pub use roll::roll_coefficients;
pub use wipe::wipe_coefficients;
mod transform;
pub use abbreviated::{join_jpeg_tables, split_jpeg_tables};
use coefficient_writer::validate_planes;
pub use coefficient_writer::{
    transform_jpeg, write_coefficients, CoefficientCoding, DctTransformOptions, MarkerCopy,
};
pub use crop::{crop_coefficients, extend_coefficients, extend_jpeg, DctCrop, DctFill};
pub use transform::{
    transform_coefficients, transform_coefficients_with_edge, DctEdge, DctTransform,
};
mod hierarchy;
mod scans;
pub use scans::progressive_preview;

// Four components, 64 coefficients, an initial scan and up to 13 refinements each.
const MAX_PROGRESSIVE_SCANS: usize = 4 * 64 * 14;
const DEFAULT_COEFFICIENT_SCAN_LIMIT: u32 = 1024;
pub(crate) use hierarchy::dct::geiis_range_recovery;
pub use hierarchy::dct::{read_coefficients, read_coefficients_with_scan_limit, DctPlane};
pub use hierarchy::decode_hierarchical_planes;
#[cfg(feature = "jpeg-extended")]
pub use hierarchy::{
    encode_hierarchical_lossless_ybr, encode_hierarchical_planes,
    encode_hierarchical_planes_with_expansions, encode_hierarchical_planes_with_levels,
    encode_hierarchical_planes_with_metadata, encode_hierarchical_planes_with_schedule,
    encode_hierarchical_ybr, encode_hierarchical_ybr_with_expansions,
    encode_hierarchical_ybr_with_levels, encode_hierarchical_ybr_with_metadata,
    encode_hierarchical_ybr_with_schedule,
};

use crate::{
    codec::Codec,
    codec_registry::{jpeg_dimensions, jpeg_sof_index},
    img::Image,
    jpeg::backend,
    transfer, CodecError, GrayImage, RgbImage,
};
#[cfg(feature = "jpeg-extended")]
use crate::{Dataset, DicosError, PixelData};
use oxiarc_jpeg::{CodingProcess, ColorSpace, EntropyCoding};
#[cfg(feature = "jpeg-extended")]
use oxiarc_jpeg::{
    EncodeOptions, EncodeProcess, InputColor, MarkerPolicy, QuantTable, QuantTableSource,
    RestartInterval, Subsampling,
};
pub use oxiarc_jpeg::{ScanSpec, Upsampling};
use std::io::Write;

pub(crate) struct Process {
    pub uid: &'static str,
    pub key: &'static str,
    name: &'static str,
    sof: u8,
}

// Standalone streams also accept the processes whose registry entries
// belong to the optional Baseline and Process 14 codecs.
const BASELINE: Process = Process {
    uid: transfer::JPEG_BASELINE,
    key: "jpeg-baseline",
    name: "JPEG Baseline",
    sof: 0xc0,
};
const LOSSLESS: Process = Process {
    uid: transfer::JPEG_LOSSLESS,
    key: "jpeg-lossless",
    name: "JPEG Lossless",
    sof: 0xc3,
};
const EXTENDED: Process = Process {
    uid: transfer::JPEG_EXTENDED,
    key: "jpeg-extended",
    name: "JPEG Extended",
    sof: 0xc1,
};
const LOSSLESS_ARITHMETIC: Process = Process {
    uid: transfer::JPEG_LOSSLESS_ARITHMETIC,
    key: "jpeg-lossless-arithmetic",
    name: "JPEG Lossless Arithmetic",
    sof: 0xcb,
};

pub(crate) static PROCESSES: &[Process] = &[
    EXTENDED,
    Process {
        uid: transfer::JPEG_EXTENDED_ARITHMETIC,
        key: "jpeg-extended-arithmetic",
        name: "JPEG Extended Arithmetic",
        sof: 0xc9,
    },
    Process {
        uid: transfer::JPEG_SPECTRAL_SELECTION,
        key: "jpeg-spectral-selection",
        name: "JPEG Spectral Selection",
        sof: 0xc2,
    },
    Process {
        uid: transfer::JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        key: "jpeg-spectral-selection-arithmetic",
        name: "JPEG Spectral Selection Arithmetic",
        sof: 0xca,
    },
    Process {
        uid: transfer::JPEG_FULL_PROGRESSION,
        key: "jpeg-full-progression",
        name: "JPEG Full Progression",
        sof: 0xc2,
    },
    Process {
        uid: transfer::JPEG_FULL_PROGRESSION_ARITHMETIC,
        key: "jpeg-full-progression-arithmetic",
        name: "JPEG Full Progression Arithmetic",
        sof: 0xca,
    },
    Process {
        uid: transfer::JPEG_EXTENDED_HIERARCHICAL,
        name: "JPEG Extended Hierarchical",
        key: "jpeg-extended-hierarchical",
        sof: 0xc5,
    },
    Process {
        uid: transfer::JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
        name: "JPEG Extended Hierarchical Arithmetic",
        key: "jpeg-extended-hierarchical-arithmetic",
        sof: 0xcd,
    },
    Process {
        uid: transfer::JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
        name: "JPEG Spectral Selection Hierarchical",
        key: "jpeg-spectral-selection-hierarchical",
        sof: 0xc6,
    },
    Process {
        uid: transfer::JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
        name: "JPEG Spectral Selection Hierarchical Arithmetic",
        key: "jpeg-spectral-selection-hierarchical-arithmetic",
        sof: 0xce,
    },
    Process {
        uid: transfer::JPEG_FULL_PROGRESSION_HIERARCHICAL,
        name: "JPEG Full Progression Hierarchical",
        key: "jpeg-full-progression-hierarchical",
        sof: 0xc6,
    },
    Process {
        uid: transfer::JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
        name: "JPEG Full Progression Hierarchical Arithmetic",
        key: "jpeg-full-progression-hierarchical-arithmetic",
        sof: 0xce,
    },
    LOSSLESS_ARITHMETIC,
    Process {
        uid: transfer::JPEG_LOSSLESS_HIERARCHICAL,
        key: "jpeg-lossless-hierarchical",
        name: "JPEG Lossless Hierarchical",
        sof: 0xc7,
    },
    Process {
        uid: transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
        key: "jpeg-lossless-hierarchical-arithmetic",
        name: "JPEG Lossless Hierarchical Arithmetic",
        sof: 0xcf,
    },
];

pub(crate) fn process(uid: &str) -> Option<&'static Process> {
    PROCESSES.iter().find(|p| p.uid == uid)
}

impl Process {
    pub(crate) fn hierarchical_lossless(&self) -> bool {
        matches!(self.sof, 0xc7 | 0xcf)
    }

    fn hierarchical_dct(&self) -> bool {
        matches!(self.sof, 0xc5 | 0xc6 | 0xcd | 0xce)
    }

    fn spectral(&self) -> bool {
        matches!(
            self.uid,
            transfer::JPEG_SPECTRAL_SELECTION
                | transfer::JPEG_SPECTRAL_SELECTION_ARITHMETIC
                | transfer::JPEG_SPECTRAL_SELECTION_HIERARCHICAL
                | transfer::JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC
        )
    }

    fn entropy(&self) -> EntropyCoding {
        if self.sof >= 0xc9 {
            EntropyCoding::Arithmetic
        } else {
            EntropyCoding::Huffman
        }
    }

    fn valid_bits(&self, bits: u8) -> bool {
        if self.sof == 0xc0 {
            bits == 8
        } else if matches!(self.sof, 0xc3 | 0xcb | 0xc7 | 0xcf) {
            (2..=16).contains(&bits)
        } else {
            matches!(bits, 8 | 12)
        }
    }
}

impl Codec for Process {
    fn name(&self) -> &str {
        self.name
    }
    fn transfer_syntax_uid(&self) -> &str {
        self.uid
    }
    #[cfg(not(feature = "jpeg-extended"))]
    fn encode(&self, _: &GrayImage<u16>, _: &mut dyn Write) -> Result<(), CodecError> {
        Err(CodecError::Unsupported(
            "JPEG encoding requires jpeg-extended".into(),
        ))
    }
    #[cfg(feature = "jpeg-extended")]
    fn encode(&self, img: &GrayImage<u16>, w: &mut dyn Write) -> Result<(), CodecError> {
        let data = if self.hierarchical_lossless() {
            self.encode_hierarchy(img.data(), img.width(), img.height(), 16, false)?
        } else if self.sof == 0xcb {
            LosslessOptions::new(16).encode(img.data(), img.width(), img.height(), false)?
        } else {
            encode_frame(self, img.data(), img.width(), img.height(), 12, 90, None)?
        };
        w.write_all(&data)?;
        Ok(())
    }
    fn decode(&self, data: &[u8], width: u32, height: u32) -> Result<GrayImage<u16>, CodecError> {
        let samples = read_samples(self, data, width, height, 1, None, None)?;
        GrayImage::from_data(width, height, samples)
            .ok_or_else(|| CodecError::InvalidData("incorrect JPEG sample count".into()))
    }
}

pub(crate) fn sniff(data: &[u8], sof: u8) -> Option<&'static dyn Codec> {
    if sof == 0xde {
        return hierarchy::identify(&crate::jpeg_header::resolve_heights(data).ok()?)
            .map(|p| p as &dyn Codec);
    }
    let spectral = match sof {
        0xc2 | 0xca => !scans::validate(data, sof)?,
        0xcb => {
            scans::validate(data, sof)?;
            false
        }
        _ => false,
    };
    PROCESSES
        .iter()
        .find(|p| p.sof == sof && p.spectral() == spectral)
        .map(|p| p as &dyn Codec)
}

/// Component encoding and chroma sampling for JPEG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// Independent red, green and blue components.
    Rgb,
    /// Full-resolution YCbCr.
    Ycbcr444,
    /// Half-width chroma.
    Ycbcr422,
    /// Half-width, half-height chroma.
    Ycbcr420,
    /// Half-height chroma.
    Ycbcr440,
    /// Quarter-width chroma.
    Ycbcr411,
    /// Quarter-height chroma.
    Ycbcr441,
    /// Quarter-width, half-height chroma.
    Ycbcr410,
    /// Half-width, quarter-height chroma.
    Ycbcr24,
}

/// Encode an RGB image at 8 or 12 bits per channel and quality 1–100.
/// Output is lossy even at quality 100. The stream uses SOF1 at both precisions.
#[clippy::msrv = "1.85.0"] // The optional oxiarc-jpeg dependency requires Rust 1.85.
#[cfg(feature = "jpeg-extended")]
pub fn encode_rgb(
    image: &RgbImage,
    bits: u8,
    quality: u8,
    color: Color,
) -> Result<Vec<u8>, CodecError> {
    encode_frame(
        &EXTENDED,
        image.data().as_flattened(),
        image.width(),
        image.height(),
        bits,
        quality,
        Some(color),
    )
}

/// Decode standalone sequential, progressive or hierarchical JPEG into RGB at its original
/// precision. Color conversion follows JPEG markers and component identifiers.
/// Dimensions must match the supplied values.
pub fn decode_rgb(data: &[u8], width: u32, height: u32) -> Result<RgbImage, CodecError> {
    let sof = jpeg_sof_index(data)
        .map(|i| data[i])
        .ok_or_else(|| CodecError::InvalidData("missing JPEG frame header".into()))?;
    if sof == 0xde {
        let (w, h) = jpeg_dimensions(width, height)?;
        let resolved = crate::jpeg_header::resolve_heights(data)?;
        let data = resolved.as_ref();
        let p = hierarchy::identify(data)
            .ok_or_else(|| CodecError::Unsupported("unsupported JPEG hierarchy".into()))?;
        let raw = hierarchy::decode(p, data, w, h, 3, None)?.interleave()?;
        let mut pixels = pixels::<3>(&raw);
        if let Some(bits) = hierarchy::ybr_precision(data)? {
            for pixel in &mut pixels {
                *pixel = crate::color::ybr(pixel.map(u64::from), bits).map(|x| x as u16);
            }
        }
        return RgbImage::from_data(width, height, pixels)
            .ok_or_else(|| CodecError::InvalidData("incorrect JPEG RGB sample count".into()));
    }
    decode_standalone(data, width, height, Some(ColorSpace::Rgb), None)
}

/// Decode a standalone two-component JPEG without interpreting either channel.
pub fn decode_pair(data: &[u8], width: u32, height: u32) -> Result<Image<[u16; 2]>, CodecError> {
    decode_standalone(data, width, height, None, None)
}

/// Decode standalone CMYK or YCCK. Zero denotes no ink on every channel.
/// The decoder accounts for Adobe APP14 inversion and preserves precision.
pub fn decode_cmyk(data: &[u8], width: u32, height: u32) -> Result<Image<[u16; 4]>, CodecError> {
    decode_standalone(data, width, height, Some(ColorSpace::Cmyk), None)
}

/// Standalone sequential and progressive DCT decoding (SOF0/1/2/9/10).
/// Supply original dimensions. Each output dimension rounds up after scaling.
/// Scaling happens during IDCT. All coefficients still undergo entropy decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DctDecodeOptions {
    /// Full-size 8×8 inverse transform. Scaled output uses the size-specific
    /// transform regardless of this setting, as in libjpeg-turbo.
    pub method: DctMethod,
    /// Output samples per eight source samples, from 1 through 16.
    pub scale_eighths: u8,
    /// Chroma reconstruction for subsampled components.
    pub upsampling: Upsampling,
    /// Maximum progressive scans, default 64. Zero allows every structurally
    /// valid schedule. Raising this can increase decoding work significantly.
    /// Sequential frames are unaffected.
    pub max_scans: u32,
    /// Maximum source width times height, before scaling or cropping.
    /// Zero leaves the existing decoder limits in place.
    pub max_pixels: u64,
    /// Maximum source 8×8 blocks across components, including MCU padding.
    /// Zero leaves the existing decoder limits in place.
    pub max_blocks: usize,
}

impl Default for DctDecodeOptions {
    fn default() -> Self {
        Self {
            method: DctMethod::Integer,
            scale_eighths: 8,
            upsampling: Upsampling::Fancy,
            max_scans: 64,
            max_pixels: 0,
            max_blocks: 0,
        }
    }
}

fn check_source_pixels(width: u32, height: u32, max_pixels: u64) -> Result<(), CodecError> {
    if max_pixels != 0 && u64::from(width) * u64::from(height) > max_pixels {
        return Err(CodecError::InvalidData(
            "JPEG source pixel limit exceeded".into(),
        ));
    }
    Ok(())
}

// Precision and component count for outputs accepting grayscale or color.
fn gray_or_color(data: &[u8]) -> Result<(u8, u8), CodecError> {
    let frame = jpeg_sof_index(data)
        .and_then(|i| data.get(i..i + 9))
        .ok_or_else(|| CodecError::InvalidData("missing JPEG frame header".into()))?;
    match (frame[3], frame[8]) {
        layout @ (8 | 12, 1 | 3) => Ok(layout),
        _ => Err(CodecError::Unsupported(
            "expected 8- or 12-bit grayscale, RGB or YCbCr JPEG".into(),
        )),
    }
}

impl DctDecodeOptions {
    /// Decode grayscale or the Y component of YCbCr at the original precision.
    /// Direct RGB uses full-range BT.601 luma weights.
    pub fn decode_luma(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<GrayImage<u16>, CodecError> {
        let (w, h, samples) = standalone_samples(
            data,
            width,
            height,
            gray_or_color(data)?.1,
            Some(ColorSpace::Luma),
            Some(self),
        )?;
        Image::from_data(w, h, samples).ok_or_else(sample_count_error)
    }

    /// Decode one grayscale component at its original precision.
    pub fn decode_gray(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<GrayImage<u16>, CodecError> {
        let (w, h, samples) = standalone_samples(data, width, height, 1, None, Some(self))?;
        Image::from_data(w, h, samples).ok_or_else(sample_count_error)
    }
    /// Decode RGB or convert YCbCr to RGB.
    pub fn decode_rgb(self, data: &[u8], width: u32, height: u32) -> Result<RgbImage, CodecError> {
        decode_standalone(data, width, height, Some(ColorSpace::Rgb), Some(self))
    }
    /// Decode two independent components.
    pub fn decode_pair(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Image<[u16; 2]>, CodecError> {
        decode_standalone(data, width, height, None, Some(self))
    }
    /// Decode CMYK or YCCK with zero denoting no ink.
    pub fn decode_cmyk(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Image<[u16; 4]>, CodecError> {
        decode_standalone(data, width, height, Some(ColorSpace::Cmyk), Some(self))
    }
}

fn sample_count_error() -> CodecError {
    CodecError::InvalidData("incorrect JPEG sample count".into())
}

fn standalone_samples(
    data: &[u8],
    width: u32,
    height: u32,
    components: u8,
    output: Option<ColorSpace>,
    options: Option<DctDecodeOptions>,
) -> Result<(u32, u32, Vec<u16>), CodecError> {
    let sof = jpeg_sof_index(data)
        .map(|i| data[i])
        .ok_or_else(|| CodecError::InvalidData("missing JPEG frame header".into()))?;
    let opts = options.unwrap_or_default();
    check_source_pixels(width, height, opts.max_pixels)?;
    let spectral = matches!(sof, 0xc2 | 0xca)
        && !scans::validate_with_limit(data, sof, opts.max_scans).ok_or_else(|| {
            CodecError::InvalidData("invalid or excessive progressive JPEG scans".into())
        })?;
    let p = match sof {
        0xc0 => &BASELINE,
        0xc3 => &LOSSLESS,
        0xc1 | 0xc2 | 0xc9..=0xcb => PROCESSES
            .iter()
            .find(|p| p.sof == sof && p.spectral() == spectral)
            .ok_or_else(|| CodecError::Unsupported("unsupported JPEG process".into()))?,
        _ => return Err(CodecError::Unsupported("unsupported JPEG process".into())),
    };
    if options.is_some() && matches!(p.sof, 0xc3 | 0xcb) {
        return Err(CodecError::Unsupported("expected JPEG DCT frame".into()));
    }
    let samples = read_with_options(p, data, (width, height), components, None, output, opts)?;
    let scaled = |v: u32| (v * u32::from(opts.scale_eighths)).div_ceil(8);
    Ok((scaled(width), scaled(height), samples))
}

fn decode_standalone<const N: usize>(
    data: &[u8],
    width: u32,
    height: u32,
    output: Option<ColorSpace>,
    options: Option<DctDecodeOptions>,
) -> Result<Image<[u16; N]>, CodecError> {
    let (w, h, samples) = standalone_samples(data, width, height, N as u8, output, options)?;
    Image::from_data(w, h, pixels(&samples)).ok_or_else(sample_count_error)
}

fn pixels<const N: usize>(samples: &[u16]) -> Vec<[u16; N]> {
    samples
        .chunks_exact(N)
        .map(|v| std::array::from_fn(|i| v[i]))
        .collect()
}

// Compatibility for color SOF1 files outside DICOM Table 8.2.1-1.
// Use the enclosing dataset's photometric interpretation, not JFIF heuristics.
pub(crate) fn decode_color(
    process: &Process,
    data: &[u8],
    width: u32,
    height: u32,
    stored: u16,
) -> Result<Vec<[u16; 3]>, CodecError> {
    let samples = read_samples(process, data, width, height, 3, Some(stored), None)?;
    Ok(pixels(&samples))
}

pub(crate) fn decode_gray(
    process: &Process,
    data: &[u8],
    width: u32,
    height: u32,
    stored: Option<u16>,
) -> Result<Vec<u16>, CodecError> {
    read_samples(process, data, width, height, 1, stored, None)
}

fn read_samples(
    process: &Process,
    data: &[u8],
    width: u32,
    height: u32,
    components: u8,
    stored: Option<u16>,
    output: Option<ColorSpace>,
) -> Result<Vec<u16>, CodecError> {
    read_with_options(
        process,
        data,
        (width, height),
        components,
        stored,
        output,
        DctDecodeOptions::default(),
    )
}

fn read_with_options(
    process: &Process,
    data: &[u8],
    (width, height): (u32, u32),
    components: u8,
    stored: Option<u16>,
    output: Option<ColorSpace>,
    options: DctDecodeOptions,
) -> Result<Vec<u16>, CodecError> {
    let (w, h) = jpeg_dimensions(width, height)?;
    let resolved = crate::jpeg_header::resolve_heights(data)?;
    let data = resolved.as_ref();
    if process.hierarchical_dct() || process.hierarchical_lossless() {
        return hierarchy::decode(process, data, w, h, components, stored)?.interleave();
    }
    if options.max_blocks != 0 {
        let header = crate::jpeg_markers::read_header(data)?;
        coefficient_writer::check_source_blocks(&header, options.max_blocks)?;
    }
    let scale = oxiarc_jpeg::Scale::new(options.scale_eighths).map_err(backend(process.name))?;
    // Keep the original channels for luma so RGB conversion and direct Y
    // extraction both use the decoder's input color space inference.
    let luma = output == Some(ColorSpace::Luma) && components == 3;
    let output = if luma { None } else { output };
    let mut opts = crate::jpeg::decoder_options(w, h, components, process.sof, output, scale);
    if matches!(process.sof, 0xc2 | 0xca) {
        if options.max_blocks != 0 {
            let bytes = (options.max_blocks as u64).saturating_mul(256);
            opts.limits.max_coefficient_bytes = opts.limits.max_coefficient_bytes.min(bytes);
        }
        opts.limits.max_scans = if options.max_scans == 0 {
            MAX_PROGRESSIVE_SCANS as u32
        } else {
            options.max_scans
        };
    }
    if !matches!(process.sof, 0xc3 | 0xcb) {
        opts.upsampling = options.upsampling;
    }
    let mut decoder = oxiarc_jpeg::Decoder::with_options(crate::jpeg_header::skip_fill(data), opts);
    let info = decoder.read_info().map_err(backend(process.name))?;
    // PS3.5 A.4.1 recommends accepting baseline streams under the Extended UID.
    if (info.width, info.height) != (w, h)
        || info.num_components != components
        || stored.is_some_and(|bits| bits != u16::from(info.precision))
        || info.entropy != process.entropy()
        || !process.valid_bits(info.precision)
        || !matches!(
            (process.sof, info.process, info.precision),
            (0xc0 | 0xc1, CodingProcess::Baseline, 8)
                | (0xc1 | 0xc9, CodingProcess::ExtendedSequential, _)
                | (0xc2 | 0xca, CodingProcess::Progressive, _)
                | (0xc3 | 0xcb, CodingProcess::Lossless, _)
        )
        || (matches!(process.sof, 0xc2 | 0xca | 0xc3 | 0xcb)
            && scans::validate(data, process.sof)
                != Some(matches!(process.sof, 0xc2 | 0xca) && !process.spectral()))
    {
        return Err(CodecError::InvalidData(
            "JPEG process, precision or dimensions disagree with transfer syntax or image layout"
                .into(),
        ));
    }
    let space = info.input_color_space;
    let fixed_scale = matches!(options.scale_eighths, 3 | 5..=7 | 9..=16)
        && !matches!(process.sof, 0xc3 | 0xcb)
        && coefficient_writer::check_source_blocks(
            &crate::jpeg_markers::read_header(data)?,
            1 << 23,
        )
        .is_ok();
    let mut samples =
        if fixed_scale || (options.method != DctMethod::Integer && options.scale_eighths == 8) {
            native_decode::render(data, &info, options, output)?
        } else {
            decoder.decode_u16().map_err(backend(process.name))?
        };
    if luma {
        let count = samples.len() / 3;
        for i in 0..count {
            let j = i * 3;
            samples[i] = match space {
                ColorSpace::Ycbcr => samples[j],
                ColorSpace::Rgb => {
                    let r = u32::from(samples[j]);
                    let g = u32::from(samples[j + 1]);
                    let b = u32::from(samples[j + 2]);
                    ((19595 * r + 38470 * g + 7471 * b + 32768) >> 16) as u16
                }
                _ => return Err(CodecError::Unsupported("unknown JPEG color space".into())),
            };
        }
        samples.truncate(count);
    }
    Ok(samples)
}

#[cfg(feature = "jpeg-extended")]
fn dct_options(
    process: &Process,
    bits: u8,
    quality: u8,
    color: Option<Color>,
) -> (InputColor, EncodeOptions) {
    let input = if color.is_some() {
        InputColor::Rgb
    } else {
        InputColor::Luma
    };
    let (space, subsampling) = match color {
        None => (ColorSpace::Luma, Subsampling::S444),
        Some(Color::Rgb) => (ColorSpace::Rgb, Subsampling::S444),
        Some(Color::Ycbcr444) => (ColorSpace::Ycbcr, Subsampling::S444),
        Some(Color::Ycbcr422) => (ColorSpace::Ycbcr, Subsampling::S422),
        Some(Color::Ycbcr420) => (ColorSpace::Ycbcr, Subsampling::S420),
        Some(Color::Ycbcr440) => (ColorSpace::Ycbcr, Subsampling::S440),
        Some(Color::Ycbcr411) => (ColorSpace::Ycbcr, Subsampling::S411),
        Some(Color::Ycbcr441) => (
            ColorSpace::Ycbcr,
            Subsampling::Custom([(1, 4), (1, 1), (1, 1), (1, 1)]),
        ),
        Some(Color::Ycbcr410) => (
            ColorSpace::Ycbcr,
            Subsampling::Custom([(4, 2), (1, 1), (1, 1), (1, 1)]),
        ),
        Some(Color::Ycbcr24) => (
            ColorSpace::Ycbcr,
            Subsampling::Custom([(2, 4), (1, 1), (1, 1), (1, 1)]),
        ),
    };
    (
        input,
        dct_settings(process, bits, quality, space, subsampling),
    )
}

#[cfg(feature = "jpeg-extended")]
fn dct_settings(
    process: &Process,
    bits: u8,
    quality: u8,
    space: ColorSpace,
    subsampling: Subsampling,
) -> EncodeOptions {
    let progressive_script = process.spectral().then(|| {
        let n = space.num_components();
        let mut scans = vec![ScanSpec::dc((0..n).collect(), 0, 0)];
        scans.extend((0..n).map(|c| ScanSpec::ac(c, 1, 63, 0, 0)));
        scans
    });
    EncodeOptions {
        process: match process.sof {
            0xc2 | 0xca => EncodeProcess::Progressive,
            _ => EncodeProcess::Sequential,
        },
        entropy: process.entropy(),
        force_baseline: process.sof == 0xc0,
        progressive_script,
        jpeg_color_space: Some(space),
        subsampling,
        precision: bits,
        quality,
        ..Default::default()
    }
}

#[cfg(feature = "jpeg-extended")]
fn encode_frame(
    process: &Process,
    pixels: &[u16],
    width: u32,
    height: u32,
    bits: u8,
    quality: u8,
    color: Option<Color>,
) -> Result<Vec<u8>, CodecError> {
    let (w, h) = jpeg_dimensions(width, height)?;
    validate_dct(process, bits, quality, pixels)?;
    if process.hierarchical_dct() {
        return hierarchy::dct::encode(process, pixels, w, h, bits, quality, color);
    }
    let (input, opts) = dct_options(process, bits, quality, color);
    write_dct(process, pixels, w, h, input, opts, None)
}

#[cfg(feature = "jpeg-extended")]
fn validate_dct(
    process: &Process,
    bits: u8,
    quality: u8,
    pixels: &[u16],
) -> Result<(), CodecError> {
    if !process.valid_bits(bits)
        || !(1..=100).contains(&quality)
        || pixels.iter().any(|&v| u32::from(v) >= 1u32 << bits)
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG precision, sample value or quality".into(),
        ));
    }
    Ok(())
}

/// Four-component storage for a standalone JPEG. YCCK keeps K at full resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(feature = "jpeg-extended")]
pub enum CmykColor {
    Cmyk,
    Ycck444,
    Ycck422,
    Ycck420,
    Ycck440,
    Ycck411,
    Ycck441,
}

#[cfg(feature = "jpeg-extended")]
fn standalone_dct(uid: &str) -> Result<&'static Process, CodecError> {
    if uid == BASELINE.uid {
        return Ok(&BASELINE);
    }
    process(uid)
        .filter(|p| matches!(p.sof, 0xc1 | 0xc2 | 0xc9 | 0xca))
        .ok_or_else(|| {
            CodecError::Unsupported("expected a non-hierarchical JPEG DCT process".into())
        })
}

/// Encode a standalone two-component image. Both channels are independent.
/// Use a JPEG process UID ending in .50–.56, 8 or 12 bits (.50 only 8),
/// and quality 1–100. No alpha semantics are implied.
#[cfg(feature = "jpeg-extended")]
pub fn encode_pair(
    image: &Image<[u16; 2]>,
    bits: u8,
    quality: u8,
    uid: &str,
) -> Result<Vec<u8>, CodecError> {
    DctOptions::new(bits, quality).encode_pair(image, uid)
}

/// Encode a standalone four-channel JPEG with zero denoting no ink.
/// The process UID, precision and quality follow [`encode_pair`].
#[cfg(feature = "jpeg-extended")]
pub fn encode_cmyk(
    image: &Image<[u16; 4]>,
    bits: u8,
    quality: u8,
    uid: &str,
    color: CmykColor,
) -> Result<Vec<u8>, CodecError> {
    DctOptions::new(bits, quality).encode_cmyk(image, uid, color)
}

/// Standalone non-hierarchical JPEG DCT encoding, transfer syntax UIDs .50–.56.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg(feature = "jpeg-extended")]
pub struct DctOptions {
    /// APP and COM segments written after the encoder's color marker.
    pub metadata: crate::jpeg_markers::Metadata,
    /// Forward DCT. Fast, Float, explicit table slots and custom sequential
    /// scans use the coefficient writer. It optimizes unspecified Huffman
    /// tables and limits input to 2^21 blocks including MCU padding.
    pub method: DctMethod,
    /// 8 or 12 bits per sample. Baseline requires 8.
    pub precision: u8,
    /// 1–100. Custom tables bypass quality scaling.
    pub quality: u8,
    /// Input smoothing strength, 0 (off) through 100. As in cjpeg, this
    /// filters full-resolution and 2×2 downsampled components only.
    pub smoothing: u8,
    /// Luma and chroma quantizers in natural order. All entries must be
    /// positive. Baseline requires entries at most 255.
    pub quant_tables: Option<[[u16; 64]; 2]>,
    /// Override the color preset with one (horizontal, vertical) pair per
    /// component in frame order, each factor in 1..=4. Packed inputs require
    /// integer downsampling ratios. Native YCbCr permits fractional ratios
    /// with full-resolution luma. Uses the coefficient writer.
    pub sampling_factors: Option<Vec<(u8, u8)>>,
    /// Explicit quantization slots instead of `quant_tables`.
    pub component_quantization: Option<ComponentQuantization>,
    /// Explicit DAC values and per-component arithmetic selectors.
    pub arithmetic_tables: Option<ComponentConditioning>,
    /// Explicit DHT slots. Fixed tables
    /// supply the codes directly, other selected tables are optimized.
    pub huffman_tables: Option<ComponentHuffman>,
    /// MCUs per restart interval, or zero to disable.
    pub restart_interval: u16,
    /// MCU rows per restart, recalculated per scan and capped at 65535 MCUs.
    /// Set either this or `restart_interval`, leaving the other zero.
    pub restart_rows: u16,
    /// Optimize Huffman coding. Always enabled for progressive and 12-bit
    /// Huffman streams. Cannot be requested for arithmetic processes.
    pub optimize_huffman: bool,
    /// Optional scan sequence for .50–.56. Sequential scans must each
    /// cover coefficients 0–63 without approximation, with every component
    /// in exactly one scan. Custom sequential schedules rewrite quantized
    /// coefficients after encoding and preserve APP and COM markers.
    /// Component indices are zero-based in encoded order.
    /// Spectral selection uses zero
    /// approximation bits throughout. Full progression requires at least
    /// one nonzero approximation field. Omitted AC bands remain zero.
    /// For more than 64 scans, increase [DctDecodeOptions::max_scans]
    /// when decoding the result. Interleaved DC scans
    /// must list components in increasing order. Each component must
    /// have an initial DC scan before any of its AC scans.
    /// By default the encoder chooses the scan sequence.
    pub scans: Option<Vec<ScanSpec>>,
}

#[cfg(feature = "jpeg-extended")]
impl DctOptions {
    /// Select quality-scaled tables and no restarts.
    pub const fn new(precision: u8, quality: u8) -> Self {
        Self {
            metadata: crate::jpeg_markers::Metadata::new(),
            method: DctMethod::Integer,
            precision,
            quality,
            smoothing: 0,
            quant_tables: None,
            sampling_factors: None,
            component_quantization: None,
            arithmetic_tables: None,
            huffman_tables: None,
            restart_interval: 0,
            restart_rows: 0,
            optimize_huffman: false,
            scans: None,
        }
    }

    // The backend uses fixed selectors and accepts only progressive scripts.
    fn direct_coefficients(&self, process: &Process) -> bool {
        self.method != DctMethod::Integer
            || self.sampling_factors.is_some()
            || self.component_quantization.is_some()
            || self.huffman_tables.is_some()
            || self.arithmetic_tables.is_some()
            || (self.scans.is_some() && matches!(process.sof, 0xc0 | 0xc1 | 0xc9))
    }

    fn configure(
        &self,
        process: &Process,
        mut opts: EncodeOptions,
    ) -> Result<EncodeOptions, CodecError> {
        if let Some(scans) = self
            .scans
            .as_ref()
            .filter(|_| matches!(process.sof, 0xc2 | 0xca))
        {
            if scans.is_empty() || scans.len() > MAX_PROGRESSIVE_SCANS {
                return Err(CodecError::InvalidData(
                    "invalid progressive JPEG scan count".into(),
                ));
            }
            let mut dc = [false; 4];
            let mut successive = false;
            for scan in scans {
                successive |= scan.approx_high != 0 || scan.approx_low != 0;
                // The backend checks band histories, but permits an AC scan
                // before the corresponding component's initial DC scan.
                if !(1..=4).contains(&scan.components.len())
                    || scan.components.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(CodecError::InvalidData(
                        "invalid JPEG scan component order".into(),
                    ));
                }
                for &index in &scan.components {
                    let seen = dc.get_mut(index).ok_or_else(|| {
                        CodecError::InvalidData("invalid JPEG component index".into())
                    })?;
                    if scan.is_dc() {
                        *seen = true;
                    } else if !*seen {
                        return Err(CodecError::InvalidData(
                            "JPEG AC scan precedes DC scan".into(),
                        ));
                    }
                }
            }
            if process.spectral() == successive {
                return Err(CodecError::InvalidData(
                    "JPEG approximation bits disagree with selected process".into(),
                ));
            }
            if !self.direct_coefficients(process) {
                opts.progressive_script = Some(scans.clone());
            }
        }
        if let Some(tables) = &self.huffman_tables {
            if opts.entropy == EntropyCoding::Arithmetic
                || (process.sof == 0xc0 && tables.selectors.iter().any(|&(d, a)| d > 1 || a > 1))
            {
                return Err(CodecError::InvalidData(
                    "invalid Huffman options for JPEG process".into(),
                ));
            }
        }
        if self.arithmetic_tables.is_some() && opts.entropy != EntropyCoding::Arithmetic {
            return Err(CodecError::InvalidData(
                "DAC requires arithmetic JPEG".into(),
            ));
        }
        if self.optimize_huffman && opts.entropy == EntropyCoding::Arithmetic {
            return Err(CodecError::InvalidData(
                "arithmetic JPEG does not use Huffman tables".into(),
            ));
        }
        let downsampling = match self.smoothing {
            0 => oxiarc_jpeg::Downsampling::Box,
            1..=100 => oxiarc_jpeg::Downsampling::Smooth(self.smoothing),
            _ => {
                return Err(CodecError::InvalidData(
                    "JPEG smoothing must be in 0..=100".into(),
                ))
            }
        };
        opts.downsampling = downsampling;
        opts.optimize_huffman = self.optimize_huffman;
        opts.restart_interval = match (self.restart_interval, self.restart_rows) {
            (n, 0) => RestartInterval::Mcus(n),
            (0, n) => RestartInterval::McuRows(n),
            _ => {
                return Err(CodecError::InvalidData(
                    "choose JPEG restart rows or MCUs, not both".into(),
                ))
            }
        };
        if self.quant_tables.is_some() && self.component_quantization.is_some() {
            return Err(CodecError::InvalidData(
                "conflicting JPEG quantization options".into(),
            ));
        }
        if let Some(tables) = self.quant_tables {
            if tables
                .iter()
                .flatten()
                .any(|&v| v == 0 || (opts.force_baseline && v > 255))
            {
                return Err(CodecError::InvalidData(
                    "invalid JPEG quantizer for selected process".into(),
                ));
            }
            let [luma, chroma] = tables.map(QuantTable::from_natural);
            opts.quant_tables =
                QuantTableSource::Custom(Box::new([Some(luma), Some(chroma), None, None]));
        }
        Ok(opts)
    }

    /// Encode a standalone grayscale JPEG.
    pub fn encode_gray(&self, image: &GrayImage<u16>, uid: &str) -> Result<Vec<u8>, CodecError> {
        self.encode(image.data(), image.width(), image.height(), uid, None)
    }

    /// Encode RGB samples in the requested color representation.
    pub fn encode_rgb(
        &self,
        image: &RgbImage,
        uid: &str,
        color: Color,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode(
            image.data().as_flattened(),
            image.width(),
            image.height(),
            uid,
            Some(color),
        )
    }

    fn encode(
        &self,
        pixels: &[u16],
        width: u32,
        height: u32,
        uid: &str,
        color: Option<Color>,
    ) -> Result<Vec<u8>, CodecError> {
        let process = standalone_dct(uid)?;
        let (w, h) = jpeg_dimensions(width, height)?;
        validate_dct(process, self.precision, self.quality, pixels)?;
        let (input, opts) = dct_options(process, self.precision, self.quality, color);
        write_dct(
            process,
            pixels,
            w,
            h,
            input,
            self.configure(process, opts)?,
            Some(self),
        )
    }

    /// Encode two independent components.
    pub fn encode_pair(&self, image: &Image<[u16; 2]>, uid: &str) -> Result<Vec<u8>, CodecError> {
        let (bits, quality) = (self.precision, self.quality);
        let process = standalone_dct(uid)?;
        let (w, h) = jpeg_dimensions(image.width(), image.height())?;
        let pixels = image.data().as_flattened();
        validate_dct(process, bits, quality, pixels)?;
        let opts = dct_settings(
            process,
            bits,
            quality,
            ColorSpace::Unknown(2),
            Subsampling::S444,
        );
        write_dct(
            process,
            pixels,
            w,
            h,
            InputColor::LumaAlpha,
            self.configure(process, opts)?,
            Some(self),
        )
    }

    /// Encode CMYK with zero denoting no ink.
    pub fn encode_cmyk(
        &self,
        image: &Image<[u16; 4]>,
        uid: &str,
        color: CmykColor,
    ) -> Result<Vec<u8>, CodecError> {
        let (bits, quality) = (self.precision, self.quality);
        let process = standalone_dct(uid)?;
        let (w, h) = jpeg_dimensions(image.width(), image.height())?;
        let pixels = image.data().as_flattened();
        validate_dct(process, bits, quality, pixels)?;
        let (space, sampling) = match color {
            CmykColor::Cmyk => (ColorSpace::Cmyk, Subsampling::S444),
            CmykColor::Ycck444 => (ColorSpace::Ycck, Subsampling::S444),
            CmykColor::Ycck422 => (ColorSpace::Ycck, Subsampling::S422),
            CmykColor::Ycck420 => (ColorSpace::Ycck, Subsampling::S420),
            CmykColor::Ycck440 => (ColorSpace::Ycck, Subsampling::S440),
            CmykColor::Ycck411 => (ColorSpace::Ycck, Subsampling::S411),
            CmykColor::Ycck441 => (
                ColorSpace::Ycck,
                Subsampling::Custom([(1, 4), (1, 1), (1, 1), (1, 4)]),
            ),
        };
        let opts = dct_settings(process, bits, quality, space, sampling);
        // The backend emits APP14 and takes Adobe-inverted CMYK samples.
        let max = (1u16 << bits) - 1;
        let inverted: Vec<_> = pixels.iter().map(|v| max - v).collect();
        write_dct(
            process,
            &inverted,
            w,
            h,
            InputColor::Cmyk,
            self.configure(process, opts)?,
            Some(self),
        )
    }
}

#[cfg(feature = "jpeg-extended")]
fn write_dct(
    process: &Process,
    pixels: &[u16],
    w: u16,
    h: u16,
    input: InputColor,
    opts: EncodeOptions,
    options: Option<&DctOptions>,
) -> Result<Vec<u8>, CodecError> {
    if let Some(settings) = options.filter(|o| o.direct_coefficients(process)) {
        return forward::encode(
            settings,
            forward::Source::Interleaved(pixels, input),
            (w, h),
            &opts,
            process,
        );
    }
    let precision = opts.precision;
    let mut encoder = crate::jpeg::encoder(Vec::new(), opts, options.map(|o| &o.metadata))?;
    encoder
        .encode_u16(pixels, w, h, input)
        .map_err(backend(process.name))?;
    confirm_process(
        encoder.finish().map_err(backend(process.name))?,
        process,
        precision,
    )
}

#[cfg(feature = "jpeg-extended")]
fn confirm_process(mut bytes: Vec<u8>, process: &Process, bits: u8) -> Result<Vec<u8>, CodecError> {
    // Baseline sequential syntax is a subset of Process 2. The encoder
    // picks SOF0 whenever possible, but UID .51 requires SOF1 on output.
    let sof = jpeg_sof_index(&bytes)
        .ok_or_else(|| CodecError::InvalidData("missing JPEG frame header".into()))?;
    match bytes[sof] {
        0xc0 if bits == 8 && process.sof == 0xc1 => bytes[sof] = 0xc1,
        code if code == process.sof => (),
        _ => {
            return Err(CodecError::InvalidData(
                "unexpected JPEG coding process".into(),
            ))
        }
    }
    Ok(bytes)
}

/// Arithmetic JPEG Lossless (Process 15) encoding parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(feature = "jpeg-extended")]
pub struct LosslessOptions {
    /// Stored sample precision, 2 through 16 bits.
    pub precision: u16,
    /// T.81 predictor selection, 1 through 7.
    pub predictor: u8,
    /// Low bits to omit. Every omitted bit must be zero in every sample.
    pub point_transform: u8,
    /// Rows per restart interval. Zero disables restarts.
    pub restart_rows: u16,
}

#[cfg(feature = "jpeg-extended")]
impl LosslessOptions {
    /// Select predictor 1 with no point transform or restarts.
    pub const fn new(precision: u16) -> Self {
        Self {
            precision,
            predictor: 1,
            point_transform: 0,
            restart_rows: 0,
        }
    }

    /// Attach APP and COM segments to each encoded Process 15 image.
    pub fn with_metadata(self, metadata: &crate::jpeg_markers::Metadata) -> LosslessEncoder<'_> {
        LosslessEncoder {
            options: self,
            metadata,
        }
    }

    /// Encode two independent channels using arithmetic JPEG Lossless.
    pub fn encode_pair(self, image: &Image<[u16; 2]>) -> Result<Vec<u8>, CodecError> {
        self.with_metadata(&crate::jpeg_markers::Metadata::new())
            .encode_pair(image)
    }

    /// Encode independent CMYK channels without Adobe inversion.
    pub fn encode_cmyk(self, image: &Image<[u16; 4]>) -> Result<Vec<u8>, CodecError> {
        self.with_metadata(&crate::jpeg_markers::Metadata::new())
            .encode_cmyk(image)
    }

    pub(crate) fn encode(
        self,
        pixels: &[u16],
        width: u32,
        height: u32,
        rgb: bool,
    ) -> Result<Vec<u8>, CodecError> {
        let (input, space) = if rgb {
            (InputColor::Rgb, ColorSpace::Rgb)
        } else {
            (InputColor::Luma, ColorSpace::Luma)
        };
        self.with_metadata(&crate::jpeg_markers::Metadata::new())
            .encode_components(pixels, width, height, input, space)
    }
}

/// Arithmetic lossless encoder borrowing a validated set of JPEG markers.
#[derive(Clone, Copy, Debug)]
#[cfg(feature = "jpeg-extended")]
pub struct LosslessEncoder<'a> {
    options: LosslessOptions,
    metadata: &'a crate::jpeg_markers::Metadata,
}

#[cfg(feature = "jpeg-extended")]
impl LosslessEncoder<'_> {
    /// Encode a monochrome image.
    pub fn encode_gray(self, image: &GrayImage<u16>) -> Result<Vec<u8>, CodecError> {
        self.encode_components(
            image.data(),
            image.width(),
            image.height(),
            InputColor::Luma,
            ColorSpace::Luma,
        )
    }

    /// Encode independent RGB channels.
    pub fn encode_rgb(self, image: &Image<[u16; 3]>) -> Result<Vec<u8>, CodecError> {
        self.encode_components(
            image.data().as_flattened(),
            image.width(),
            image.height(),
            InputColor::Rgb,
            ColorSpace::Rgb,
        )
    }

    /// Encode two independent channels using arithmetic JPEG Lossless.
    pub fn encode_pair(self, image: &Image<[u16; 2]>) -> Result<Vec<u8>, CodecError> {
        self.encode_components(
            image.data().as_flattened(),
            image.width(),
            image.height(),
            InputColor::LumaAlpha,
            ColorSpace::Unknown(2),
        )
    }

    /// Encode independent C, M, Y and K ink channels using arithmetic JPEG Lossless.
    /// The stream uses CMYK component identifiers without Adobe inversion.
    pub fn encode_cmyk(self, image: &Image<[u16; 4]>) -> Result<Vec<u8>, CodecError> {
        self.encode_components(
            image.data().as_flattened(),
            image.width(),
            image.height(),
            InputColor::Cmyk,
            ColorSpace::Cmyk,
        )
    }

    fn encode_components(
        self,
        pixels: &[u16],
        width: u32,
        height: u32,
        input: InputColor,
        space: ColorSpace,
    ) -> Result<Vec<u8>, CodecError> {
        let options = self.options;
        let (w, h) = jpeg_dimensions(width, height)?;
        if !(2..=16).contains(&options.precision)
            || !(1..=7).contains(&options.predictor)
            || u16::from(options.point_transform) >= options.precision
            || pixels
                .iter()
                .any(|&v| u32::from(v) >= 1u32 << options.precision)
        {
            return Err(CodecError::InvalidData(
                "invalid arithmetic JPEG lossless parameters".into(),
            ));
        }
        let mask = (1u16 << options.point_transform) - 1;
        if mask != 0 && pixels.iter().any(|&v| v & mask != 0) {
            return Err(CodecError::InvalidData(
                "JPEG Lossless point transform would discard sample bits".into(),
            ));
        }
        let interval = w.checked_mul(options.restart_rows).ok_or_else(|| {
            CodecError::InvalidData("JPEG restart interval exceeds 65535 MCUs".into())
        })?;
        let opts = EncodeOptions {
            process: EncodeProcess::Lossless {
                predictor: options.predictor,
                point_transform: options.point_transform,
            },
            entropy: EntropyCoding::Arithmetic,
            precision: options.precision as u8,
            jpeg_color_space: Some(space),
            subsampling: Subsampling::S444,
            restart_interval: RestartInterval::Mcus(interval),
            // Complementing CMYK before a point transform would set the
            // very bits it discards. Keep samples in their original polarity.
            write_adobe: if space == ColorSpace::Cmyk {
                MarkerPolicy::Never
            } else {
                MarkerPolicy::Auto
            },
            ..Default::default()
        };
        let mut encoder = crate::jpeg::encoder(Vec::new(), opts, Some(self.metadata))?;
        encoder
            .encode_u16(pixels, w, h, input)
            .map_err(backend(LOSSLESS_ARITHMETIC.name))?;
        encoder.finish().map_err(backend(LOSSLESS_ARITHMETIC.name))
    }
}

#[cfg(feature = "jpeg-extended")]
impl Dataset {
    /// Encode independent RGB components using arithmetic JPEG Lossless.
    pub fn set_arithmetic_jpeg_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        opts: LosslessOptions,
    ) -> Result<(), DicosError> {
        let (w, h) = crate::color::validate_rgb(frames, opts.precision)?;
        let pd = crate::color::encode_frames(frames, |frame, out| {
            *out = opts.encode(bytemuck::cast_slice(frame.data()), w, h, true)?;
            Ok(())
        })?;
        self.install_rgb(w, h, opts.precision, LOSSLESS_ARITHMETIC.uid, pd);
        Ok(())
    }

    /// Replace the image with unsigned 8- or 12-bit grayscale JPEG Extended frames.
    /// The compression is lossy at every quality setting (1 through 100).
    /// Preserves MONOCHROME1 and otherwise writes MONOCHROME2.
    /// The dataset stays unchanged if any frame fails.
    pub fn set_jpeg_extended_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        bits: u8,
        quality: u8,
    ) -> Result<(), DicosError> {
        self.set_jpeg_dct_frames(frames, bits, quality, transfer::JPEG_EXTENDED)
    }

    /// Encode grayscale DCT frames for UID .51 or retired .52–.56 and .59–.64.
    /// With `color-jpeg`, UID .50 selects 8-bit Baseline.
    /// Use the retired processes only for interchange with legacy systems.
    pub fn set_jpeg_dct_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        bits: u8,
        quality: u8,
        uid: &str,
    ) -> Result<(), DicosError> {
        #[cfg(feature = "color-jpeg")]
        if uid == transfer::JPEG_BASELINE && bits == 8 {
            return self.set_jpeg_baseline_frames(frames, quality);
        }
        let p = process(uid)
            .filter(|p| !p.hierarchical_lossless() && p.sof != 0xcb)
            .ok_or_else(|| DicosError::UnsupportedTransferSyntax(uid.into()))?;
        self.encode_dct_gray(frames, bits, uid, |f| {
            encode_frame(p, f.data(), f.width(), f.height(), bits, quality, None)
        })
    }

    /// Encode non-hierarchical grayscale DCT frames with per-image metadata
    /// and explicit scan settings. Baseline requires the color-jpeg feature.
    pub fn set_jpeg_dct_frames_with_options(
        &mut self,
        frames: &[GrayImage<u16>],
        uid: &str,
        options: &DctOptions,
    ) -> Result<(), DicosError> {
        if uid == BASELINE.uid && !cfg!(feature = "color-jpeg") {
            return Err(DicosError::UnsupportedTransferSyntax(uid.into()));
        }
        standalone_dct(uid)?;
        self.encode_dct_gray(frames, options.precision, uid, |f| {
            options.encode_gray(f, uid)
        })
    }

    fn encode_dct_gray(
        &mut self,
        frames: &[GrayImage<u16>],
        bits: u8,
        uid: &str,
        encode: impl Fn(&GrayImage<u16>) -> Result<Vec<u8>, CodecError>,
    ) -> Result<(), DicosError> {
        let (w, h) = crate::gray::validate_frames(frames, u16::from(bits), false)?;
        let data = frames.iter().map(encode).collect::<Result<Vec<_>, _>>()?;
        let pd = PixelData::encapsulated(data, vec![]);
        self.record_lossy("ISO_10918_1", frames[0].num_pixels(), u16::from(bits), &pd)?;
        self.install_gray(w, h, u16::from(bits), false, uid, pd);
        Ok(())
    }

    /// Encode independent RGB channels for a retired DCT syntax (.52–.56 and .59–.64).
    pub fn set_legacy_jpeg_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        bits: u8,
        quality: u8,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_legacy_jpeg_rgb_frames_with_color(frames, bits, quality, uid, Color::Rgb)
    }

    /// Encode 8- or 12-bit RGB frames in a retired DCT syntax with explicit
    /// color conversion and sampling. Quality ranges from 1 to 100.
    pub fn set_legacy_jpeg_rgb_frames_with_color(
        &mut self,
        frames: &[RgbImage],
        bits: u8,
        quality: u8,
        uid: &str,
        color: Color,
    ) -> Result<(), DicosError> {
        let p = process(uid)
            .filter(|p| !p.hierarchical_lossless() && !matches!(p.sof, 0xc1 | 0xcb))
            .ok_or_else(|| DicosError::UnsupportedTransferSyntax(uid.into()))?;
        let (w, h) = crate::color::validate_rgb(frames, u16::from(bits))?;
        let data = frames
            .iter()
            .map(|f| {
                encode_frame(
                    p,
                    bytemuck::cast_slice(f.data()),
                    w,
                    h,
                    bits,
                    quality,
                    Some(color),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let pd = PixelData::encapsulated(data, vec![]);
        self.record_lossy(
            "ISO_10918_1",
            frames[0].num_pixels() * 3,
            u16::from(bits),
            &pd,
        )?;
        self.install_rgb(w, h, u16::from(bits), uid, pd);
        let photo = match color {
            Color::Rgb => return Ok(()),
            Color::Ycbcr444 => "YBR_FULL",
            _ => "YBR_FULL_422",
        };
        self.put_string(crate::tag::PHOTOMETRIC_INTERPRETATION, crate::Vr::CS, photo);
        Ok(())
    }
}
