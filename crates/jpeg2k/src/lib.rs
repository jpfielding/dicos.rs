//! JPEG 2000 Part-1 grayscale, RGB and planar codec (ITU-T T.800).
//!
//! Implements reversible 5/3 and irreversible 9/7 transforms, EBCOT tier-1/tier-2 coding,
//! and MQ arithmetic coding for lossless and lossy compression.
//!
//! # Conformance scope
//!
//! Encodes and decodes multiple reversible or irreversible layers of signed or unsigned 1–38 bit samples.
//! Use [`decode_planar`] and [`encode_planar`] for independently sampled components.
//! The T.800 profile supports
//! one or more tiles, all five progression orders, all six Part 1 code-block styles, and nonzero grid origins.
//! Verified against OpenJPEG in both directions. 1.0.0 / Go raw-DWT files
//! remain decodable via [`LegacyPolicy`] (`Auto` by default).

use crate::error::CodecError;

pub mod error;
pub mod rate;

// `bitstream` still carries the bit-granularity `BitReader`/`BitWriter` helpers
// that the conformant pipeline does not use (packet I/O has its own stuffing bit
// codec). Only `ByteReader` and `ByteWriter` are live.
#[allow(dead_code)]
mod bitstream;
mod codestream;
mod dwt;
mod ebcot;
mod geometry;
#[cfg(feature = "htj2k")]
mod ht;
// Frozen v1.0.0 raw-DWT tile pipeline, gated behind `legacy-decode`. Only its
// `TileDecoder` is live now (the conformant encoder replaced `TileEncoder`), so
// the frozen encoder half is a genuinely-unused legacy helper.
#[cfg(feature = "legacy-decode")]
#[allow(dead_code)]
mod legacy;
// `markers` exposes structural helpers (tile counts, code-block dims) that are
// part of its API surface but not all consumed by the tile pipeline.
#[allow(dead_code)]
mod markers;
mod mq;
mod packed;
mod packet;
mod rct;
mod tagtree;
mod tile;

pub use codestream::{
    component_registration, decode, decode_gray32, decode_gray64, decode_indices,
    decode_jpp_planar64, decode_jpp_planar64_with_order, decode_jpp_window64, decode_jpt_planar64,
    decode_jpt_window64, decode_planar, decode_planar32, decode_planar64, decode_rgb, decode_rgb32,
    decode_rgb64, decode_rgba, decode_rgba32, decode_rgba64, decode_window64, decode_with_options,
    encode, encode_component_planes, encode_component_wavelet, encode_gray32, encode_gray64,
    encode_jp2_planar, encode_jp2_planar32, encode_jp2_planar64, encode_jp2_rgba,
    encode_jp2_rgba32, encode_jp2_rgba64, encode_jp2_with_layout, encode_jp2_with_layout32,
    encode_jp2_with_layout64, encode_jpx, encode_planar, encode_planar32, encode_planar64,
    encode_rgb, encode_rgb32, encode_rgb64, part2_component_count, reassemble_jpt,
    reassemble_jpt_with_order, ComponentPlane, DecodeOptions, GridDensity, Jp2Association,
    Jp2Channel, Jp2ColorSpace, Jp2Layout, Jp2PaletteColumn, Jp2Resolution, JpipEnd, JpipStream,
    JpxAnimation, JpxFile, JpxFrame, JpxLayer, LegacyPolicy, PlanarImage,
};
#[cfg(feature = "htj2k")]
pub use codestream::{decode_jph_hdr, HdrImage};
pub use markers::ProgressionOrder;
pub use packed::PacketHeaders;

/// Coding parameters for a single JPEG 2000 component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentCoding {
    /// Log2 code-block dimensions. Each is 2 through 10, with sum at most 12.
    pub cb_width_exp: u8,
    pub cb_height_exp: u8,
    /// Wavelet decomposition depth (0 through 32).
    pub num_decomp_levels: u8,
    /// Log2 precinct dimensions, lowest resolution first. Empty uses 15 by 15 exponents.
    pub precinct_exponents: Vec<(u8, u8)>,
}

