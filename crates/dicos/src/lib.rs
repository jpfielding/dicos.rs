//! DICOS core library -- DICOS file and image support.
//!
//! This crate provides the foundation for working with DICOS
//! (Digital Imaging and Communications for Security) files used
//! in security screening imaging.
//!
//! # Modules
//!
//! - [`tag`] -- Tag constants for standard DICOM/DICOS data elements
//! - [`vr`] -- Value Representation type definitions
//! - [`transfer`] -- Transfer Syntax UID constants and properties
//! - [`uid`] -- Standard SOP Class UID constants
//! - [`types`] -- Core types: Dataset, Element, Value, PixelData
//! - [`reader`] -- DICOS file parser
//! - [`writer`] -- DICOS file writer
//! - [`codec_registry`] -- Codec lookup by name or transfer syntax
//! - [`codec`] -- Codec trait definition
//! - [`deflate`] -- Raw DEFLATE frame compression and decompression
//! - [`img`] -- Grayscale and RGB pixel buffers
//! - [`error`] -- Error types
//!
//! # Feature flags
//!
//! - `rle`: Enable RLE PackBits codec
//! - `jpegls`: Enable JPEG-LS codec
//! - `jpegli`: Enable JPEG Lossless codec
//! - `icc`: ICC input profiles and sRGB rendering (Rust 1.87+)
//! - `jpeg-xl`: JPEG XL, including JPEG bitstream reconstruction (Rust 1.88+)
//! - `htj2k`: High-Throughput JPEG 2000 (Part 15)
//! - `jpeg2k`: Enable JPEG 2000 codec
//! - `color-jpeg`: JPEG Baseline encoding and decoding, plus lossless color JPEG decoding
//! - `jpeg-extended`: JPEG Extended, progressive, arithmetic and hierarchical JPEG (Rust 1.85)
//! - `jpeg-xl-encode`: JPEG XL VarDCT and JPEG Baseline recompression (Rust 1.94+)
//! - `all-codecs`: Enable all codec families except the optional `jpeg-xl-encode` extension (Rust 1.88+)

#![forbid(unsafe_code)]

