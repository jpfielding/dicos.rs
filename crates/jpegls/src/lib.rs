//! JPEG-LS lossless and near-lossless codec (ITU-T T.87 and T.870).
//!
//! Implements the LOCO-I algorithm with context-based Golomb-Rice coding
//! and run-length mode for uniform regions.
//!
//! # Conformance scope
//!
//! T.87 images with 1 to 255 components through [`decode_image`] and `encode_image`,
//! with planar, line and sample interleave, precision `2..=16`, LSE ID=1
//! presets, DNL heights, run mode and near-lossless coding. Restart intervals count MCU rows.
//! Use [`decode_sampled_image`] and `encode_sampled_image` to retain native
//! plane sizes. [`decode_image`] repeats subsampled values to fill the frame.
//!
//! Use [`decode_mapped_image`] to retain mapping tables and indices.
//! `EncodeOptions::uses_extensions` reports whether the requested
//! coding tools select a T.870 Part 2 stream. These include arithmetic
//! coding, component lifting, visual quantization and mid-scan changes.
//! T.870 encoding and decoding require the default `part2` feature.
//! T.87 decoding works without default features. Image and mapping table
//! encoders require the default `encode` feature.
//!
//! # Profiles
//!
//! The default [`Profile::T87`] path is ITU-T T.87 conformant. The
//! [`Profile::LegacyGo`] path reproduces the frozen 1.0.0 / Go-compatible
//! bitstream (T.81-style `0xFF00` stuffing, no run mode, uncapped Golomb) for
//! reading and writing files produced by earlier releases.

#[cfg(feature = "part2")]
mod arithmetic;
#[cfg(feature = "part2")]
mod arithmetic_scan;
mod color;
mod lifting;
pub use color::ColorTransform;
pub use lifting::{LiftingStep, LiftingTransform};
pub mod error;

// Retains a few reader/writer helpers (write_byte/write_u16be/pending_marker/…)
// exercised only by unit tests or reserved for marker handling.
#[allow(dead_code)]
mod bitstream;
mod context;
pub use context::PresetParameters;
mod decode;
#[cfg(feature = "encode")]
mod encode;
// Frozen 1.0.0 coder. Retains verbatim helpers (write_byte/write_u16be/...)
// that the public path no longer calls; see legacy.rs. DO NOT MODIFY.
mod join;
#[allow(dead_code)]
mod legacy;
pub use mapping::{MappedImage, MappingTable};
mod mapping;
pub use join::{join_mapping_tables, split_mapping_tables};
#[cfg(feature = "encode")]
pub use mapping::{encode_mapping_tables, encode_mapping_tables_with_metadata};
mod packing;
mod predictor;
mod run_mode;
mod sampling;
mod scan;
mod spiff;
mod spiff_write;
pub use sampling::Plane;
pub use spiff::{read_spiff, visit_spiff_entries, Spiff, SpiffEntry, SpiffHeader};
pub use spiff_write::write_spiff;

pub use decode::{
    decode, decode_image, decode_image_with_metadata, decode_image_with_options, decode_indices,
    decode_indices_with_options, decode_into, decode_into_u8, decode_lossless,
    decode_lossless_image_with_options, decode_mapped_image, decode_mapped_image_with_options,
    decode_mapping_tables, decode_region_into, decode_region_into_u8, decode_sampled_image,
    decode_sampled_image_with_options, decode_standalone, decode_with_options, read_header,
    read_stream_info, visit_mapping_tables, visit_metadata, DecodeImageOptions, DecodedImage,
    ImageHeader, IndexedImage, Region, SampledImage, ScanInfo, StreamFormat, StreamInfo,
};
#[cfg(feature = "encode")]
pub use encode::{
    encode, encode_from, encode_from_u8, encode_image, encode_sampled_image, encode_with_options,
    PlanarEncoder,
};
pub use error::CodecError;

/// DICOM Transfer Syntax UID for JPEG-LS Lossless.
pub const TRANSFER_SYNTAX_UID: &str = "1.2.840.10008.1.2.4.80";