/// A JPEG 2000 progression volume (POC). Ranges exclude their upper bound.
/// Packets covered by an earlier volume are skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressionChange {
    /// Resolution indices, from the coarsest (zero) to the finest.
    pub resolutions: std::ops::Range<u8>,
    /// Component indices in frame order.
    pub components: std::ops::Range<u16>,
    /// Exclusive upper layer bound. Use 1 for a single layer.
    pub layer_end: u16,
    /// Traversal order for the selected packets.
    pub order: ProgressionOrder,
}

impl ProgressionChange {
    pub(crate) fn validate(&self) -> Result<(), CodecError> {
        if self.resolutions.is_empty()
            || self.resolutions.end > 33
            || self.components.is_empty()
            || self.components.end > 16384
            || self.layer_end == 0
        {
            return Err(CodecError::InvalidData("invalid progression volume".into()));
        }
        Ok(())
    }
}

/// JPEG 2000 Part 1 code-block coding options (T.800 Annex D).
/// All switches are independent and disabled by default.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CodeBlockStyle {
    /// Send propagation and refinement bits directly after the first ten passes.
    pub bypass: bool,
    /// Restore the initial MQ probabilities after each pass.
    pub reset: bool,
    /// Terminate every pass in a separate codeword segment.
    pub terminate_each_pass: bool,
    /// Ignore samples in the following four-row stripe when forming contexts.
    pub vertical_causal: bool,
    /// Use predictable termination for error resilience.
    pub predictable_termination: bool,
    /// Append a uniform 1010 symbol to every cleanup pass.
    pub segmentation_symbols: bool,
}

impl CodeBlockStyle {
    fn bits(self) -> u8 {
        self.bypass as u8
            | (self.reset as u8) << 1
            | (self.terminate_each_pass as u8) << 2
            | (self.vertical_causal as u8) << 3
            | (self.predictable_termination as u8) << 4
            | (self.segmentation_symbols as u8) << 5
    }

    fn from_bits(bits: u8) -> Self {
        Self {
            bypass: bits & 1 != 0,
            reset: bits & 2 != 0,
            terminate_each_pass: bits & 4 != 0,
            vertical_causal: bits & 8 != 0,
            predictable_termination: bits & 16 != 0,
            segmentation_symbols: bits & 32 != 0,
        }
    }
}

/// A Part 1 scalar step in the normalized wavelet domain. For precision P,
/// the interval is `2^(P - exponent) * (1 + mantissa/2048)` sample units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuantizationStep {
    /// Five-bit exponent. Up to 30 for narrow samples, 31 above 16-bit precision.
    pub exponent: u8,
    /// Eleven fractional bits (0..=2047).
    pub mantissa: u16,
}

/// Wavelet transform and scalar quantization for all quality layers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Quantization {
    /// Lossless integer 5/3 transform.
    #[default]
    Reversible,
    /// Lossy 9/7 transform. Detail steps derive from the lowest resolution.
    ScalarDerived(QuantizationStep),
    /// Lossy 9/7 transform with one step repeated across all bands or a
    /// table in LL, HL, LH, HH, ... order from lowest to highest resolution.
    /// Components with fewer levels use the corresponding prefix.
    ScalarExpounded(Vec<QuantizationStep>),
}

impl Quantization {
    /// Whether encoding uses irreversible compression.
    pub fn is_lossy(&self) -> bool {
        !matches!(self, Self::Reversible)
    }
}

/// A rectangular Maxshift selection in image-relative reference-grid pixels.
/// Ranges exclude the end. Overlapping selections are combined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionOfInterest {
    /// Horizontal range relative to the left edge of the image.
    pub x: std::ops::Range<u32>,
    /// Vertical range relative to the top edge of the image.
    pub y: std::ops::Range<u32>,
    /// Zero-based component index, or all components if absent.
    pub component: Option<u16>,
}

