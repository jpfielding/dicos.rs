//! JPEG Extended and retired T.81 processes.
//!
//! [DICOM PS3.5 Table 8.2.1-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
//! limits the Extended transfer syntax to unsigned monochrome. Use
//! [`Dataset::set_jpeg_extended_frames`] for DICOM. The SOF1 color functions
//! operate on standalone JPEG streams.
mod hierarchy;
pub(crate) use hierarchy::dct::geiis_range_recovery;
pub use hierarchy::{
    decode_hierarchical_planes, encode_hierarchical_lossless_ybr, encode_hierarchical_planes,
    encode_hierarchical_planes_with_levels, encode_hierarchical_planes_with_schedule,
    encode_hierarchical_ybr, encode_hierarchical_ybr_with_levels,
    encode_hierarchical_ybr_with_schedule,
};

use crate::{
    codec::Codec,
    codec_registry::{jpeg_dimensions, jpeg_sof_index},
    img::Image,
    jpeg::backend,
    transfer, CodecError, Dataset, DicosError, GrayImage, PixelData, RgbImage,
};
use oxiarc_jpeg::{
    CodingProcess, ColorSpace, EncodeOptions, EncodeProcess, EntropyCoding, InputColor,
    MarkerPolicy, RestartInterval, ScanSpec, Subsampling,
};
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

// T.81 Annex G: SOF2/SOF10 identify both progressive modes. Spectral
// selection alone has zero Ah and Al in every SOS. Skip marker payloads
// (including APP data), stuffed FF bytes and restart markers.
fn successive(data: &[u8]) -> Option<bool> {
    let mut rest = crate::jpeg_header::skip_fill(data).strip_prefix(&[255, 216])?;
    let mut saw_scan = false;
    while !rest.is_empty() {
        let prefix = rest.iter().position(|&b| b == 0xff)?;
        rest = &rest[prefix + 1..];
        while rest.first() == Some(&0xff) {
            rest = &rest[1..];
        }
        let (&code, body) = rest.split_first()?;
        rest = body;
        match code {
            0 | 1 | 0xd0..=0xd7 => continue,
            0xd9 => return saw_scan.then_some(false),
            0xd8 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes(rest.get(..2)?.try_into().ok()?));
        if len < 2 {
            return None;
        }
        let segment = rest.get(..len)?;
        if code == 0xda {
            if len != 6 + 2 * usize::from(*segment.get(2)?) {
                return None;
            }
            saw_scan = true;
            if segment[len - 1] != 0 {
                return Some(true);
            }
        }
        rest = &rest[len..];
    }
    None
}

pub(crate) fn sniff(data: &[u8], sof: u8) -> Option<&'static dyn Codec> {
    if sof == 0xde {
        return hierarchy::identify(&crate::jpeg_header::resolve_heights(data).ok()?)
            .map(|p| p as &dyn Codec);
    }
    let spectral = matches!(sof, 0xc2 | 0xca) && !successive(data)?;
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
}

/// Encode an RGB image at 8 or 12 bits per channel and quality 1–100.
/// Output is lossy even at quality 100. The stream uses SOF1 at both precisions.
#[clippy::msrv = "1.85.0"] // The optional oxiarc-jpeg dependency requires Rust 1.85.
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
    decode_standalone(data, width, height, Some(ColorSpace::Rgb))
}

/// Decode a standalone two-component JPEG without interpreting either channel.
pub fn decode_pair(data: &[u8], width: u32, height: u32) -> Result<Image<[u16; 2]>, CodecError> {
    decode_standalone(data, width, height, None)
}

/// Decode standalone CMYK or YCCK. Zero denotes no ink on every channel.
/// The decoder accounts for Adobe APP14 inversion and preserves precision.
pub fn decode_cmyk(data: &[u8], width: u32, height: u32) -> Result<Image<[u16; 4]>, CodecError> {
    decode_standalone(data, width, height, Some(ColorSpace::Cmyk))
}