/// Bitstream profile selecting the entropy-coded scan format.
///
/// The two formats are not bridgeable by a single flag — single-bit stuffing
/// and the length-limited Golomb code differ from the legacy path — so the
/// choice is a whole-stream profile.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// ITU-T T.87 conformant (default).
    #[default]
    T87,
    /// Frozen 1.0.0 / Go-compatible bytes (lossless only).
    /// Decoding requires the default `legacy-decode` feature.
    LegacyGo,
}

/// T.87 scan order for multi-component images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum InterleaveMode {
    /// Separate entropy scan per plane.
    #[default]
    Planar = 0,
    /// One line per component, then advance to the next row.
    Line = 1,
    /// Code component samples in pixel order.
    Sample = 2,
}

/// A single T.87 scan in wire order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanSpec {
    /// Zero-based frame component indices in scan order.
    pub components: Vec<usize>,
    /// Planar for one component, line or sample for two through four.
    pub interleave_mode: InterleaveMode,
    /// Low bits discarded before coding (0..=15).
    pub point_transform: u8,
    /// NEAR in the transformed sample domain.
    pub near: u8,
}

impl ScanSpec {
    /// Worst-case absolute sample error before mapping, including discarded bits.
    pub fn max_error(&self) -> u16 {
        let scale = 1u32 << self.point_transform.min(15);
        ((scale * (u32::from(self.near) + 1) - 1).min(u32::from(u16::MAX))) as u16
    }
}

/// Coding parameters in force for one T.87 scan, independent of the scan's
/// component order and NEAR. Default values cancel earlier overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScanParameters {
    /// Preset coding parameters (LSE ID 1).
    pub presets: PresetParameters,
    /// MCU rows per restart interval (DRI). Zero disables restart markers.
    pub restart_interval_rows: u32,
}

/// JPEG-LS Part 2 error bounds taking effect at an MCU row (T.870 D.1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NearChange {
    /// Zero-based index within each scan.
    pub row: u32,
    /// Bound for regular samples, before visual quantization.
    pub near: u8,
    /// Independent bound for run mode.
    pub near_run: u8,
    /// Optional replacement presets and fourth gradient threshold.
    /// Zero for the fourth threshold emits LSE 1, otherwise LSE 12.
    pub presets: Option<(PresetParameters, u16)>,
}

/// JPEG-LS entropy coding method (T.870 Table G.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum EntropyCoding {
    /// T.87 baseline Golomb coding.
    #[default]
    Golomb = 0,
    /// T.870 Annex D Golomb code completion.
    ExtendedGolomb = 1,
    /// T.870 Annex A arithmetic coding.
    Arithmetic = 2,
}

/// T.870 settings specific to one scan. Row indices count MCU rows in that scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanExtensions {
    /// Enable T.870 extended prediction for this scan and all following scans.
    /// False leaves the current setting unchanged. Decoding marks only the
    /// first scan where prediction becomes active.
    pub start_extended_prediction: bool,
    /// Emit LSE 6 before SOS with the scan's NEAR and this run-mode bound.
    /// Arithmetic scans retain the marker but ignore the run-mode bound.
    pub initial_near_run: Option<u8>,
    /// Override the frame visual threshold (0–13). Use 13 to disable
    /// visual quantization and `None` to inherit the frame setting.
    pub visual_threshold: Option<u8>,
    /// Explicit fourth gradient threshold for arithmetic coding, or zero for the default.
    pub fourth_threshold: u16,
    /// Error tolerance changes in strictly increasing row order.
    pub near_changes: Vec<NearChange>,
    /// Nonempty, ordered, nonadjacent ranges for either Golomb method.
    pub fixed_length_rows: Vec<std::ops::Range<u32>>,
}