/// Block coder selection for Part 15 codestreams (T.814 A.3–A.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum HtBlockCoding {
    /// Use HT for all components.
    #[default]
    HtOnly,
    /// Use Part 1 for the listed zero-based component indices after any
    /// color transform. Other components use HT.
    Part1Components(Vec<u16>),
    /// Encode each nonempty block both ways and compare payload sizes.
    /// This costs extra encoding time and requires a mixed decoder.
    Mixed,
}

/// JPEG 2000 Part 2 Annex K point transform for one raw image plane.
/// Gamma and lookup curves may lose precision even with reversible spatial coding.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PointTransform {
    /// Cancel an inherited transform for this tile and plane.
    Identity,
    /// Convert negative signed words between sign-magnitude and two's complement.
    /// Unsigned samples pass through unchanged.
    SignMagnitude,
    /// K-1 gamma with a linear toe. Parameters are quantized to the
    /// marker's 8-bit integer and 16-bit fractional representation.
    Gamma {
        exponent: f64,
        slope: f64,
        threshold: f64,
        scale: f64,
        offset: f64,
    },
    /// Piecewise linear reconstruction curve over the normalized interval
    /// [min, max]. Supply monotone unsigned values of the given bit precision.
    /// The encoder inverts the curve and clips values outside its range.
    Lookup {
        min: f64,
        max: f64,
        precision: u8,
        values: Vec<u32>,
    },
}

/// T.801 Table A.28 storage format for custom kernel parameters.
/// Binary128 stores the supplied binary64 values exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WaveletParameterFormat {
    Int8 = 0,
    Int16 = 1,
    Binary32 = 2,
    Binary64 = 3,
    Binary128 = 4,
}

/// Boundary handling for a Part 2 wavelet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveletExtension {
    /// Annex G. Supply only the positive half of each symmetric filter.
    WholeSample,
    /// Annex H. Supply all taps and reflect at the signal endpoints.
    Reflect,
    /// Annex H. Extend each parity with its nearest endpoint.
    Constant,
}

/// One lifting operation in analysis order (T.801 A.3.5).
#[derive(Clone, Debug, PartialEq)]
pub struct LiftingStep {
    /// First tap in the other subsequence. Must be zero for whole-sample filters.
    pub offset: i8,
    /// Base-two divisor exponent. Zero for irreversible kernels.
    pub shift: u8,
    /// Added before division and flooring. Zero for irreversible kernels.
    pub residue: i16,
    /// Reversible taps must be integral and exactly representable in the selected format.
    pub taps: Vec<f64>,
}

/// A raw JPEG 2000 Part 2 spatial or component wavelet. See T.801 Annexes G and H.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveletKernel {
    /// Filter symmetry and boundary extension.
    pub extension: WaveletExtension,
    /// Whether the first synthesis step (last analysis step) updates odd samples.
    pub first_odd: bool,
    /// None for reversible lifting, or the nonzero synthesis scale K for lossy coding.
    pub scale: Option<f64>,
    /// Lifting steps in forward order.
    pub steps: Vec<LiftingStep>,
}