fn decode_standalone<const N: usize>(
    data: &[u8],
    width: u32,
    height: u32,
    output: Option<ColorSpace>,
) -> Result<Image<[u16; N]>, CodecError> {
    let sof = jpeg_sof_index(data)
        .map(|i| data[i])
        .ok_or_else(|| CodecError::InvalidData("missing JPEG frame header".into()))?;
    let p = match sof {
        0xc0 => &BASELINE,
        0xc3 => &LOSSLESS,
        0xc1 | 0xc2 | 0xc9..=0xcb => PROCESSES
            .iter()
            .find(|p| p.sof == sof && !p.spectral())
            .ok_or_else(|| CodecError::Unsupported("unsupported JPEG process".into()))?,
        _ => return Err(CodecError::Unsupported("unsupported JPEG process".into())),
    };
    let samples = read_samples(p, data, width, height, N as u8, None, output)?;
    Image::from_data(width, height, pixels(&samples))
        .ok_or_else(|| CodecError::InvalidData("incorrect JPEG sample count".into()))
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
    let (w, h) = jpeg_dimensions(width, height)?;
    let resolved = crate::jpeg_header::resolve_heights(data)?;
    let data = resolved.as_ref();
    if process.hierarchical_dct() || process.hierarchical_lossless() {
        return hierarchy::decode(process, data, w, h, components, stored)?.interleave();
    }
    let mut decoder = crate::jpeg::decoder(data, w, h, components, process.sof, output);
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
        || (process.spectral() && successive(data) != Some(false))
    {
        return Err(CodecError::InvalidData(
            "JPEG process, precision or dimensions disagree with transfer syntax or image layout"
                .into(),
        ));
    }
    decoder.decode_u16().map_err(backend(process.name))
}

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
    };
    (
        input,
        dct_settings(process, bits, quality, space, subsampling),
    )
}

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
    write_dct(process, pixels, w, h, input, opts)
}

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
pub enum CmykColor {
    Cmyk,
    Ycck444,
    Ycck422,
    Ycck420,
    Ycck440,
    Ycck411,
}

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
pub fn encode_pair(
    image: &Image<[u16; 2]>,
    bits: u8,
    quality: u8,
    uid: &str,
) -> Result<Vec<u8>, CodecError> {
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
    write_dct(process, pixels, w, h, InputColor::LumaAlpha, opts)
}

/// Encode a standalone four-channel JPEG with zero denoting no ink.
/// The process UID, precision and quality follow [`encode_pair`].
pub fn encode_cmyk(
    image: &Image<[u16; 4]>,
    bits: u8,
    quality: u8,
    uid: &str,
    color: CmykColor,
) -> Result<Vec<u8>, CodecError> {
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
    };
    let opts = dct_settings(process, bits, quality, space, sampling);
    // The backend emits APP14 and takes Adobe-inverted CMYK samples.
    let max = (1u16 << bits) - 1;
    let inverted: Vec<_> = pixels.iter().map(|v| max - v).collect();
    write_dct(process, &inverted, w, h, InputColor::Cmyk, opts)
}

fn write_dct(
    process: &Process,
    pixels: &[u16],
    w: u16,
    h: u16,
    input: InputColor,
    opts: EncodeOptions,
) -> Result<Vec<u8>, CodecError> {
    let bits = opts.precision;
    let mut bytes = oxiarc_jpeg::encode_u16_to_vec_with_options(pixels, w, h, input, &opts)
        .map_err(backend(process.name))?;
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
        self.encode_components(pixels, width, height, input, space)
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
        let (w, h) = jpeg_dimensions(width, height)?;
        if !(2..=16).contains(&self.precision)
            || !(1..=7).contains(&self.predictor)
            || u16::from(self.point_transform) >= self.precision
            || pixels
                .iter()
                .any(|&v| u32::from(v) >= 1u32 << self.precision)
        {
            return Err(CodecError::InvalidData(
                "invalid arithmetic JPEG lossless parameters".into(),
            ));
        }
        let mask = (1u16 << self.point_transform) - 1;
        if mask != 0 && pixels.iter().any(|&v| v & mask != 0) {
            return Err(CodecError::InvalidData(
                "JPEG Lossless point transform would discard sample bits".into(),
            ));
        }
        let interval = w.checked_mul(self.restart_rows).ok_or_else(|| {
            CodecError::InvalidData("JPEG restart interval exceeds 65535 MCUs".into())
        })?;
        let opts = EncodeOptions {
            process: EncodeProcess::Lossless {
                predictor: self.predictor,
                point_transform: self.point_transform,
            },
            entropy: EntropyCoding::Arithmetic,
            precision: self.precision as u8,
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
        oxiarc_jpeg::encode_u16_to_vec_with_options(pixels, w, h, input, &opts)
            .map_err(backend(LOSSLESS_ARITHMETIC.name))
    }
}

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
        let (w, h) = crate::gray::validate_frames(frames, u16::from(bits), false)?;
        let data = frames
            .iter()
            .map(|f| encode_frame(p, f.data(), w, h, bits, quality, None))
            .collect::<Result<Vec<_>, _>>()?;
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