/// Options controlling [`encode_with_options`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg(feature = "encode")]
pub struct EncodeOptions {
    metadata: Vec<u8>,
    scan_metadata: Vec<Vec<u8>>,
    spiff: Option<(SpiffHeader, Vec<u8>)>,
    /// Insert a fill byte before EOI when needed for an even codestream length.
    pub even_destination_size: bool,
    /// Write the encoder name and crate version as a COM segment after SOI.
    pub include_version: bool,
    /// Emit explicit preset parameters above 12 bits for Java Advanced Imaging.
    pub jai_presets: bool,
    /// Unique wire identifiers in frame order. Empty assigns 1 through N.
    /// Scan component indices and mapping table positions remain zero-based.
    pub component_ids: Vec<u8>,
    /// One coding method per scan, or empty to use the frame-wide flags.
    /// Leave `arithmetic` and `extended_golomb` false when using this list.
    pub scan_coding: Vec<EntropyCoding>,
    /// One entry per scan, or empty to use the frame-wide settings.
    /// Leave frame-wide row ranges, NEAR changes and fourth threshold at
    /// their defaults when set. Visual thresholds can override the frame value.
    pub scan_extensions: Vec<ScanExtensions>,
    /// Use the T.870 Annex A arithmetic process.
    pub arithmetic: bool,
    /// Explicit T.870 fourth gradient threshold. Zero selects the default.
    pub fourth_threshold: u16,
    /// T.870 visual quantization threshold (0–13). Regular samples in
    /// contexts meeting the threshold may differ by NEAR + 1.
    pub visual_threshold: Option<u8>,
    /// JPEG-LS Part 2 prediction correction and error symbol packing (T.870 D.2).
    pub extended_prediction: bool,
    /// T.870 error tolerance changes in strictly increasing MCU row order.
    pub near_changes: Vec<NearChange>,
    /// JPEG-LS Part 2 Golomb code completion (T.870 D.3).
    pub extended_golomb: bool,
    /// JPEG-LS Part 2 fixed-length coding, in zero-based MCU rows of each scan.
    /// Ranges must be ordered, nonempty and nonadjacent. The Golomb encoder
    /// also uses a fixed-length row when a smaller MAXVAL puts the previous
    /// row outside the new predictor range and no restart clears it.
    pub fixed_length_rows: Vec<std::ops::Range<u32>>,
    /// Low bits discarded before coding (0..=15). T.87 only.
    pub point_transform: u8,
    /// Near-lossless error bound in the transformed domain. Bounded by
    /// `min(255, MAXVAL/2)`. Must be `0` for [`Profile::LegacyGo`].
    pub near: u8,
    /// Bitstream profile.
    pub profile: Profile,
    /// Explicit sample precision in bits (`2..=16`). `None` derives it from the
    /// data (at least 8). HP transforms round up to 8 or 16 bits.
    pub precision: Option<u8>,
    /// Wire layout for multi-component scans. The in-memory buffer stays planar.
    pub interleave_mode: InterleaveMode,
    /// Explicit T.87 scans, overriding `interleave_mode`, `near` and `point_transform` when nonempty.
    /// Every frame component must occur exactly once.
    pub scans: Vec<ScanSpec>,
    /// When nonempty, one entry per explicit or automatically generated scan,
    /// replacing both frame-wide `presets` and `restart_interval_rows`.
    pub scan_parameters: Vec<ScanParameters>,
    /// Reset the T.87 predictor and statistics every N MCU rows (groups of Vi lines for line interleave). Zero disables restarts.
    pub restart_interval_rows: u16,
    /// Emit an LSE ID 1 segment with these coding parameters.
    pub presets: Option<PresetParameters>,
    /// Write the height in a Define Number of Lines (DNL) segment after
    /// the first scan. Disabled by default. T.87 only.
    pub defer_height: bool,
    /// Write the width in an LSE ID 4 before the first scan and complete
    /// the height in a second LSE immediately after it (T.87 Table C.5).
    /// Mutually exclusive with [`Self::defer_height`].
    pub defer_height_lse: bool,
    /// One mapping table per component in frame order. None leaves a component
    /// unmapped. An empty vector disables mapping. Input samples are indices.
    /// Tables are sized at scan start. If lifting or later MAXVAL changes
    /// can exceed a table's range, near-lossless encoding buffers the frame
    /// to validate reconstructed indices before writing.
    /// Embedded IDs may be redefined between scans. Within one scan, all
    /// components selecting an ID must agree on its definition.
    pub mapping_tables: Vec<Option<MappingTable>>,
    /// Write each embedded definition immediately before the first scan
    /// that selects it. By default initial definitions precede all scans.
    /// Unselected extra tables stay in the header, external IDs stay external.
    pub mapping_tables_at_scan: bool,
    /// Emit selectors only, for tables supplied separately (T.87 C.3).
    pub external_mapping_tables: bool,
    /// Supply only these IDs externally and embed the remaining definitions.
    /// Leave empty when using `external_mapping_tables` for all IDs. Each
    /// listed ID must be selected and have one definition across all scans.
    pub external_mapping_table_ids: Vec<u8>,
    /// External selector IDs in frame order when table bytes are unavailable.
    /// Leave empty or use zero for components without an external override.
    /// Callers must ensure external tables cover the reconstructed indices.
    pub external_mapping_selectors: Vec<u8>,
    /// Additional embedded tables that no component selects. Their IDs must
    /// be distinct from every selected ID, including external selectors.
    pub extra_mapping_tables: Vec<MappingTable>,
    /// Optional APP8 extension. Disabled by default.
    pub color_transform: ColorTransform,
    /// JPEG-LS Part 2 Annex F component transform, applied before entropy coding.
    pub lifting_transform: Option<LiftingTransform>,
}