/// Annex J transform across frames of a Part 2 component collection.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum ComponentTransform {
    /// One level of reversible 5/3 or irreversible 9/7.
    #[default]
    Wavelet,
    /// Standard 5/3 or 9/7 component wavelet with explicit grid geometry.
    MultilevelWavelet {
        /// Number of dyadic decomposition levels (1–32).
        levels: u8,
        /// Reference-grid offset of the first frame.
        origin: u32,
    },
    /// Raw Annex J component wavelet using a custom Annex G/H kernel.
    CustomWavelet {
        /// Applied independently to each channel across frames.
        kernel: WaveletKernel,
        /// Number of dyadic decomposition levels (1–32).
        levels: u8,
        /// Reference-grid offset of the first frame in the component dimension.
        origin: u32,
    },
    /// Predict each channel from the same channel in the previous frame.
    /// Lossy coding can accumulate prediction error within a collection.
    PreviousFrame,
    /// Annex J reversible decorrelation in synthesis order. For N frames
    /// supply N+1 rows of N coefficients. The divisor moves from the last
    /// column to the first, returning to the last for the final row.
    /// Divisors are powers of two. Only the final divisor may be negative.
    ReversibleMatrix(Vec<i32>),
    /// Annex J reversible dependency in synthesis order. For each frame
    /// j = 1..N-1, supply j predictor coefficients followed by a positive
    /// power-of-two divisor. Predictions use original, uncentered samples.
    ReversibleDependency(Vec<i32>),
    /// Row-major Annex J transforms for M = `frames` reconstructed planes
    /// and N coded planes per channel. Analysis has shape N × M, synthesis
    /// M × N. Only synthesis is written. Both require scalar quantization.
    IrreversibleMatrix {
        frames: usize,
        analysis: Vec<f64>,
        synthesis: Vec<f64>,
    },
    /// For frame j = 1..N-1, supply j weights in order starting at frame
    /// zero. Prediction uses original samples. Requires scalar quantization.
    IrreversibleDependency(Vec<f64>),
}

impl ComponentTransform {
    /// Required frames per collection, or `None` for variable-length transforms.
    pub fn frames_per_collection(&self) -> Result<Option<usize>, CodecError> {
        let n = match self {
            Self::Wavelet
            | Self::MultilevelWavelet { .. }
            | Self::CustomWavelet { .. }
            | Self::PreviousFrame => return Ok(None),
            Self::IrreversibleMatrix {
                frames,
                analysis,
                synthesis,
            } => {
                let m = *frames;
                if (1..=256).contains(&m)
                    && analysis.len() == synthesis.len()
                    && analysis.len() % m == 0
                    && (1..=256).contains(&(analysis.len() / m))
                    && analysis.iter().chain(synthesis).all(|v| v.is_finite())
                {
                    Some(m)
                } else {
                    None
                }
            }
            Self::IrreversibleDependency(a) => {
                (2..=256).find(|&n| n * (n - 1) / 2 == a.len() && a.iter().all(|v| v.is_finite()))
            }
            Self::ReversibleMatrix(a) => (1..=256).find(|&n| n * (n + 1) == a.len()),
            Self::ReversibleDependency(a) => (2..=256).find(|&n| n * (n + 1) / 2 - 1 == a.len()),
        };
        n.map(Some)
            .ok_or_else(|| CodecError::InvalidData("invalid Part 2 coefficient array".into()))
    }
}