#[cfg(feature = "color-jpeg")]
mod baseline;
mod charset;
mod coded;
mod equipment;
#[cfg(any(feature = "color-jpeg", feature = "jpeg-extended"))]
mod jpeg;
pub use coded::{CodeValue, CodedEntry};
mod blending;
pub mod codec;
pub mod codec_registry;
pub use blending::{BlendingLut, BlendingWeights, DataPath, FrameAssignment};
mod color;
mod compression;
mod derivation;
pub use compression::LossyCompressionStep;
mod concatenation;
mod padding;
pub use padding::PixelPadding;
mod palette;
#[cfg(feature = "color-jpeg")]
pub use baseline::{JpegBaselineColor, JpegBaselineOptions, JpegBaselineSampling};
pub use concatenation::Concatenation;
pub use palette::{
    AlphaLut, EnhancedPalettes, Palette, PaletteTransform, RgbLut, SupplementalPalette,
};
mod attributes;
mod collections;
pub mod deflate;
mod dimensions;
mod exposure;
mod multienergy;
pub use exposure::{CtExposure, XRayExposure};
pub use multienergy::{CtPath, MultiEnergyCt};
mod frame_timing;
mod stack;
pub use dimensions::{DimensionIndex, FrameDimension};
pub use frame_timing::FrameTiming;
pub use stack::StackPosition;
pub mod error;
mod float;
mod geometry;
pub use geometry::{FrameGeometry, GeometrySpace, PixelSpacing, SpacingCalibration};
mod gray;
mod icon;
mod jpeg2k_header;
#[cfg(feature = "jpeg2k")]
mod jpeg2k_mc;
mod jpeg_header;
pub mod jpeg_markers;
#[cfg(any(feature = "jpeg-extended", feature = "color-jpeg"))]
mod jpeg_quality;
mod jpip;
mod jxl_header;
mod rle_header;
#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
pub use jpeg2k::{JpipEnd, JpipStream};
#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
pub use jpip::{JpipSession, JpipWindow};
mod modality;
mod real_world;
pub use real_world::{RealWorldMapping, RealWorldTransform};
mod presentation;
mod private;
pub use modality::{ModalityLut, ModalityTransform, Rescale};
pub use presentation::PresentationTransform;
#[cfg(feature = "htj2k")]
mod ht;
#[cfg(feature = "icc")]
mod icc;
#[cfg(feature = "icc")]
pub use icc::RgbColorSpace;
pub mod img;
#[cfg(feature = "jpeg-extended")]
pub mod jpeg_extended;
#[cfg(feature = "jpeg-xl")]
mod jxl;
#[cfg(all(feature = "jpeg-xl-encode", feature = "jpeg-xl-compression"))]
pub use jxl::recompress_jpeg_to_jpeg_xl_with_effort;
#[cfg(feature = "jpeg-xl-reference")]
pub use jxl::{
    decode_jpeg_xl_extra_channel, decode_jpeg_xl_extra_channel_into, decode_jpeg_xl_frame,
    decode_jpeg_xl_frames, decode_jpeg_xl_frames_with_selected_extra_channels,
    decode_jpeg_xl_preview, decode_jpeg_xl_rgba, decode_jpeg_xl_rgba_into, JpegXlBasicInfo,
    JpegXlFrame, JpegXlFrameIndex, JpegXlProgressiveDecoder,
};
#[cfg(feature = "jpeg-xl-encode")]
pub use jxl::{
    decode_jpeg_xl_gain_map, encode_jpeg_xl_cmyk, encode_jpeg_xl_cmyk_with_convention,
    encode_jpeg_xl_near_lossless, encode_jpeg_xl_with_upsampling, recompress_jpeg_to_jpeg_xl,
    transcode_jpeg_to_jpeg_xl, JpegXlCodingTransform, JpegXlColorEncoding, JpegXlDecodingSpeed,
    JpegXlGainMap, JpegXlGainMapFloats, JpegXlGainMapMetadata, JpegXlGainMapPixels, JpegXlGrain,
    JpegXlGroupOrder, JpegXlInkConvention, JpegXlLossyModular, JpegXlOrientation, JpegXlPerceptual,
    JpegXlQualityMetric, JpegXlSpeed,
};
/// Native JPEG XL color declarations for Modular images and gain maps.
#[cfg(feature = "jpeg-xl")]
pub mod jpeg_xl_color {
    pub use jxl_color::{
        ColourEncoding, ColourSpace, Customxy, EnumColourEncoding, Primaries, RenderingIntent,
        TransferFunction, WhitePoint,
    };
}