#[cfg(feature = "encode")]
impl EncodeOptions {
    /// Estimate output bytes for a full-resolution frame before encoding.
    ///
    /// Uses the CharLS allowance of 6.25% plus at least 1024 header bytes and 34 SPIFF
    /// bytes. Automatic precision assumes 16 bits. Adds configured metadata,
    /// SPIFF bytes and embedded table definitions, including continuation markers.
    /// This is a reservation hint, not a bound. Use a growable writer.
    pub fn estimated_destination_size(
        &self,
        width: u32,
        height: u32,
        components: u8,
    ) -> Result<usize, CodecError> {
        let area = image_area(width as usize, height as usize)?;
        let precision = self.precision.unwrap_or(16);
        if components == 0 || !(2..=16).contains(&precision) {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS component count or precision".into(),
            ));
        }
        let overflow =
            || CodecError::Unsupported("JPEG-LS destination exceeds addressable memory".into());
        let raw = area
            .checked_mul(usize::from(components) * usize::from(precision.div_ceil(8)))
            .ok_or_else(overflow)?;
        // SOI + EOI + fixed SOF fields, then three SOF bytes and up to
        // one ten-byte single-component SOS per plane.
        let headers = 1024.max(14 + 13 * usize::from(components));
        let mut size = raw
            .checked_add(raw / 16 + headers + 34)
            .and_then(|n| n.checked_add(self.metadata.len()))
            .and_then(|n| n.checked_add(self.spiff.as_ref().map_or(0, |(_, bytes)| bytes.len())))
            .ok_or_else(overflow)?;
        for markers in &self.scan_metadata {
            size = size.checked_add(markers.len()).ok_or_else(overflow)?;
        }
        let mut active = [const { None }; 256];
        let mut count = |table: &MappingTable| -> Result<(), CodecError> {
            let slot = &mut active[usize::from(table.id())];
            if slot.as_ref() != Some(table) {
                size = size.checked_add(table.encoded_len()).ok_or_else(overflow)?;
                *slot = Some(table.clone());
            }
            Ok(())
        };
        for table in &self.extra_mapping_tables {
            count(table)?;
        }
        if !self.external_mapping_tables {
            let mut select = |component: usize| -> Result<(), CodecError> {
                if let Some(Some(table)) = self.mapping_tables.get(component) {
                    if !self.external_mapping_table_ids.contains(&table.id()) {
                        count(table)?;
                    }
                }
                Ok(())
            };
            if self.scans.is_empty() {
                for component in 0..self.mapping_tables.len() {
                    select(component)?;
                }
            } else {
                for scan in &self.scans {
                    for &component in &scan.components {
                        select(component)?;
                    }
                }
            }
        }
        if size > isize::MAX as usize {
            return Err(overflow());
        }
        Ok(size)
    }

    /// Write a SPIFF 2.0 directory before each encoded image. Entry bytes are
    /// copied immediately. An invalid directory leaves the previous one intact.
    /// The image dimensions, component count and encoded precision must match
    /// the header. Even-length padding counts the entire SPIFF file.
    pub fn set_spiff(
        &mut self,
        header: SpiffHeader,
        entries: &[SpiffEntry<'_>],
    ) -> Result<(), CodecError> {
        header.validate(
            header.width,
            header.height,
            header.bits_per_sample,
            usize::from(header.component_count),
        )?;
        let mut prefix = Vec::new();
        spiff_write::write_prefix(&header, entries, &mut prefix)?;
        self.spiff = Some((header, prefix));
        Ok(())
    }

    /// Return to bare JPEG-LS output, keeping image metadata unchanged.
    pub fn clear_spiff(&mut self) {
        self.spiff = None;
    }

    /// Append a COM or APP segment to the frame header. The payload is copied
    /// immediately. Segments precede the optional version comment and count
    /// towards even destination size. Use the color transform and SPIFF APIs
    /// for reserved APP8 headers.
    pub fn add_metadata(&mut self, segment: MetadataSegment<'_>) -> Result<(), CodecError> {
        segment.append_to(&mut self.metadata)
    }

    /// Copy an APP or COM marker before a zero-based scan in transmission
    /// order. The encoder checks the final scan count before writing SOI.
    pub fn add_scan_metadata(
        &mut self,
        index: usize,
        segment: MetadataSegment<'_>,
    ) -> Result<(), CodecError> {
        if index >= 255 {
            return Err(CodecError::InvalidData(
                "JPEG-LS scan index exceeds component limit".into(),
            ));
        }
        let (header, bytes) = segment.encoder_parts()?;
        if self.scan_metadata.len() <= index {
            self.scan_metadata.resize_with(index + 1, Vec::new);
        }
        self.scan_metadata[index].extend_from_slice(&header);
        self.scan_metadata[index].extend_from_slice(bytes);
        Ok(())
    }

    /// Remove frame and scan metadata, preserving SPIFF and version settings.
    pub fn clear_metadata(&mut self) {
        self.metadata.clear();
        self.scan_metadata.clear();
    }

    /// Whether encoding requires a Part 2 (SOF57) frame.
    pub fn uses_extensions(&self) -> bool {
        self.arithmetic
            || self
                .scan_coding
                .iter()
                .any(|&coding| coding != EntropyCoding::Golomb)
            || self.scan_extensions.iter().any(|ext| {
                ext.start_extended_prediction
                    || ext.initial_near_run.is_some()
                    || ext.visual_threshold.is_some()
                    || ext.fourth_threshold != 0
                    || !ext.near_changes.is_empty()
                    || !ext.fixed_length_rows.is_empty()
            })
            || self.fourth_threshold != 0
            || !self.near_changes.is_empty()
            || self.visual_threshold.is_some()
            || self.extended_prediction
            || self.extended_golomb
            || !self.fixed_length_rows.is_empty()
            || self.lifting_transform.is_some()
    }

    /// Whether all effective scans preserve every sample bit.
    pub fn is_lossless(&self) -> bool {
        self.max_near() == 0
            && if self.scans.is_empty() {
                self.point_transform == 0
            } else {
                self.scans.iter().all(|s| s.point_transform == 0)
            }
    }

    pub(crate) fn scan_visual_threshold(&self, index: usize) -> Option<u8> {
        self.scan_extensions
            .get(index)
            .and_then(|ext| ext.visual_threshold)
            .or(self.visual_threshold)
    }

    /// Largest effective NEAR across all scans, excluding point transforms.
    pub fn max_near(&self) -> u8 {
        let count = self
            .scans
            .len()
            .max(self.scan_extensions.len())
            .max(self.scan_coding.len())
            .max(1);
        let mut bound = 0;
        for index in 0..count {
            let visual = u8::from(self.scan_visual_threshold(index).is_some_and(|t| t <= 12));
            let initial = self.scans.get(index).map_or(self.near, |s| s.near);
            bound = bound.max(initial.saturating_add(visual));
            let arithmetic = self
                .scan_coding
                .get(index)
                .map_or(self.arithmetic, |&c| c == EntropyCoding::Arithmetic);
            let changes = if let Some(ext) = self.scan_extensions.get(index) {
                if !arithmetic {
                    bound = bound.max(ext.initial_near_run.unwrap_or(0));
                }
                &ext.near_changes
            } else {
                &self.near_changes
            };
            for change in changes {
                bound = bound.max(change.near.saturating_add(visual));
                if !arithmetic {
                    bound = bound.max(change.near_run);
                }
            }
        }
        bound
    }
}