/// Options for JPEG 2000 encoding.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Jpeg2kOptions {
    /// Optional T.800 CRG offsets in SIZ order, one (x, y) pair per coded
    /// component. Each axis uses 1/65536 of its sampling interval. Empty
    /// omits the marker. Registration does not shift encoded samples.
    pub component_registration: Vec<(u16, u16)>,
    /// Optional resolution boxes for JP2 and JPH files. Ignored for raw codestreams.
    pub jp2_resolution: Jp2Resolution,
    /// Use Part 15 HT coding and select JPH for file output (requires feature `htj2k`).
    /// Raw HT codestreams can combine Part 15 block coding with Part 2
    /// custom kernels, component transforms and point transforms.
    /// RPCL with inline headers writes one tile-part per resolution.
    pub high_throughput: bool,
    /// Block selection when `high_throughput` is enabled.
    pub ht_block_coding: HtBlockCoding,
    /// Prioritize these regions in quality layers with T.800 Maxshift.
    pub regions_of_interest: Vec<RegionOfInterest>,
    /// Defaults to reversible 5/3. Both scalar modes are lossy.
    pub quantization: Quantization,
    /// Coding switches shared by all components.
    pub code_block_style: CodeBlockStyle,
    /// Transform the first three equally sampled planes before wavelet coding.
    /// Reversible quantization selects RCT, scalar quantization selects ICT.
    /// Component indices for coding and regions refer to transformed planes.
    pub multi_component_transform: bool,
    /// Transform for [`encode_component_planes`]. Ignored by Part 1 encoders.
    pub part2_transform: ComponentTransform,
    /// Override the spatial wavelet for all coded planes in a raw codestream.
    pub spatial_kernel: Option<WaveletKernel>,
    /// Storage for custom spatial and component kernel parameters. Defaults
    /// to Int16 for reversible kernels and Binary64 for irreversible kernels.
    pub wavelet_parameter_format: Option<WaveletParameterFormat>,
    /// Annex K point transforms keyed by zero-based input plane, applied
    /// before any component transform. Supported for raw codestreams only.
    pub point_transforms: std::collections::BTreeMap<u16, PointTransform>,
    /// Annex K overrides keyed by (raster tile index, input plane), both
    /// zero-based. Use [`PointTransform::Identity`] to cancel the main curve.
    pub tile_point_transforms: std::collections::BTreeMap<(u16, u16), PointTransform>,
    /// Per-tile overrides for [`encode_component_planes`], keyed by zero-based
    /// raster tile index. All transforms must agree on the coded plane count.
    pub part2_tile_transforms: std::collections::BTreeMap<u16, ComponentTransform>,
    /// Interpret the input words as sign-extended two's-complement samples and mark
    /// the component signed in SIZ. Defaults to unsigned.
    pub signed: bool,
    /// Sample precision in bits (1 through 38). Values must fit without truncation.
    pub precision: u8,
    /// Top-left image sample in the JPEG 2000 reference grid.
    pub image_origin: (u32, u32),
    /// Top-left corner of the first tile, which must contain the image origin.
    pub tile_origin: (u32, u32),
    /// Log2 precinct width and height per resolution, lowest resolution first.
    /// Empty selects the default 2^15 by 2^15 precincts.
    pub precinct_exponents: Vec<(u8, u8)>,
    /// Per-channel overrides in RGB order. Unset entries use the frame defaults.
    /// Only index zero is available for grayscale images.
    pub component_coding: [Option<ComponentCoding>; 3],
    /// Location of packet headers. Defaults to inline.
    pub packet_headers: PacketHeaders,
    /// Low magnitude bit planes to omit after each preview layer, strictly
    /// decreasing from at most 30 (36 above 16-bit precision, 73 with Maxshift).
    /// A full layer always follows the previews.
    /// For example, `vec![8, 4]` writes three layers. Empty by default.
    pub preview_layers: Vec<u8>,
    /// Packet order for the encoded layers.
    pub progression: ProgressionOrder,
    /// Optional main-header POC volumes. Together they must cover every packet.
    pub progression_changes: Vec<ProgressionChange>,
    /// Emit start-of-packet and end-of-header markers respectively.
    pub sop: bool,
    pub eph: bool,
    /// Tile width (0 = image width)
    pub tile_width: u32,
    /// Tile height (0 = image height)
    pub tile_height: u32,
    /// Code-block width exponent (typical: 6 for 64)
    pub cb_width_exp: u8,
    /// Code-block height exponent (typical: 6 for 64)
    pub cb_height_exp: u8,
    /// Number of decomposition levels
    pub num_decomp_levels: u8,
}