#[cfg(feature = "jpeg-xl")]
pub use jxl::{
    encode_jpeg_xl_gray, encode_jpeg_xl_gray_alpha, encode_jpeg_xl_planar,
    encode_jpeg_xl_planar_f16, encode_jpeg_xl_planar_f32, encode_jpeg_xl_planar_float_bits,
    encode_jpeg_xl_planar_with_icc, encode_jpeg_xl_planar_with_metadata, encode_jpeg_xl_rgb,
    encode_jpeg_xl_rgba, encode_jpeg_xl_strided, jpeg_xl_boxes, jpeg_xl_gain_map,
    reconstruct_jpeg_from_jpeg_xl, with_jpeg_xl_boxes, with_jpeg_xl_codestream_box,
    with_jpeg_xl_gain_map, with_jpeg_xl_metadata, with_jpeg_xl_parts, JpegXlAlphaMode,
    JpegXlAlternateColor, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlBox, JpegXlDecoder,
    JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlFrameInfo, JpegXlGainMapBundle,
    JpegXlHdrType, JpegXlLayer, JpegXlModularOptions, JpegXlReferences, JpegXlRegion,
    JpegXlToneMapping,
};
#[cfg(feature = "jpeg-xl-compression")]
pub use jxl::{with_jpeg_xl_compressed_boxes, with_jpeg_xl_compressed_metadata};
#[cfg(any(
    feature = "jpeg-xl",
    feature = "htj2k",
    feature = "color-jpeg",
    feature = "jpeg-extended",
    feature = "jpegls",
    feature = "jpeg2k"
))]
mod lossy;
mod native_frame;
mod overlay;
pub use overlay::{OverlayKind, OverlayPlane};
pub mod reader;
mod reference;
pub use reference::{CommonInstanceReference, SopReference};
mod cine;
mod frame_pointers;
pub use frame_pointers::FrameOfInterest;
mod extraction;
pub use extraction::{FrameExtraction, FrameSelection};
#[cfg(feature = "rle")]
mod rle;
pub mod tag;
mod temporal;
pub use temporal::{DicomDate, DicomDateTime, DicomTime, EquipmentCalibration};
pub mod transfer;
pub mod types;
pub mod uid;
mod voi;
pub use voi::{VoiTransform, WindowFunction};
pub mod vr;
pub mod writer;

// Re-export commonly used types at crate root for convenience.
pub use codec::Codec;
pub use color::BinaryColorLayout;
pub use error::{CodecError, DicosError};
pub use img::{GrayImage, RgbImage, RgbImage32, RgbImage64, YbrImage};
#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
pub use jpeg2k::{
    CodeBlockStyle as Jpeg2kCodeBlockStyle, ComponentCoding as Jpeg2kComponentCoding,
    ComponentTransform as Jpeg2kComponentTransform, HtBlockCoding, Jpeg2kOptions,
    PacketHeaders as Jpeg2kPacketHeaders, ProgressionChange, ProgressionOrder,
    Quantization as Jpeg2kQuantization, QuantizationStep as Jpeg2kQuantizationStep,
    RegionOfInterest as Jpeg2kRegionOfInterest, TileParts as Jpeg2kTileParts,
};
#[cfg(feature = "jpegli")]
pub use jpegli::{
    AdobeHeader as JpegLosslessAdobeHeader, ColorMarker as JpegLosslessColorMarker,
    Component as JpegLosslessComponent, DecodeOptions as JpegLosslessDecodeOptions,
    DecodedImage as JpegLosslessFrame, EncodeOptions as JpegLosslessEncodeOptions,
    HuffmanTables as JpegLosslessHuffmanTables, JfifHeader as JpegLosslessJfifHeader,
    Preview as JpegLosslessPreview, ScanSpec as JpegLosslessScanSpec,
};
#[cfg(feature = "jpegls")]
pub use jpegls::{
    ColorTransform as JpegLsColorTransform, EncodeOptions as JpegLsEncodeOptions,
    EntropyCoding as JpegLsEntropyCoding, InterleaveMode as JpegLsInterleaveMode,
    LiftingStep as JpegLsLiftingStep, LiftingTransform as JpegLsLiftingTransform,
    MappedImage as JpegLsFrame, MappingTable as JpegLsMappingTable, Plane as JpegLsPlane,
    PresetParameters as JpegLsPresetParameters, SampledImage as JpegLsSampledImage,
    ScanExtensions as JpegLsScanExtensions, ScanParameters as JpegLsScanParameters,
    ScanSpec as JpegLsScanSpec,
};
pub use reader::{
    parse, parse_dataset, parse_dataset_with_warnings_and_limit, parse_dicos,
    parse_dicos_with_limit, parse_with_limit, parse_with_warnings, parse_with_warnings_and_limit,
    ParseWarning,
};
pub use tag::Tag;
pub use types::{Dataset, Element, PixelData, Value};
pub use uid::DicosStorage;
pub use vr::Vr;
pub use writer::{write, write_dataset, write_dicos, write_fragmented, write_implicit_vr};