/// Options controlling [`decode_with_options`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeOptions {
    /// Bitstream profile to decode with.
    pub profile: Profile,
}

/// Keep the sample plane and the two i32 predictor rows per scan component
/// individually within 512 MiB, even with 32-bit LSE dimensions.
fn image_area(width: usize, height: usize) -> Result<usize, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidData(
            "missing or zero JPEG-LS dimensions".into(),
        ));
    }
    let area = width.checked_mul(height).filter(|&n| n <= 1 << 28).ok_or(
        CodecError::InvalidParameter {
            name: "width*height",
            value: (width as i64).saturating_mul(height as i64),
            allowed: "product <= 268435456 pixels (1<<28)",
        },
    )?;
    if width + 2 > 1 << 26 {
        return Err(CodecError::InvalidData(
            "JPEG-LS predictor rows exceed memory limit".into(),
        ));
    }
    Ok(area)
}

/// Borrowed JPEG-LS marker payload, excluding marker code and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetadataSegment<'a> {
    /// COM bytes, with no assumed encoding or terminator.
    Comment(&'a [u8]),
    /// APP0 through APP15. APP8 "mrfx" controls color decoding.
    Application(u8, &'a [u8]),
}

/// Insert metadata after SOI without recompressing the image. Existing markers
/// are retained. For SPIFF, insert after the embedded SOI so the directory
/// stays intact. Only the SOI, SPIFF framing and new segments are validated.
/// Avoid duplicating transform markers already emitted by the encoder.
pub fn write_with_metadata(
    encoded: &[u8],
    segments: &[MetadataSegment<'_>],
    out: &mut dyn std::io::Write,
) -> Result<(), CodecError> {
    if !encoded.starts_with(&[0xff, 0xd8]) {
        return Err(CodecError::InvalidData("missing JPEG-LS SOI".into()));
    }
    let offset = spiff::inspect(encoded)?.map_or(0, |(_, image)| encoded.len() - image.len());
    let (prefix, body) = encoded.split_at(offset + 2);
    // Reject invalid metadata before writing any of the frame.
    for &segment in segments {
        segment.parts()?;
    }
    out.write_all(prefix)?;
    for &segment in segments {
        let (header, bytes) = segment.parts()?;
        out.write_all(&header)?;
        out.write_all(bytes)?;
    }
    out.write_all(body)?;
    Ok(())
}

impl<'a> MetadataSegment<'a> {
    #[cfg(feature = "encode")]
    fn append_to(self, output: &mut Vec<u8>) -> Result<(), CodecError> {
        let (header, bytes) = self.encoder_parts()?;
        output.extend_from_slice(&header);
        output.extend_from_slice(bytes);
        Ok(())
    }

    #[cfg(feature = "encode")]
    fn encoder_parts(self) -> Result<([u8; 4], &'a [u8]), CodecError> {
        if let MetadataSegment::Application(8, data) = self {
            if data.starts_with(b"mrfx") || data.starts_with(b"SPIFF\0") {
                return Err(CodecError::InvalidData(
                    "reserved JPEG-LS APP8 header".into(),
                ));
            }
        }
        self.parts()
    }

    fn parts(self) -> Result<([u8; 4], &'a [u8]), CodecError> {
        let (code, bytes) = match self {
            MetadataSegment::Comment(bytes) => (0xfe, bytes),
            MetadataSegment::Application(id @ 0..=15, bytes) => (0xe0 + id, bytes),
            MetadataSegment::Application(id, _) => {
                return Err(CodecError::InvalidParameter {
                    name: "application id",
                    value: id.into(),
                    allowed: "0..=15",
                })
            }
        };
        let length = u16::try_from(bytes.len())
            .ok()
            .and_then(|n| n.checked_add(2))
            .ok_or(CodecError::InvalidParameter {
                name: "metadata length",
                value: bytes.len() as i64,
                allowed: "0..=65533",
            })?;
        let [hi, lo] = length.to_be_bytes();
        Ok(([0xff, code, hi, lo], bytes))
    }
}