impl Default for Jpeg2kOptions {
    fn default() -> Self {
        Self {
            jp2_resolution: Jp2Resolution::default(),
            component_registration: Vec::new(),
            high_throughput: false,
            ht_block_coding: HtBlockCoding::default(),
            regions_of_interest: Vec::new(),
            quantization: Quantization::default(),
            code_block_style: CodeBlockStyle::default(),
            multi_component_transform: false,
            part2_transform: ComponentTransform::default(),
            spatial_kernel: None,
            wavelet_parameter_format: None,
            point_transforms: Default::default(),
            tile_point_transforms: Default::default(),
            part2_tile_transforms: Default::default(),
            signed: false,
            precision: 16,
            image_origin: (0, 0),
            tile_origin: (0, 0),
            precinct_exponents: Vec::new(),
            component_coding: [None, None, None],
            packet_headers: PacketHeaders::Inline,
            preview_layers: Vec::new(),
            progression: ProgressionOrder::Lrcp,
            progression_changes: Vec::new(),
            sop: false,
            eph: false,
            tile_width: 0,
            tile_height: 0,
            cb_width_exp: 6,
            cb_height_exp: 6,
            num_decomp_levels: 5,
        }
    }
}

impl Jpeg2kOptions {
    /// Whether the codestream requires the Annex K extension.
    pub fn has_point_transforms(&self) -> bool {
        !self.point_transforms.is_empty() || !self.tile_point_transforms.is_empty()
    }

    /// Whether the requested transforms need raw Part 2 coding.
    pub fn requires_raw_part2(&self) -> bool {
        self.spatial_kernel.is_some()
            || self.has_point_transforms()
            || std::iter::once(&self.part2_transform)
                .chain(self.part2_tile_transforms.values())
                .any(|t| matches!(t, ComponentTransform::CustomWavelet { .. }))
    }

    /// Validate the options against the supported T.800 profile.
    ///
    /// - Code-block width/height exponents must each be in `2..=10` and their
    ///   sum must not exceed `12` (T.800 Table A.18).
    /// - Decomposition levels must not exceed `32`.
    /// - Zero tile dimensions span the corresponding image dimension.
    pub fn validate(&self) -> Result<(), CodecError> {
        if self.ht_block_coding != HtBlockCoding::HtOnly && !self.high_throughput {
            return Err(CodecError::InvalidData(
                "HT block selection requires high_throughput".into(),
            ));
        }
        if let Some(kernel) = &self.spatial_kernel {
            kernel.validate(self.quantization.is_lossy(), self.wavelet_parameter_format)?;
        }
        for transform in
            std::iter::once(&self.part2_transform).chain(self.part2_tile_transforms.values())
        {
            if let ComponentTransform::MultilevelWavelet { levels, .. }
            | ComponentTransform::CustomWavelet { levels, .. } = transform
            {
                if !(1..=32).contains(levels) {
                    return Err(CodecError::InvalidData(
                        "component wavelet levels must be in 1..=32".into(),
                    ));
                }
            }
            if let ComponentTransform::CustomWavelet { kernel, .. } = transform {
                kernel.validate(self.quantization.is_lossy(), self.wavelet_parameter_format)?;
            }
        }
        if self.high_throughput {
            let allowed = match self.ht_block_coding {
                HtBlockCoding::HtOnly => 8,
                HtBlockCoding::Mixed => 0x3a,
                HtBlockCoding::Part1Components(_) => 0x3f,
            };
            if !cfg!(feature = "htj2k") || self.code_block_style.bits() & !allowed != 0 {
                return Err(CodecError::Unsupported(
                    "HTJ2K requires the htj2k feature and compatible code-block flags".into(),
                ));
            }
        }
        if !(1..=38).contains(&self.precision) {
            return Err(CodecError::InvalidData(
                "sample precision must be 1 through 38 bits".into(),
            ));
        }
        if self
            .regions_of_interest
            .iter()
            .any(|r| r.x.is_empty() || r.y.is_empty())
        {
            return Err(CodecError::InvalidData("empty region of interest".into()));
        }
        let max_skip = if !self.regions_of_interest.is_empty() {
            73
        } else if self.precision > 16 {
            36
        } else {
            30
        };
        if self
            .preview_layers
            .iter()
            .any(|n| !(1..=max_skip).contains(n))
            || self.preview_layers.windows(2).any(|p| p[0] <= p[1])
        {
            return Err(CodecError::InvalidData(format!(
                "preview layer truncations must decrease strictly within 1..={max_skip}"
            )));
        }
        if self.progression_changes.len() > (u16::MAX as usize - 2) / 7 {
            return Err(CodecError::InvalidData(
                "too many progression changes".into(),
            ));
        }
        for change in &self.progression_changes {
            change.validate()?;
            if usize::from(change.layer_end) > self.preview_layers.len() + 1 {
                return Err(CodecError::InvalidData(
                    "progression extends past the final quality layer".into(),
                ));
            }
        }
        let steps = match &self.quantization {
            Quantization::Reversible => &[][..],
            Quantization::ScalarDerived(step) => std::slice::from_ref(step),
            Quantization::ScalarExpounded(steps) => {
                let levels = self
                    .component_coding
                    .iter()
                    .flatten()
                    .map(|s| s.num_decomp_levels)
                    .fold(self.num_decomp_levels, u8::max);
                if steps.len() != 1 && steps.len() != 1 + 3 * usize::from(levels) {
                    return Err(CodecError::InvalidData(
                        "expected one quantization step or one per subband".into(),
                    ));
                }
                steps
            }
        };
        let max_exponent = if self.precision > 16 { 31 } else { 30 };
        if steps
            .iter()
            .any(|s| s.exponent > max_exponent || s.mantissa > 2047)
        {
            return Err(CodecError::InvalidData(
                "quantization step outside supported range".into(),
            ));
        }
        self.default_coding().validate()?;
        for style in self.component_coding.iter().flatten() {
            style.validate()?;
        }
        Ok(())
    }

    /// Copy the frame defaults for use as a starting point for an override.
    pub fn default_coding(&self) -> ComponentCoding {
        ComponentCoding {
            cb_width_exp: self.cb_width_exp,
            cb_height_exp: self.cb_height_exp,
            num_decomp_levels: self.num_decomp_levels,
            precinct_exponents: self.precinct_exponents.clone(),
        }
    }
}

impl ComponentCoding {
    fn validate(&self) -> Result<(), CodecError> {
        if !(2..=10).contains(&self.cb_width_exp) {
            return Err(CodecError::InvalidData(format!(
                "cb_width_exp {} out of range 2..=10 (T.800 Table A.18)",
                self.cb_width_exp
            )));
        }
        if !(2..=10).contains(&self.cb_height_exp) {
            return Err(CodecError::InvalidData(format!(
                "cb_height_exp {} out of range 2..=10 (T.800 Table A.18)",
                self.cb_height_exp
            )));
        }
        if self.cb_width_exp + self.cb_height_exp > 12 {
            return Err(CodecError::InvalidData(format!(
                "cb_width_exp + cb_height_exp = {} exceeds 12 (T.800 Table A.18)",
                self.cb_width_exp + self.cb_height_exp
            )));
        }
        if self.num_decomp_levels > 32 {
            return Err(CodecError::InvalidData(format!(
                "num_decomp_levels {} exceeds 32",
                self.num_decomp_levels
            )));
        }
        if !self.precinct_exponents.is_empty()
            && (self.precinct_exponents.len() != usize::from(self.num_decomp_levels) + 1
                || self
                    .precinct_exponents
                    .iter()
                    .enumerate()
                    .any(|(r, &(x, y))| x > 15 || y > 15 || (r > 0 && (x == 0 || y == 0))))
        {
            return Err(CodecError::InvalidData("expected one precinct exponent pair per resolution, 1..=15 (0 allowed at resolution zero)".into()));
        }
        Ok(())
    }
}

/// DICOM Transfer Syntax UID for JPEG 2000 Lossless.
pub const TRANSFER_SYNTAX_UID: &str = "1.2.840.10008.1.2.4.90";
