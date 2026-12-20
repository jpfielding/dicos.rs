//! JPEG-LS decoder.
//!
//! Handles SOF55 baseline and SOF57 extended scans over one or more
//! component planes. [`Profile::LegacyGo`] preserves the grayscale
//! bitstream used by the original Go implementation.

use crate::bitstream::BitReader;
use crate::context::ContextModel;
use crate::error::CodecError;
use crate::scan::Scan;
use crate::{DecodeOptions, InterleaveMode, PresetParameters, Profile, ScanParameters, ScanSpec};

#[cfg(feature = "legacy-decode")]
use crate::legacy;
mod format;
mod window;
pub(crate) use window::ScanOutput;
type TableDefinition = (std::ops::Range<usize>, crate::MappingTable);
pub use format::{read_stream_info, visit_mapping_tables, ScanInfo, StreamFormat, StreamInfo};

// ---------------------------------------------------------------------------
// JPEG-LS markers
// ---------------------------------------------------------------------------

const MARKER_SOI: u16 = 0xFFD8;
const MARKER_EOI: u16 = 0xFFD9;
const MARKER_SOS: u16 = 0xFFDA;
const MARKER_SOF55: u16 = 0xFFF7;
const MARKER_LSE: u16 = 0xFFF8;
const MARKER_DNL: u16 = 0xffdc;
const MARKER_DRI: u16 = 0xFFDD;

// ---------------------------------------------------------------------------
// Frame / scan headers + LSE presets
// ---------------------------------------------------------------------------

struct FrameHeader {
    precision: u32,
    height: usize,
    width: usize,
    /// Number of components (Nf), 1 through 255.
    components: usize,
    component_ids: Vec<u8>,
    sampling: Vec<(u8, u8)>,
}

struct ScanHeader {
    point_transform: u8,
    selectors: Vec<u8>,
    ids: Vec<u8>,
    ilv: InterleaveMode,
    near: i32,
    initial_near_run: Option<u8>,
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

fn metadata_segment(marker: u16, bytes: &[u8]) -> Option<crate::MetadataSegment<'_>> {
    match marker {
        0xfffe => Some(crate::MetadataSegment::Comment(bytes)),
        0xffe0..=0xffef => Some(crate::MetadataSegment::Application(
            (marker - 0xffe0) as u8,
            bytes,
        )),
        _ => None,
    }
}

/// Visit borrowed APP and COM payloads in wire order through the first EOI.
/// The callback receives the number of preceding scans, zero for the image
/// header and table-only streams. SPIFF APP8 segments include directory tags
/// and the embedded SOI. Use [crate::visit_spiff_entries] for parsed entries.
///
/// No pixels are decoded. This checks marker framing, not image validity or
/// SPIFF structure. A callback error stops the walk immediately. A malformed
/// later marker can return an error after earlier callbacks succeeded.
pub fn visit_metadata<'a>(
    data: &'a [u8],
    mut visit: impl FnMut(usize, crate::MetadataSegment<'a>) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    let mut reader = Decoder::new(data);
    reader.expect_marker(MARKER_SOI)?;
    let mut scans = 0;
    loop {
        let marker = reader.read_marker_code()?;
        match marker {
            MARKER_EOI => return Ok(()),
            MARKER_SOF55 | 0xfff9 => reader.extended = marker == 0xfff9,
            MARKER_SOS | MARKER_LSE | MARKER_DRI | MARKER_DNL | 0xffe0..=0xffef | 0xfffe => {}
            _ => {
                return Err(CodecError::InvalidData(format!(
                    "unexpected JPEG-LS marker 0x{marker:04X}"
                )))
            }
        }
        let length = reader.payload_len()?;
        let start = reader.pos;
        reader.skip(length)?;
        if let Some(segment) = metadata_segment(marker, &data[start..reader.pos]) {
            visit(scans, segment)?;
        }
        if marker == MARKER_SOS {
            reader.scan_end()?;
            scans += 1;
        }
    }
}

/// Frame geometry and coding settings through the first SOS marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageHeader<'a> {
    pub width: u32,
    pub height: u32,
    pub bits_per_sample: u8,
    /// Wire identifiers in frame order.
    pub component_ids: Vec<u8>,
    /// Native component geometry in frame order.
    pub planes: Vec<crate::Plane>,
    pub color_transform: crate::ColorTransform,
    pub first_scan: ScanSpec,
    pub parameters: ScanParameters,
    pub coding: crate::EntropyCoding,
    /// Mapping selectors in first-scan order. Zero denotes no mapping.
    pub mapping_selectors: Vec<u8>,
    /// APP and COM payloads preceding the first scan.
    pub metadata: Vec<crate::MetadataSegment<'a>>,
}

/// Inspect a JPEG-LS frame without allocating pixel buffers or decoding entropy.
/// A header through the first SOS suffices unless DNL supplies the height.
/// Mapping selectors may refer to external tables. Later scans, mapped
/// sample values and end-of-image framing are not validated.
pub fn read_header(data: &[u8]) -> Result<ImageHeader<'_>, CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.metadata = Some(Vec::new());
    decoder.mappings = Some(MappingState::default());
    let (frame, presets, scan) = decoder.read_headers()?;
    presets.validate(frame.precision, scan.near)?;
    decoder
        .transform
        .validate(frame.components, frame.precision, scan.near, scan.ilv as u8)?;
    let planes = crate::sampling::layout(
        frame.width,
        frame.height,
        &frame.sampling,
        decoder.transform,
    )?;
    let first_scan = scan.spec(&frame)?;
    first_scan.planes(&planes, &mut vec![false; frame.components])?;
    Ok(ImageHeader {
        width: frame.width as u32,
        height: frame.height as u32,
        bits_per_sample: frame.precision as u8,
        component_ids: frame.component_ids,
        planes,
        color_transform: decoder.transform,
        first_scan,
        parameters: ScanParameters {
            presets,
            restart_interval_rows: decoder.restart_rows as u32,
        },
        coding: decoder.coding.unwrap_or_default(),
        mapping_selectors: scan.selectors,
        metadata: decoder.metadata.unwrap_or_default(),
    })
}

impl ScanHeader {
    fn spec(&self, frame: &FrameHeader) -> Result<ScanSpec, CodecError> {
        let mut spec = ScanSpec {
            point_transform: self.point_transform,
            components: Vec::with_capacity(self.ids.len()),
            interleave_mode: self.ilv,
            near: self.near as u8,
        };
        for &id in &self.ids {
            let index = frame
                .component_ids
                .iter()
                .position(|&v| v == id)
                .ok_or_else(|| CodecError::InvalidData("unknown SOS component selector".into()))?;
            spec.components.push(index);
        }
        Ok(spec)
    }

    fn restore(&self, samples: &mut [u16], precision: u32) -> Result<(), CodecError> {
        let pt = self.point_transform;
        if pt == 0 {
            return Ok(());
        }
        // NEAR applies to the shifted samples. At the upper endpoint a
        // reconstruction can overshoot the largest possible shifted input.
        let max = (1u32 << precision) - 1;
        for sample in samples {
            if u32::from(*sample) > (max >> pt) + self.near as u32 {
                return Err(CodecError::InvalidData(
                    "point transform exceeds frame precision".into(),
                ));
            }
            *sample = (u32::from(*sample) << pt).min(max) as u16;
        }
        Ok(())
    }
}

/// Decode a grayscale T.87 stream only if it preserves every bit.
pub fn decode_lossless(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.require_lossless = true;
    decoder.decode(Some(width), Some(height), Profile::T87)
}

/// Decode a JPEG-LS compressed bitstream into a 16-bit grayscale pixel buffer.
///
/// `width` and `height` are the *expected* image dimensions, cross-checked
/// against the resolved frame dimensions. Uses [`DecodeOptions::default`] ([`Profile::T87`]).
///
/// Returns `(pixels, width, height)` where pixels is a row-major `Vec<u16>`.
pub fn decode(data: &[u8], width: u32, height: u32) -> Result<(Vec<u16>, u32, u32), CodecError> {
    decode_with_options(data, width, height, &DecodeOptions::default())
}

/// Decode a JPEG-LS bitstream with explicit [`DecodeOptions`].
pub fn decode_with_options(
    data: &[u8],
    width: u32,
    height: u32,
    opts: &DecodeOptions,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let mut dec = Decoder::new(data);
    dec.decode(Some(width), Some(height), opts.profile)
}

/// Decode standalone grayscale JPEG-LS, inferring each zero dimension from
/// the frame, including LSE and DNL markers. When inferring dimensions,
/// apply the default [`DecodeImageOptions`] output limit before allocation.
pub fn decode_standalone(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    Decoder::new(data).decode(
        (width != 0).then_some(width),
        (height != 0).then_some(height),
        Profile::T87,
    )
}

/// A decoded JPEG-LS image with the frame metadata a DICOM caller needs.
///
/// Full-resolution samples, always returned in component-planar order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    /// Samples in component-planar order — all of component 0, then component
    /// 1, … (`RRR…GGG…BBB…`). Length `width * height * components`.
    pub samples: Vec<u16>,
    /// Image width in pixels (from the codestream).
    pub width: u32,
    /// Image height in pixels (from the codestream).
    pub height: u32,
    /// Sample precision in bits (2..=16).
    pub bits_per_sample: u8,
    /// Component count (1 through 255).
    pub components: u8,
    /// First scan layout, 0 planar, 1 line or 2 sample. For exact scan
    /// boundaries and component order see [`SampledImage::scans`].
    pub interleave_mode: u8,
    /// Maximum coded NEAR. Point transforms can discard bits even at zero NEAR.
    pub near: u8,
}

/// Original component planes without resampling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampledImage {
    /// Original wire identifiers in frame component order.
    pub component_ids: Vec<u8>,
    /// APP8 HP transform already reversed in the returned samples.
    pub color_transform: crate::ColorTransform,
    /// Annex F transform already reversed in the returned samples.
    pub lifting_transform: Option<crate::LiftingTransform>,
    /// Stored samples concatenated in frame component order.
    pub samples: Vec<u16>,
    /// Component offsets, dimensions and sampling factors.
    pub planes: Vec<crate::Plane>,
    /// Reference image width.
    pub width: u32,
    /// Reference image height.
    pub height: u32,
    /// Sample precision.
    pub bits_per_sample: u8,
    /// First scan interleave mode (0 planar, 1 line, 2 sample).
    pub interleave_mode: u8,
    /// Scan configurations in codestream order.
    pub scans: Vec<ScanSpec>,
    /// Presets and restart intervals in the same order as [`Self::scans`].
    pub scan_parameters: Vec<ScanParameters>,
    /// Effective entropy coding method for each scan in wire order.
    pub scan_coding: Vec<crate::EntropyCoding>,
    /// Active thresholds and in-scan T.870 markers in scan order. Includes
    /// fixed-length rows automatically inserted after MAXVAL reductions.
    pub scan_extensions: Vec<crate::ScanExtensions>,
    /// Maximum coded NEAR, excluding discarded low bits.
    pub near: u8,
}

/// Decode to a full-resolution caller buffer in frame component order.
///
/// `stride` counts `u16` samples between row starts. For `Planar`, planes
/// begin `stride * height` samples apart. For `Line`, each row contains
/// consecutive component rows. For `Sample`, each pixel contains consecutive
/// components. Output order is independent of the encoded scan layout.
///
/// Padding, including after the final row, is never written. Trailing padding
/// may be omitted. Native planes are decoded into temporary storage under
/// the default expanded sample budget, then expanded directly into the destination.
/// On error the destination is unchanged.
pub fn decode_into(
    data: &[u8],
    output: &mut [u16],
    stride: usize,
    layout: InterleaveMode,
) -> Result<(), CodecError> {
    DecodeImageOptions::default().decode_into(data, None, output, stride, layout)
}

/// Like [decode_into] for streams of at most eight bits. Stride counts
/// bytes. Samples retain their scale and padding remains untouched.
pub fn decode_into_u8(
    data: &[u8],
    output: &mut [u8],
    stride: usize,
    layout: InterleaveMode,
) -> Result<(), CodecError> {
    DecodeImageOptions::default().decode_into_u8(data, None, output, stride, layout)
}

/// Nonempty rectangle in the full-resolution frame grid, measured from
/// the top-left pixel at (0, 0). The entire rectangle must be in bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Decode a rectangle using [decode_into] layout and padding rules, with
/// the rectangle's width and height determining the output geometry.
/// Decode and validate every scan, retaining only native samples needed
/// for this rectangle under the 64 MiB sample limit. Predictor rows span
/// the full scan width. Lifted components share the bounding rectangle
/// of their native crops.
pub fn decode_region_into(
    data: &[u8],
    region: Region,
    output: &mut [u16],
    stride: usize,
    layout: InterleaveMode,
) -> Result<(), CodecError> {
    DecodeImageOptions::default().decode_into(data, Some(region), output, stride, layout)
}

/// Like [decode_region_into] for streams of at most eight bits. The
/// stride counts bytes and samples retain their original scale.
pub fn decode_region_into_u8(
    data: &[u8],
    region: Region,
    output: &mut [u8],
    stride: usize,
    layout: InterleaveMode,
) -> Result<(), CodecError> {
    DecodeImageOptions::default().decode_into_u8(data, Some(region), output, stride, layout)
}

impl DecodeImageOptions {
    /// Decode tightly packed scans in codestream order, as in CharLS 3.
    /// Equal-size components are packed together per pixel. Line scans with
    /// unequal planes instead store native rows in scan component order,
    /// repeating each component’s vertical sampling count of rows per MCU
    /// and omitting final padding. Samples occupy one byte through 8 bits and two
    /// native-endian bytes above 8 bits. Returns the number of bytes written.
    /// Errors leave the output untouched.
    pub fn decode_scan_order_into(
        &self,
        data: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CodecError> {
        let image = decode_sampled_image_with_options(data, self)?;
        let bytes = usize::from(image.bits_per_sample.div_ceil(8));
        let required = image.samples.len() * bytes;
        if output.len() < required {
            return Err(CodecError::InvalidData(
                "short JPEG-LS scan destination".into(),
            ));
        }
        let mut pos = 0;
        let mut write = |value: u16| {
            if bytes == 1 {
                output[pos] = value as u8;
            } else {
                output[pos..pos + 2].copy_from_slice(&value.to_ne_bytes());
            }
            pos += bytes;
        };
        for scan in &image.scans {
            let first = image.planes[scan.components[0]];
            if scan.components.iter().any(|&i| {
                let p = image.planes[i];
                (p.width, p.height) != (first.width, first.height)
            }) {
                // Only line interleave permits unequal planes (T.87 B.4).
                for mcu in 0..first.height.div_ceil(usize::from(first.sampling.1)) {
                    for &component in &scan.components {
                        let p = image.planes[component];
                        let count = usize::from(p.sampling.1) * p.width;
                        let start = p.offset + mcu * count;
                        for &value in &image.samples[start..(start + count).min(p.end())] {
                            write(value);
                        }
                    }
                }
            } else {
                for pixel in 0..first.width * first.height {
                    for &component in &scan.components {
                        write(image.samples[image.planes[component].offset + pixel]);
                    }
                }
            }
        }
        Ok(pos)
    }

    /// Decode a full frame or a rectangle with [decode_into] layout rules.
    /// The byte limit counts expanded samples for a full frame and retained
    /// native samples for a rectangle, at two bytes each. Errors leave the
    /// destination unchanged.
    pub fn decode_into(
        &self,
        data: &[u8],
        region: Option<Region>,
        output: &mut [u16],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        self.decode_strided(Decoder::new(data), region, output, stride, layout, |v| v)
    }

    /// Like [Self::decode_into] for up to eight bits. The temporary sample
    /// buffer still uses two bytes per sample.
    pub fn decode_into_u8(
        &self,
        data: &[u8],
        region: Option<Region>,
        output: &mut [u8],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        self.decode_strided(Decoder::new(data), region, output, stride, layout, |v| {
            v as u8
        })
    }

    /// Like [Self::decode_into], rejecting nonzero NEAR or point transforms
    /// in any scan, even outside the selected rectangle.
    pub fn decode_lossless_into(
        &self,
        data: &[u8],
        region: Option<Region>,
        output: &mut [u16],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        let mut decoder = Decoder::new(data);
        decoder.require_lossless = true;
        self.decode_strided(decoder, region, output, stride, layout, |v| v)
    }

    /// Like [Self::decode_lossless_into] for up to eight bits.
    pub fn decode_lossless_into_u8(
        &self,
        data: &[u8],
        region: Option<Region>,
        output: &mut [u8],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        let mut decoder = Decoder::new(data);
        decoder.require_lossless = true;
        self.decode_strided(decoder, region, output, stride, layout, |v| v as u8)
    }

    fn decode_strided<T>(
        &self,
        mut decoder: Decoder<'_>,
        region: Option<Region>,
        output: &mut [T],
        stride: usize,
        layout: InterleaveMode,
        convert: impl Fn(u16) -> T,
    ) -> Result<(), CodecError> {
        let max_bits = (size_of::<T>() * 8) as u32;
        let (frame, presets, scan) = decoder.read_headers()?;
        if frame.precision > max_bits {
            return Err(CodecError::InvalidData(
                "JPEG-LS precision exceeds destination word".into(),
            ));
        }
        let n = frame.components;
        let (left, top, w, h) = match region {
            None => (0, 0, frame.width, frame.height),
            Some(r) => {
                r.validate(frame.width, frame.height)?;
                (
                    r.x as usize,
                    r.y as usize,
                    r.width as usize,
                    r.height as usize,
                )
            }
        };
        layout.validate_stride(w, h, n, stride, output.len())?;
        let mut windows = Vec::new();
        let image = decoder.decode_frame_planes(
            frame,
            presets,
            scan,
            self,
            region.is_none(),
            region.map(|r| (r, &mut windows)),
        )?;
        let (mx, my) = image.planes.iter().fold((1, 1), |(x, y), p| {
            (x.max(p.sampling.0), y.max(p.sampling.1))
        });
        for (c, p) in image.planes.iter().enumerate() {
            let (sx, sy) = p.sampling;
            let (x0, y0) = windows.get(c).map_or((0, 0), |w| (w.left, w.top));
            for y in 0..h {
                let src = p.offset + ((top + y) * usize::from(sy) / usize::from(my) - y0) * p.width;
                let (start, step) = layout.row(w, h, n, stride, c, y);
                let row = &image.samples[src..src + p.width];
                if step == 1 && sx == mx {
                    for (dest, &value) in output[start..start + w].iter_mut().zip(&row[left - x0..])
                    {
                        *dest = convert(value);
                    }
                } else {
                    for x in 0..w {
                        output[start + x * step] =
                            convert(row[(left + x) * usize::from(sx) / usize::from(mx) - x0]);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Decode native planes with the default 64 MiB sample buffer limit.
pub fn decode_sampled_image(data: &[u8]) -> Result<SampledImage, CodecError> {
    decode_sampled_image_with_options(data, &DecodeImageOptions::default())
}

/// Decode native planes with an explicit sample buffer limit.
pub fn decode_sampled_image_with_options(
    data: &[u8],
    opts: &DecodeImageOptions,
) -> Result<SampledImage, CodecError> {
    Decoder::new(data).decode_planes(opts, false)
}

/// Decode a JPEG-LS bitstream, reading the geometry from the codestream.
///
/// Unlike [`decode`], this takes no expected dimensions and returns the full
/// frame metadata in [`DecodedImage`], including multi-component frames. T.87 conformant path only (no `LegacyGo`).
/// Subsampled planes are expanded by repeating samples on the reference grid.
/// Use [`decode_sampled_image`] to retain native component dimensions.
/// The output sample buffer is limited to 64 MiB; use
/// [`decode_image_with_options`] to select a different budget.
pub fn decode_image(data: &[u8]) -> Result<DecodedImage, CodecError> {
    decode_image_with_options(data, &DecodeImageOptions::default())
}

/// Decode and borrow APPn and COM payloads in stream order, including
/// recognized APP8 color transforms. The sample limit excludes metadata.
pub fn decode_image_with_metadata<'a>(
    data: &'a [u8],
    opts: &DecodeImageOptions,
) -> Result<(DecodedImage, Vec<crate::MetadataSegment<'a>>), CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.metadata = Some(Vec::new());
    let image = expand_image(decoder.decode_planes(opts, true)?)?;
    Ok((image, decoder.metadata.unwrap_or_default()))
}

/// Limits for decoding images whose geometry comes from the stream.
/// The limit counts decoded samples at two bytes each. Region reads count
/// only retained native samples. It excludes input bytes, scan metadata and working buffers.
#[derive(Debug, Clone, Copy)]
pub struct DecodeImageOptions {
    /// Maximum decoded sample-buffer size in bytes. Default: 64 MiB.
    pub max_decoded_bytes: usize,
}

impl Default for DecodeImageOptions {
    fn default() -> Self {
        Self {
            max_decoded_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Decode with a caller-supplied output allocation limit, checked before allocation.
pub fn decode_image_with_options(
    data: &[u8],
    opts: &DecodeImageOptions,
) -> Result<DecodedImage, CodecError> {
    expand_image(Decoder::new(data).decode_planes(opts, true)?)
}

/// Decode a full-resolution image, rejecting nonzero NEAR or point transforms in any scan.
pub fn decode_lossless_image_with_options(
    data: &[u8],
    opts: &DecodeImageOptions,
) -> Result<DecodedImage, CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.require_lossless = true;
    expand_image(decoder.decode_planes(opts, true)?)
}

fn expand_image(mut img: SampledImage) -> Result<DecodedImage, CodecError> {
    let (w, h) = (img.width as usize, img.height as usize);
    let area = w * h;
    let count = area * img.planes.len();
    if img.samples.len() != count {
        // Every expanded sample is at or after its source in the packed
        // buffer, so reverse traversal avoids a second image allocation.
        img.samples.resize(count, 0);
        let (mx, my) = img.planes.iter().fold((1, 1), |(x, y), p| {
            (x.max(p.sampling.0), y.max(p.sampling.1))
        });
        for (c, p) in img.planes.iter().enumerate().rev() {
            let (sx, sy) = p.sampling;
            for y in (0..h).rev() {
                let row = p.offset + (y * usize::from(sy) / usize::from(my)) * p.width;
                for x in (0..w).rev() {
                    img.samples[c * area + y * w + x] =
                        img.samples[row + x * usize::from(sx) / usize::from(mx)];
                }
            }
        }
    }
    Ok(DecodedImage {
        samples: img.samples,
        width: img.width,
        height: img.height,
        bits_per_sample: img.bits_per_sample,
        components: img.planes.len() as u8,
        interleave_mode: img.interleave_mode,
        near: img.near,
    })
}

// ---------------------------------------------------------------------------
// Decoder state
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MappingState {
    catalog: Option<Vec<TableDefinition>>,
    allow_missing: bool,
    selectors: Vec<u8>,
    maxima: Vec<i32>,
    available: std::collections::BTreeMap<u8, crate::MappingTable>,
    selected: Vec<Option<crate::MappingTable>>,
}

/// Decode native indices and resolve embedded mapping tables.
pub fn decode_mapped_image(data: &[u8]) -> Result<crate::MappedImage, CodecError> {
    decode_mapped_image_with_options(data, &DecodeImageOptions::default(), &[])
}

/// Decode with an explicit sample budget and optional external tables (T.87 C.3).
/// In-stream definitions replace external tables with the same identifier.
pub fn decode_mapped_image_with_options(
    data: &[u8],
    opts: &DecodeImageOptions,
    external: &[crate::MappingTable],
) -> Result<crate::MappedImage, CodecError> {
    let indexed = decode_indexed(data, opts, Some(external), None)?;
    Ok(crate::MappedImage {
        image: indexed.image,
        tables: indexed.tables,
    })
}

/// Native samples and mapping selections captured at each scan's start.
/// Nonzero selectors denote indices even when no table has arrived yet.
#[derive(Debug)]
pub struct IndexedImage {
    image: SampledImage,
    selectors: Vec<u8>,
    maxima: Vec<i32>,
    tables: Vec<Option<crate::MappingTable>>,
}

impl IndexedImage {
    /// Native planes in frame order, before lookup.
    pub fn image(&self) -> &SampledImage {
        &self.image
    }

    /// Table ID per component in frame order. Zero denotes an unmapped plane.
    pub fn selectors(&self) -> &[u8] {
        &self.selectors
    }

    /// Supply missing definitions without decoding entropy again. A table
    /// embedded before a scan takes precedence for that scan only.
    pub fn resolve(
        mut self,
        external: &[crate::MappingTable],
    ) -> Result<crate::MappedImage, CodecError> {
        let available = crate::mapping::unique(external.iter())?;
        for (i, &id) in self.selectors.iter().enumerate() {
            if id != 0 && self.tables[i].is_none() {
                let table = *available.get(&id).ok_or_else(|| missing_table(id))?;
                table.validate(self.maxima[i])?;
                self.tables[i] = Some(table.clone());
            }
        }
        Ok(crate::MappedImage {
            image: self.image,
            tables: self.tables,
        })
    }
}

fn missing_table(id: u8) -> CodecError {
    CodecError::InvalidData(format!("undefined mapping table {id}"))
}

/// Decode indices before external mapping tables are available.
pub fn decode_indices(data: &[u8]) -> Result<IndexedImage, CodecError> {
    decode_indices_with_options(data, &DecodeImageOptions::default())
}

/// Decode native indices under a caller-supplied sample budget.
pub fn decode_indices_with_options(
    data: &[u8],
    opts: &DecodeImageOptions,
) -> Result<IndexedImage, CodecError> {
    decode_indexed(data, opts, None, None)
}

pub(crate) fn mapping_ranges(data: &[u8]) -> Result<Vec<TableDefinition>, CodecError> {
    let mut definitions = Vec::new();
    decode_indexed(data, &Default::default(), Some(&[]), Some(&mut definitions))?;
    Ok(definitions)
}

fn decode_indexed(
    data: &[u8],
    opts: &DecodeImageOptions,
    external: Option<&[crate::MappingTable]>,
    definitions: Option<&mut Vec<TableDefinition>>,
) -> Result<IndexedImage, CodecError> {
    let mut decoder = Decoder::new(data);
    let available = crate::mapping::unique(external.unwrap_or_default().iter())?
        .into_iter()
        .map(|(id, table)| (id, table.clone()))
        .collect();
    decoder.mappings = Some(MappingState {
        available,
        allow_missing: external.is_none(),
        catalog: definitions.is_some().then(Vec::new),
        ..Default::default()
    });
    let image = decoder.decode_planes(opts, false)?;
    let state = decoder.mappings.unwrap();
    // A later MAXVAL change cannot enlarge the table selected at scan start.
    for (i, plane) in image.planes.iter().enumerate() {
        if state.selectors[i] != 0
            && image.samples[plane.offset..plane.end()]
                .iter()
                .any(|&index| i32::from(index) > state.maxima[i])
        {
            return Err(CodecError::InvalidData("mapping index out of range".into()));
        }
    }
    if let Some(out) = definitions {
        *out = state.catalog.unwrap();
    }
    Ok(IndexedImage {
        image,
        selectors: state.selectors,
        maxima: state.maxima,
        tables: state.selected,
    })
}

/// Read standalone mapping tables (T.87 C.4), sorted by table ID.
pub fn decode_mapping_tables(data: &[u8]) -> Result<Vec<crate::MappingTable>, CodecError> {
    let mut tables = std::collections::BTreeMap::new();
    standalone_tables(data, |table| {
        tables.insert(table.id(), table);
    })?;
    Ok(tables.into_values().collect())
}

fn standalone_tables(
    data: &[u8],
    mut visit: impl FnMut(crate::MappingTable),
) -> Result<(), CodecError> {
    let mut decoder = Decoder::new(data);
    decoder.expect_marker(MARKER_SOI)?;
    let mut seen = false;
    loop {
        match decoder.read_marker_code()? {
            MARKER_EOI if seen => return Ok(()),
            MARKER_LSE => {
                let length = usize::from(decoder.read_u16be()?);
                if length < 6 || decoder.read_byte()? != 2 {
                    return Err(CodecError::InvalidData(
                        "expected mapping table definition".into(),
                    ));
                }
                let table = decoder.read_mapping_table(length - 2)?;
                visit(table);
                seen = true;
            }
            0xffe0..=0xffef | 0xfffe => {
                let payload = decoder.payload_len()?;
                decoder.skip(payload)?;
            }
            _ => {
                return Err(CodecError::InvalidData(
                    "invalid JPEG-LS table stream".into(),
                ))
            }
        }
    }
}

struct Decoder<'a> {
    extended: bool,
    pending_near: Option<(u8, u8)>,
    visual_threshold: Option<u8>,
    extended_prediction: bool,
    t4: Option<u16>,
    coding: Option<crate::EntropyCoding>,
    fixed_start: bool,
    lifting: Option<crate::LiftingTransform>,
    data: &'a [u8],
    pos: usize,
    restart_rows: usize,
    metadata: Option<Vec<crate::MetadataSegment<'a>>>,
    require_lossless: bool,
    mappings: Option<MappingState>,
    extended_dimensions: Option<(usize, usize)>,
    height_marker: Option<std::ops::Range<usize>>,
    transform: crate::ColorTransform,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            restart_rows: 0,
            extended: false,
            pending_near: None,
            visual_threshold: None,
            extended_prediction: false,
            t4: None,
            coding: None,
            fixed_start: false,
            lifting: None,
            metadata: None,
            require_lossless: false,
            mappings: None,
            extended_dimensions: None,
            height_marker: None,
            transform: crate::ColorTransform::None,
        }
    }

    // -- byte-level helpers ------------------------------------------------

    fn read_byte(&mut self) -> Result<u8, CodecError> {
        if self.pos >= self.data.len() {
            return Err(CodecError::InvalidData(
                "unexpected end of JPEG-LS data".into(),
            ));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_u16be(&mut self) -> Result<u16, CodecError> {
        let hi = self.read_byte()?;
        let lo = self.read_byte()?;
        Ok(u16::from(hi) << 8 | u16::from(lo))
    }

    fn skip(&mut self, n: usize) -> Result<(), CodecError> {
        if n > self.data.len() - self.pos {
            return Err(CodecError::InvalidData(
                "unexpected end of data during skip".into(),
            ));
        }
        self.pos += n;
        Ok(())
    }

    // -- marker parsing ----------------------------------------------------

    fn expect_marker(&mut self, expected: u16) -> Result<(), CodecError> {
        let marker = self.read_marker_code()?;
        if marker != expected {
            return Err(CodecError::InvalidData(format!(
                "expected marker 0x{expected:04X}, got 0x{marker:04X}"
            )));
        }
        Ok(())
    }

    fn read_marker_code(&mut self) -> Result<u16, CodecError> {
        let mut b = self.read_byte()?;
        if b != 0xFF {
            return Err(CodecError::InvalidData(format!(
                "expected 0xFF marker prefix, got 0x{b:02X}"
            )));
        }
        // A marker may be preceded by any number of 0xFF fill bytes
        // (T.81 B.1.1.2); skip them. The first non-0xFF byte is the code.
        while b == 0xFF {
            b = self.read_byte()?;
        }
        Ok(0xff00 | u16::from(b))
    }

    fn payload_len(&mut self) -> Result<usize, CodecError> {
        // The segment length includes its own two bytes.
        usize::from(self.read_u16be()?)
            .checked_sub(2)
            .ok_or_else(|| CodecError::InvalidData("invalid marker length".into()))
    }

    fn read_marker(&mut self) -> Result<(u16, usize), CodecError> {
        let marker = self.read_marker_code()?;
        let payload = self.payload_len()?;
        if let Some(metadata) = &mut self.metadata {
            let bytes = self.data[self.pos..]
                .get(..payload)
                .ok_or_else(|| CodecError::InvalidData("truncated marker payload".into()))?;
            if let Some(segment) = metadata_segment(marker, bytes) {
                metadata.push(segment);
            }
        }
        Ok((marker, payload))
    }

    fn read_sof(&mut self, payload_len: usize) -> Result<FrameHeader, CodecError> {
        // P(1) + Y(2) + X(2) + Nf(1); checked before reading so a short
        // segment cannot pull its fields from the following marker.
        if payload_len < 6 {
            return Err(CodecError::InvalidData(format!(
                "SOF55 segment too short ({payload_len} payload bytes, need >= 6)"
            )));
        }
        let p = self.read_byte()?;
        if !(2..=16).contains(&p) {
            return Err(CodecError::InvalidParameter {
                name: "precision",
                value: i64::from(p),
                allowed: "2..=16",
            });
        }
        let height = self.read_u16be()? as usize;
        let width = self.read_u16be()? as usize;

        // LSE ID=4 may extend either dimension. DNL may supply the height.
        if width != 0 && height != 0 {
            crate::image_area(width, height)?;
        }

        let nf = self.read_byte()?;
        if nf == 0 {
            return Err(CodecError::InvalidData(
                "empty JPEG-LS component list".into(),
            ));
        }

        // T.87 C.2.2: Lf = 8 + 3*Nf, i.e. the payload is exactly 6 + 3*Nf.
        let expected = 6 + 3 * usize::from(nf);
        if payload_len != expected {
            return Err(CodecError::InvalidData(format!(
                "SOF55 payload is {payload_len} bytes, expected {expected} for Nf = {nf}"
            )));
        }
        let mut component_ids = Vec::new();
        let mut factors = Vec::with_capacity(nf.into());
        for _ in 0..nf {
            let ci = self.read_byte()?;
            if component_ids.contains(&ci) {
                return Err(CodecError::InvalidData(
                    "duplicate SOF55 component ID".into(),
                ));
            }
            component_ids.push(ci);
            let sampling = self.read_byte()?;
            let tq = self.read_byte()?;
            let (h, v) = (sampling >> 4, sampling & 15);
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) {
                return Err(CodecError::InvalidData(
                    "invalid SOF55 sampling factor".into(),
                ));
            }
            factors.push((h, v));
            if tq != 0 {
                return Err(CodecError::Unsupported(format!(
                    "JPEG-LS component mapping table {tq} not supported (must be 0)"
                )));
            }
        }
        Ok(FrameHeader {
            precision: u32::from(p),
            height,
            width,
            components: nf as usize,
            component_ids,
            sampling: factors,
        })
    }

    fn read_unsigned(&mut self, size: usize) -> Result<usize, CodecError> {
        let mut value = 0;
        for _ in 0..size {
            value = (value << 8) | usize::from(self.read_byte()?);
        }
        Ok(value)
    }

    // T.87 C.2.4.1.4. ID 4 has already been consumed.
    fn read_dimensions(&mut self, payload_len: usize) -> Result<(usize, usize), CodecError> {
        let size = usize::from(self.read_byte()?);
        if !(2..=4).contains(&size) || payload_len != 2 + 2 * size {
            return Err(CodecError::InvalidData("invalid LSE dimension size".into()));
        }
        let height = self.read_unsigned(size)?;
        let width = self.read_unsigned(size)?;
        if width == 0 {
            return Err(CodecError::InvalidData("zero LSE width".into()));
        }
        Ok((width, height))
    }

    fn read_mapping_table(&mut self, payload: usize) -> Result<crate::MappingTable, CodecError> {
        let mut bytes = Vec::new();
        let (id, width) = self.mapping_segments(payload, |chunk| bytes.extend_from_slice(chunk))?;
        crate::MappingTable::new(id, width, bytes)
    }

    // ID=2 has already been consumed. ID=3 segments must immediately
    // follow and preserve TID and Wt. CharLS fills the entire 65530-byte
    // data field even when an entry straddles that boundary. Validate
    // alignment at shorter segments and again on the complete table.
    fn mapping_segments(
        &mut self,
        mut payload: usize,
        mut consume: impl FnMut(&[u8]),
    ) -> Result<(u8, u8), CodecError> {
        if payload <= 3 {
            return Err(CodecError::InvalidData("short mapping table".into()));
        }
        let id = self.read_byte()?;
        let width = self.read_byte()?;
        let size = usize::from(width);
        if id == 0 || size == 0 {
            return Err(CodecError::InvalidData(
                "invalid mapping table header".into(),
            ));
        }
        let mut total = 0;
        loop {
            total += payload - 3;
            if (payload != 65533 && total % size != 0) || total > 65536 * size {
                return Err(CodecError::InvalidData(
                    "invalid mapping table segment".into(),
                ));
            }
            let start = self.pos;
            self.skip(payload - 3)?;
            consume(&self.data[start..self.pos]);
            let end = self.pos;
            if self.read_marker_code()? != MARKER_LSE {
                self.pos = end;
                break;
            }
            let len = usize::from(self.read_u16be()?);
            if self.read_byte()? != 3 {
                self.pos = end;
                break;
            }
            if len < 6 || self.read_byte()? != id || self.read_byte()? != width {
                return Err(CodecError::InvalidData(
                    "invalid mapping table continuation".into(),
                ));
            }
            payload = len - 2;
        }
        if total % size != 0 {
            return Err(CodecError::InvalidData(
                "incomplete mapping table entry".into(),
            ));
        }
        Ok((id, width))
    }

    fn read_lse(
        &mut self,
        payload_len: usize,
        presets: &mut PresetParameters,
    ) -> Result<(), CodecError> {
        if payload_len < 1 {
            return Err(CodecError::InvalidData("empty LSE segment".into()));
        }
        let id = self.read_byte()?;
        match id {
            1 | 12 => {
                let expected = if id == 12 { 13 } else { 11 };
                if payload_len < expected || (id == 12 && payload_len != expected) {
                    return Err(CodecError::InvalidData(
                        "invalid JPEG-LS preset length".into(),
                    ));
                }
                presets.max_value = self.read_u16be()?;
                presets.thresholds = [self.read_u16be()?, self.read_u16be()?, self.read_u16be()?];
                self.t4 = if id == 12 {
                    Some(self.read_u16be()?)
                } else {
                    None
                };
                presets.reset = self.read_u16be()?;
                self.skip(payload_len - expected)
            }
            4 => {
                let (width, height) = self.read_dimensions(payload_len)?;
                // Table C.5 allows a later LSE to complete a zero Ye.
                if self
                    .extended_dimensions
                    .is_some_and(|(x, y)| x != width || y != 0 || height == 0)
                {
                    return Err(CodecError::InvalidData("conflicting LSE dimensions".into()));
                }
                self.extended_dimensions = Some((width, height));
                Ok(())
            }
            5 if payload_len == 2 => {
                self.coding = Some(match self.read_byte()? {
                    0 => crate::EntropyCoding::Golomb,
                    1 => crate::EntropyCoding::ExtendedGolomb,
                    2 => crate::EntropyCoding::Arithmetic,
                    _ => return Err(CodecError::Unsupported("JPEG-LS entropy coder".into())),
                });
                Ok(())
            }
            6 if payload_len == 7 => {
                let near = self.read_byte()?;
                let run = self.read_byte()?;
                if self.read_unsigned(4)? != 0 {
                    return Err(CodecError::InvalidData(
                        "nonzero MCU count before scan".into(),
                    ));
                }
                // T.870 G.1.2.2 resets thresholds. A subsequent LSE may
                // override them again before the scan begins.
                presets.thresholds = [0; 3];
                self.t4 = None;
                self.pending_near = Some((near, run));
                Ok(())
            }
            7 if payload_len == 2 => {
                let tq = self.read_byte()?;
                if tq > 13 {
                    return Err(CodecError::InvalidData("invalid visual threshold".into()));
                }
                self.visual_threshold = Some(tq);
                Ok(())
            }
            8 if payload_len == 1 => {
                self.extended_prediction = true;
                Ok(())
            }
            9 | 10 if payload_len == 5 && self.read_unsigned(4)? == 0 => {
                self.fixed_start = id == 9;
                Ok(())
            }
            13 if self.lifting.is_none() => {
                let start = self.pos;
                self.skip(payload_len - 1)?;
                self.lifting = Some(crate::LiftingTransform::parse(&self.data[start..self.pos])?);
                Ok(())
            }
            2 if self.mappings.is_some() => {
                // FF F8, two length bytes and the LSE identifier have been read.
                let start = self.pos - 5;
                let table = self.read_mapping_table(payload_len)?;
                let state = self.mappings.as_mut().unwrap();
                if let Some(catalog) = &mut state.catalog {
                    catalog.push((start..self.pos, table.clone()));
                }
                state.available.insert(table.id(), table);
                Ok(())
            }
            3 => Err(CodecError::InvalidData(
                "orphan mapping table continuation".into(),
            )),
            // An unused definition does not change sample interpretation.
            // read_sos rejects any nonzero selector on this path.
            2 => self.mapping_segments(payload_len, |_| {}).map(|_| ()),
            other => Err(CodecError::InvalidData(format!("unknown LSE ID={other}"))),
        }
    }

    /// `nf` is the frame's component count when SOF55 has already been read
    /// (`None` if SOS precedes it; that stream fails later as missing SOF55).
    fn read_sos(
        &mut self,
        payload_len: usize,
        nf: Option<usize>,
    ) -> Result<ScanHeader, CodecError> {
        if payload_len < 6 {
            return Err(CodecError::InvalidData("SOS segment too short".into()));
        }
        if !self.extended
            && (self.t4.is_some()
                || self.visual_threshold.is_some()
                || self.pending_near.is_some()
                || self.extended_prediction
                || self.coding.is_some()
                || self.fixed_start)
        {
            return Err(CodecError::InvalidData(
                "JPEG-LS extensions require SOF57".into(),
            ));
        }
        let ns = self.read_byte()?;
        // T.87 C.2.3: 1 <= Ns <= 4, and a scan cannot cover more components
        // than the frame has. Such a header is malformed, not merely a scan
        // shape this decoder lacks, so it is InvalidData rather than
        // Unsupported.
        if ns == 0 || ns > 4 || nf.is_some_and(|nf| usize::from(ns) > nf) {
            let frame = nf.map_or(String::new(), |nf| format!(" for a frame with Nf = {nf}"));
            return Err(CodecError::InvalidData(format!(
                "SOS component count Ns = {ns} is invalid{frame}"
            )));
        }
        if payload_len != 4 + 2 * usize::from(ns) {
            return Err(CodecError::InvalidData(
                "SOS length or component count mismatch".into(),
            ));
        }
        let mut ids = Vec::with_capacity(ns.into());
        let mut selectors = Vec::with_capacity(ns.into());
        for _ in 0..ns {
            ids.push(self.read_byte()?);
            let selector = self.read_byte()?;
            selectors.push(selector);
            if selector != 0 && self.mappings.is_none() {
                return Err(CodecError::Unsupported(
                    "use decode_mapped_image for mapping tables".into(),
                ));
            }
        }
        let near = self.read_byte()?;
        let (near, initial_near_run) = match self.pending_near.take() {
            Some((near, run)) => (near, Some(run)),
            None => (near, None),
        };
        let ilv = self.read_byte()?;
        let al_ah = self.read_byte()?;

        let ilv = match (ns, ilv) {
            (1, 0) => InterleaveMode::Planar,
            (2..=4, 1) => InterleaveMode::Line,
            (2..=4, 2) => InterleaveMode::Sample,
            _ => {
                return Err(CodecError::InvalidData(
                    "invalid interleave mode for scan".into(),
                ))
            }
        };
        // T.87 C.2.3 retains Al from T.81. Ah must be zero.
        if al_ah > 15
            || (al_ah != 0
                && (selectors.iter().any(|&v| v != 0)
                    || self.transform != crate::ColorTransform::None))
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS point transform or incompatible mapping".into(),
            ));
        }
        if self.require_lossless && (near != 0 || al_ah != 0) {
            return Err(CodecError::InvalidData(
                "lossless JPEG-LS requires zero NEAR and point transform".into(),
            ));
        }

        Ok(ScanHeader {
            point_transform: al_ah,
            selectors,
            ids,
            ilv,
            near: i32::from(near),
            initial_near_run,
        })
    }

    fn expect_eoi(&mut self) -> Result<(), CodecError> {
        let marker = self.read_marker_code()?;
        if marker != MARKER_EOI {
            return Err(CodecError::InvalidData(format!(
                "expected EOI (0xFFD9) after scan, got 0x{marker:04X}"
            )));
        }
        Ok(())
    }

    // Skip stuffed entropy bytes, restart markers and in-scan LSE changes.
    fn scan_end(&mut self) -> Result<usize, CodecError> {
        loop {
            let Some(offset) = self.data[self.pos..].iter().position(|&v| v == 0xff) else {
                return Err(CodecError::InvalidData(
                    "missing JPEG-LS scan terminator".into(),
                ));
            };
            self.pos += offset;
            let start = self.pos;
            match self.read_marker_code()? {
                0xff00..=0xff7f | 0xffd0..=0xffd7 => continue,
                MARKER_LSE
                    if self.extended
                        && matches!(self.data.get(self.pos..), Some([0, 9, 6, ..])) =>
                {
                    self.skip(9)?;
                    let mut presets = BitReader::new(&self.data[self.pos..]);
                    presets.near_presets()?;
                    self.skip(presets.pos())?;
                    continue;
                }
                MARKER_LSE
                    if self.extended
                        && matches!(self.data.get(self.pos..), Some([0, 7, 9 | 10, ..])) =>
                {
                    self.skip(7)?;
                    continue;
                }
                _ => {
                    self.pos = start;
                    return Ok(start);
                }
            }
        }
    }

    /// Resolve a zero Y before allocating. JPEG-LS stuffs a zero high bit
    /// after entropy FF bytes. RST markers are part of the current scan.
    fn deferred_height(&mut self, width: usize) -> Result<usize, CodecError> {
        let mut reader = Self::new(self.data);
        reader.pos = self.pos;
        reader.extended = self.extended;
        let start = reader.scan_end()?;
        let height = match reader.read_marker_code()? {
            MARKER_DNL => {
                let length = usize::from(reader.read_u16be()?);
                if !(4..=6).contains(&length) {
                    return Err(CodecError::InvalidData("invalid JPEG-LS DNL length".into()));
                }
                reader.read_unsigned(length - 2)?
            }
            MARKER_LSE => {
                let length = usize::from(reader.read_u16be()?);
                if length < 4 || reader.read_byte()? != 4 {
                    return Err(CodecError::InvalidData("expected LSE dimensions".into()));
                }
                let (x, y) = reader.read_dimensions(length - 2)?;
                if x != width {
                    return Err(CodecError::InvalidData("LSE changes scan width".into()));
                }
                y
            }
            _ => {
                return Err(CodecError::InvalidData(
                    "expected DNL or LSE dimensions at end of first scan".into(),
                ))
            }
        };
        self.height_marker = Some(start..reader.pos);
        Ok(height)
    }

    fn finish_scan(&mut self, end: usize) -> Result<(), CodecError> {
        self.pos = end;
        if let Some(marker) = self.height_marker.take() {
            if end != marker.start {
                return Err(CodecError::InvalidData(
                    "height marker does not follow decoded scan".into(),
                ));
            }
            self.pos = marker.end;
        }
        Ok(())
    }

    fn read_dri(&mut self, length: usize) -> Result<(), CodecError> {
        if !(2..=4).contains(&length) {
            return Err(CodecError::InvalidData("invalid JPEG-LS DRI length".into()));
        }
        self.restart_rows = self.read_unsigned(length)?;
        Ok(())
    }

    fn next_scan(
        &mut self,
        components: usize,
        presets: &mut PresetParameters,
    ) -> Result<ScanHeader, CodecError> {
        loop {
            let (marker, length) = self.read_marker()?;
            match marker {
                MARKER_SOS => return self.read_sos(length, Some(components)),
                MARKER_DRI => self.read_dri(length)?,
                MARKER_LSE if self.data.get(self.pos) != Some(&4) => {
                    self.read_lse(length, presets)?
                }
                0xffe0..=0xffef | 0xfffe => self.skip(length)?,
                _ => {
                    return Err(CodecError::InvalidData(format!(
                        "unexpected marker 0x{marker:04X} between scans"
                    )))
                }
            }
        }
    }

    fn read_headers(&mut self) -> Result<(FrameHeader, PresetParameters, ScanHeader), CodecError> {
        self.expect_marker(MARKER_SOI)?;
        let spiff = crate::spiff::inspect(self.data)?;
        if let Some((_, image)) = &spiff {
            // The embedded SOI is part of the final APP8 segment. Preserve
            // directory bytes for metadata callers without interpreting a
            // directory tag such as "mrfx" as a color transform.
            let end = self.data.len() - image.len() + 2;
            if self.metadata.is_some() {
                while self.pos < end {
                    let (_, len) = self.read_marker()?;
                    self.skip(len)?;
                }
            } else {
                self.pos = end;
            }
        }

        let mut frame: Option<FrameHeader> = None;
        let mut presets = PresetParameters::default();
        let scan: ScanHeader;

        loop {
            let (marker, length) = self.read_marker()?;
            match marker {
                MARKER_DNL => return Err(CodecError::InvalidData("DNL before first scan".into())),
                MARKER_SOF55 | 0xfff9 if frame.is_some() => {
                    return Err(CodecError::InvalidData("duplicate SOF55".into()))
                }
                MARKER_SOF55 | 0xfff9 => {
                    self.extended = marker == 0xfff9;
                    #[cfg(not(feature = "part2"))]
                    if self.extended {
                        return Err(CodecError::Unsupported(
                            "JPEG-LS extensions require the part2 feature".into(),
                        ));
                    }
                    frame = Some(self.read_sof(length)?);
                }
                MARKER_LSE => self.read_lse(length, &mut presets)?,
                0xffe8 if length >= 4 && self.data[self.pos..].starts_with(b"mrfx") => {
                    if length != 5 {
                        return Err(CodecError::InvalidData("invalid mrfx length".into()));
                    }
                    self.skip(4)?;
                    self.transform = match self.read_byte()? {
                        0 => crate::ColorTransform::None,
                        1 => crate::ColorTransform::Hp1,
                        2 => crate::ColorTransform::Hp2,
                        3 => crate::ColorTransform::Hp3,
                        _ => return Err(CodecError::Unsupported("unknown mrfx transform".into())),
                    };
                }
                MARKER_DRI => self.read_dri(length)?,
                MARKER_SOS => {
                    scan = self.read_sos(length, frame.as_ref().map(|f| f.components))?;
                    break;
                }
                MARKER_EOI => {
                    return Err(CodecError::InvalidData("unexpected EOI before SOS".into()));
                }
                _ => self.skip(length)?,
            }
        }

        let mut frame =
            frame.ok_or_else(|| CodecError::InvalidData("missing SOF55 marker".into()))?;
        if let Some((width, height)) = self.extended_dimensions {
            if (frame.width != 0 && frame.width != width)
                || (frame.height != 0 && frame.height != height)
                || (frame.width != 0 && frame.height != 0)
            {
                return Err(CodecError::InvalidData(
                    "LSE redefines SOF55 dimensions".into(),
                ));
            }
            frame.width = frame.width.max(width);
            frame.height = frame.height.max(height);
        }
        if frame.height == 0 {
            frame.height = self.deferred_height(frame.width)?;
        }
        crate::image_area(frame.width, frame.height)?;

        if let Some((header, _)) = spiff {
            header.validate(
                frame.width as u32,
                frame.height as u32,
                frame.precision as u8,
                frame.components,
            )?;
        }
        Ok((frame, presets, scan))
    }

    fn context(
        &mut self,
        presets: PresetParameters,
        max: i32,
        scan: &ScanHeader,
    ) -> Result<ContextModel, CodecError> {
        let mut ctx = presets.context(max, scan.near);
        ctx.t4 = self.t4.unwrap_or(0);
        ctx.visual_threshold = self.visual_threshold;
        ctx.extended = self.extended;
        ctx.arithmetic = self.coding == Some(crate::EntropyCoding::Arithmetic);
        ctx.extended_golomb = self.coding == Some(crate::EntropyCoding::ExtendedGolomb);
        ctx.start_scan(scan.initial_near_run, self.extended_prediction)?;
        ctx.require_lossless =
            self.require_lossless || self.transform != crate::ColorTransform::None;
        // A pre-SOS start belongs to this scan. Its end can occur inside
        // the entropy data, where the header parser never sees it.
        ctx.fixed_start = std::mem::take(&mut self.fixed_start);
        Ok(ctx)
    }

    // -- main decode flow --------------------------------------------------

    fn decode(
        &mut self,
        width: Option<u32>,
        height: Option<u32>,
        profile: Profile,
    ) -> Result<(Vec<u16>, u32, u32), CodecError> {
        let (frame, presets, scan) = self.read_headers()?;

        let exp_width = width.unwrap_or(frame.width as u32);
        let exp_height = height.unwrap_or(frame.height as u32);
        if frame.width != exp_width as usize || frame.height != exp_height as usize {
            return Err(CodecError::DimensionMismatch {
                expected: (exp_width as usize).saturating_mul(exp_height as usize),
                actual: frame.width * frame.height,
            });
        }

        // Grayscale-only contract for this entry; multi-component streams go
        // through `decode_image` (which handles all three scan layouts).
        if frame.components != 1 {
            return Err(CodecError::Unsupported(format!(
                "decode() is grayscale-only; {}-component frames need decode_image()",
                frame.components
            )));
        }

        if scan.ids[0] != frame.component_ids[0] {
            return Err(CodecError::InvalidData(
                "unknown SOS component selector".into(),
            ));
        }
        if profile == Profile::T87 {
            // Only an explicitly confirmed size authorizes a larger buffer.
            let mut opts = DecodeImageOptions::default();
            if width.is_some() && height.is_some() {
                opts.max_decoded_bytes = frame.width * frame.height * size_of::<u16>();
            }
            let image = self.decode_frame_planes(frame, presets, scan, &opts, true, None)?;
            return Ok((image.samples, image.width, image.height));
        }

        #[cfg(not(feature = "legacy-decode"))]
        {
            Err(CodecError::Unsupported(
                "LegacyGo decoding requires the legacy-decode feature".into(),
            ))
        }

        #[cfg(feature = "legacy-decode")]
        {
            if self.lifting.is_some() || self.extended {
                return Err(CodecError::Unsupported(
                    "use decode_image for JPEG-LS extensions".into(),
                ));
            }
            if scan.point_transform != 0 {
                return Err(CodecError::Unsupported(
                    "legacy JPEG-LS point transform".into(),
                ));
            }
            if self.height_marker.is_some() {
                return Err(CodecError::Unsupported(
                    "legacy JPEG-LS deferred height".into(),
                ));
            }
            let max_val = presets.validate(frame.precision, scan.near)?;
            self.transform
                .validate(1, frame.precision, scan.near, scan.ilv as u8)?;

            let w = exp_width as usize;
            let h = exp_height as usize;
            let mut pixels = vec![0u16; w * h];

            legacy::decode_scan(
                &self.data[self.pos..],
                &mut pixels,
                w,
                h,
                max_val,
                scan.near,
            )?;
            Ok((pixels, exp_width, exp_height))
        }
    }

    /// Decode a full image, reading geometry
    /// from the codestream. T.87 path only.
    fn decode_planes(
        &mut self,
        opts: &DecodeImageOptions,
        expand: bool,
    ) -> Result<SampledImage, CodecError> {
        let (frame, presets, first_scan) = self.read_headers()?;
        self.decode_frame_planes(frame, presets, first_scan, opts, expand, None)
    }

    fn decode_frame_planes(
        &mut self,
        frame: FrameHeader,
        mut presets: PresetParameters,
        first_scan: ScanHeader,
        opts: &DecodeImageOptions,
        expand: bool,
        region: Option<(Region, &mut Vec<window::Window>)>,
    ) -> Result<SampledImage, CodecError> {
        let mut near = first_scan.near;
        let mut max_val = presets.validate(frame.precision, near)?;

        let w = frame.width;
        let h = frame.height;
        let components = frame.components;
        self.transform
            .validate(components, frame.precision, near, first_scan.ilv as u8)?;
        let planes = crate::sampling::layout(w, h, &frame.sampling, self.transform)?;
        let mut empty = Vec::new();
        let (crop, windows) = match region {
            Some((r, windows)) => {
                if windows.is_empty() {
                    *windows = window::windows(&planes, r);
                    if let Some(lifting) = &self.lifting {
                        window::align_lifting(windows, &planes, &frame.component_ids, lifting)?;
                    }
                }
                (Some(r), windows)
            }
            None => (None, &mut empty),
        };
        let late_lifting = self.lifting.is_none();
        let stored = windows
            .last()
            .map_or_else(|| planes[components - 1].end(), |p| p.plane.end());
        let count = if expand {
            (w * h)
                .checked_mul(components)
                .ok_or_else(|| CodecError::InvalidData("sample count overflow".into()))?
        } else {
            stored
        };
        let bytes = count
            .checked_mul(std::mem::size_of::<u16>())
            .ok_or_else(|| CodecError::InvalidData("decoded size overflow".into()))?;
        if bytes > opts.max_decoded_bytes {
            return Err(CodecError::InvalidData(format!(
                "decoded image needs {bytes} bytes, limit is {}",
                opts.max_decoded_bytes
            )));
        }
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(count)
            .map_err(|_| CodecError::InvalidData("decoded image allocation failed".into()))?;
        samples.resize(stored, 0u16);
        if let Some(state) = &mut self.mappings {
            state.selected.resize(components, None);
            state.selectors.resize(components, 0);
            state.maxima.resize(components, 0);
        }
        let mut maxima = vec![0; components];
        let mut peaks = vec![0u16; windows.len()];
        let mut seen = vec![false; components];
        let mut scan = first_scan;

        let ilv = scan.ilv as u8;
        let mut scans = Vec::new();
        let mut scan_parameters = Vec::new();
        let mut scan_coding = Vec::new();
        let mut scan_extensions = Vec::new();
        let mut prediction_active = false;
        let mut decoded = 0;
        while decoded < components {
            if decoded > 0 {
                scan = self.next_scan(components, &mut presets)?;
                max_val = presets.validate(frame.precision, scan.near)?;
                self.transform
                    .validate(components, frame.precision, scan.near, scan.ilv as u8)?;
                near = near.max(scan.near);
            }
            let spec = scan.spec(&frame)?;
            for (&index, &selector) in spec.components.iter().zip(&scan.selectors) {
                if selector != 0 {
                    let state = self.mappings.as_mut().unwrap();
                    state.selectors[index] = selector;
                    state.maxima[index] = max_val;
                    if let Some(table) = state.available.get(&selector) {
                        table.validate(max_val)?;
                        state.selected[index] = Some(table.clone());
                    } else if !state.allow_missing {
                        return Err(missing_table(selector));
                    }
                }
            }
            let order = spec.planes(&planes, &mut seen)?;
            scan_coding.push(self.coding.unwrap_or_default());
            scan_parameters.push(ScanParameters {
                presets,
                restart_interval_rows: self.restart_rows as u32,
            });
            let mut ctx = self.context(presets, max_val, &scan)?;
            ctx.precision = frame.precision;
            let metadata = if expand {
                None
            } else {
                scan_extensions.push(crate::ScanExtensions {
                    start_extended_prediction: self.extended_prediction && !prediction_active,
                    initial_near_run: scan.initial_near_run,
                    visual_threshold: ctx.visual_threshold,
                    fourth_threshold: ctx.t4,
                    ..Default::default()
                });
                prediction_active = self.extended_prediction;
                scan_extensions.last_mut()
            };
            let scan_start = self.pos;
            let output = ScanOutput {
                samples: &mut samples,
                windows,
                peaks: (self.extended || scan.point_transform != 0).then_some(&mut peaks),
            };
            let (consumed, bound) = if ctx.arithmetic {
                #[cfg(not(feature = "part2"))]
                {
                    return Err(CodecError::Unsupported(
                        "JPEG-LS arithmetic coding requires the part2 feature".into(),
                    ));
                }
                #[cfg(feature = "part2")]
                crate::arithmetic_scan::decode(
                    &self.data[scan_start..],
                    output,
                    &order,
                    ctx,
                    scan.ilv as u8,
                    self.restart_rows,
                    metadata,
                )?
            } else {
                let mut br = BitReader::new(&self.data[scan_start..]);
                let bound = Scan::Decode(&mut br, output)
                    .process(&order, ctx, scan.ilv as u8, self.restart_rows, metadata)
                    .map_err(|e| scan_error(e, scan_start + br.pos()))?;
                (br.marker_pos(), bound)
            };
            for &index in &spec.components {
                maxima[index] = bound.max_val;
            }
            scan.near = i32::from(bound.near);
            near = near.max(scan.near);
            self.finish_scan(scan_start + consumed)?;
            for &index in &spec.components {
                if let Some(peak) = peaks.get_mut(index) {
                    scan.restore(std::slice::from_mut(peak), frame.precision)?;
                    // Inverse lifting checks residuals against MAXTRANS. Include
                    // discarded values even when LSE 13 arrives in a later scan.
                    maxima[index] = maxima[index].max(i32::from(*peak));
                }
                let plane = windows.get(index).map_or(planes[index], |p| p.plane);
                scan.restore(&mut samples[plane.offset..plane.end()], frame.precision)?;
            }
            scans.push(spec);
            decoded += order.len();
        }
        self.expect_eoi()?;

        // An LSE 13 may first appear between scans. Retry only if the
        // transformed components need different crop origins.
        if let (true, Some(r), Some(lifting)) = (late_lifting, crop, self.lifting.as_ref()) {
            if window::align_lifting(windows, &planes, &frame.component_ids, lifting)? {
                drop(samples);
                let mut decoder = Decoder::new(self.data);
                decoder.require_lossless = self.require_lossless;
                let (frame, presets, scan) = decoder.read_headers()?;
                return decoder.decode_frame_planes(
                    frame,
                    presets,
                    scan,
                    opts,
                    false,
                    Some((r, windows)),
                );
            }
        }
        let planes = if windows.is_empty() {
            planes
        } else {
            windows.iter().map(|w| w.plane).collect()
        };
        if let Some(lifting) = &self.lifting {
            if !self.extended || self.transform != crate::ColorTransform::None {
                return Err(CodecError::InvalidData(
                    "invalid JPEG-LS transform combination".into(),
                ));
            }
            for scan in &scans {
                if scan.point_transform != 0
                    && scan.components.iter().any(|&c| {
                        lifting
                            .steps
                            .iter()
                            .any(|s| s.component == frame.component_ids[c])
                    })
                {
                    return Err(CodecError::InvalidData(
                        "point transform on a lifted JPEG-LS component".into(),
                    ));
                }
            }
            lifting.apply(
                &mut samples,
                &planes,
                &frame.component_ids,
                &maxima,
                frame.precision,
                true,
            )?;
        }
        self.transform.apply(&mut samples, frame.precision, true);
        Ok(SampledImage {
            component_ids: frame.component_ids,
            color_transform: self.transform,
            lifting_transform: self.lifting.take(),
            samples,
            planes,
            width: w as u32,
            height: h as u32,
            bits_per_sample: frame.precision as u8,
            interleave_mode: ilv,
            scans,
            scan_parameters,
            scan_coding,
            scan_extensions,
            near: near as u8,
        })
    }
}

// ---------------------------------------------------------------------------
// T.87 conformant scan decode (regular + run mode)
// ---------------------------------------------------------------------------

/// Classify a bit-reader error hit mid-scan (before all samples are decoded).
fn scan_error(e: CodecError, offset: usize) -> CodecError {
    match e {
        CodecError::Marker(m) if (0xFFD0..=0xFFD7).contains(&m) => {
            CodecError::Unsupported("unexpected JPEG-LS restart marker".into())
        }
        CodecError::Marker(_) | CodecError::InvalidData(_) => CodecError::Truncated {
            offset,
            context: "entropy-coded scan",
        },
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;
    use crate::encode::{encode_image, encode_scan_t87, encode_with_options};
    use crate::{EncodeOptions, Profile};

    #[test]
    #[cfg(feature = "part2")]
    fn lifted_region_fits_one_pixel_budget_even_with_late_transform() {
        let opts = EncodeOptions {
            precision: Some(8),
            lifting_transform: Some(crate::LiftingTransform {
                maximum: 255,
                steps: [2, 1]
                    .map(|component| crate::LiftingStep {
                        component,
                        centered: true,
                        shift: 1,
                        weights: vec![1],
                    })
                    .into(),
            }),
            ..Default::default()
        };
        let mut bytes = Vec::new();
        encode_image(&[1, 2, 3, 4, 5, 6, 7, 8], 2, 2, 2, &opts, &mut bytes).unwrap();
        let marker = bytes
            .windows(5)
            .position(|w| w == [255, 248, 0, 14, 13])
            .unwrap();
        let transform: Vec<_> = bytes.drain(marker..marker + 16).collect();
        let last = bytes.windows(2).rposition(|w| w == [255, 218]).unwrap();
        bytes.splice(last..last, transform);
        let budget = DecodeImageOptions {
            max_decoded_bytes: 4,
        };
        assert!(Decoder::new(&bytes).decode_planes(&budget, false).is_err());
        let mut decoder = Decoder::new(&bytes);
        let (frame, presets, scan) = decoder.read_headers().unwrap();
        let crop = decoder
            .decode_frame_planes(
                frame,
                presets,
                scan,
                &budget,
                false,
                Some((
                    Region {
                        x: 1,
                        y: 1,
                        width: 1,
                        height: 1,
                    },
                    &mut Vec::new(),
                )),
            )
            .unwrap();
        assert_eq!(crop.samples, [4, 8]);
    }

    #[test]
    #[cfg(feature = "part2")]
    fn lifted_odd_grid_uses_shared_native_crop() {
        let opts = EncodeOptions {
            precision: Some(8),
            lifting_transform: Some(crate::LiftingTransform {
                maximum: 255,
                steps: [2, 1]
                    .map(|component| crate::LiftingStep {
                        component,
                        centered: true,
                        shift: 1,
                        weights: vec![1],
                    })
                    .into(),
            }),
            ..Default::default()
        };
        let samples: Vec<u16> = (0..18).map(|i| 7 * i).collect();
        let mut bytes = Vec::new();
        crate::encode_sampled_image(&samples, 3, 3, &[(4, 3), (3, 4)], &opts, &mut bytes).unwrap();
        let region = Region {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        let check = |bytes: &[u8]| {
            let mut out = [0; 2];
            decode_region_into(bytes, region, &mut out, 1, crate::InterleaveMode::Planar).unwrap();
            assert_eq!(out, [samples[1], samples[12]]);
            // Both components need the 2 x 2 bounding box, not the 3 x 3 frame.
            for limit in [15, 16] {
                let mut decoder = Decoder::new(bytes);
                let (frame, presets, scan) = decoder.read_headers().unwrap();
                let budget = DecodeImageOptions {
                    max_decoded_bytes: limit,
                };
                let crop = decoder.decode_frame_planes(
                    frame,
                    presets,
                    scan,
                    &budget,
                    false,
                    Some((region, &mut Vec::new())),
                );
                assert_eq!(crop.is_ok(), limit == 16);
            }
        };
        check(&bytes);
        let marker = bytes
            .windows(5)
            .position(|w| w == [255, 248, 0, 14, 13])
            .unwrap();
        let transform: Vec<_> = bytes.drain(marker..marker + 16).collect();
        let last = bytes.windows(2).rposition(|w| w == [255, 218]).unwrap();
        bytes.splice(last..last, transform);
        check(&bytes);
    }

    fn roundtrip(pixels: &[u16], w: u32, h: u32) -> Vec<u16> {
        let mut buf = Vec::new();
        encode_with_options(pixels, w, h, &EncodeOptions::default(), &mut buf).expect("encode");
        let (decoded, dw, dh) = decode(&buf, w, h).expect("decode");
        assert_eq!((dw, dh), (w, h));
        decoded
    }

    #[test]
    fn roundtrip_small_gradient() {
        let (w, h) = (7u32, 5u32);
        let pixels: Vec<u16> = (0..w * h).map(|i| (i * 3 % 256) as u16).collect();
        assert_eq!(roundtrip(&pixels, w, h), pixels);
    }

    #[test]
    fn roundtrip_constant_forces_run() {
        let pixels = vec![777u16; 24 * 8];
        assert_eq!(roundtrip(&pixels, 24, 8), pixels);
    }

    #[test]
    fn roundtrip_1x1() {
        assert_eq!(roundtrip(&[42u16], 1, 1), vec![42u16]);
    }

    /// Hand-build a stream carrying a non-default LSE ID=1 preset wrapping our
    /// own scan bytes, and verify it decodes exactly.
    #[test]
    fn lse_id1_presets_honored() {
        let (w, h) = (16usize, 12usize);
        let pixels: Vec<u16> = (0..(w * h) as u32)
            .map(|i| ((i * 5) % 200) as u16)
            .collect();
        let (maxval, t1, t2, t3, reset) = (255i32, 5i32, 12i32, 40i32, 32i32);

        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&[0xFF, 0xD8]); // SOI
                                              // SOF55
        out.extend_from_slice(&[0xFF, 0xF7]);
        out.extend_from_slice(&11u16.to_be_bytes());
        out.push(8); // precision
        out.extend_from_slice(&(h as u16).to_be_bytes());
        out.extend_from_slice(&(w as u16).to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x11, 0x00]); // Nf + component spec
                                                    // LSE ID=1
        out.extend_from_slice(&[0xFF, 0xF8]);
        out.extend_from_slice(&13u16.to_be_bytes());
        out.push(1);
        for v in [maxval, t1, t2, t3, reset] {
            out.extend_from_slice(&(v as u16).to_be_bytes());
        }
        // SOS
        out.extend_from_slice(&[0xFF, 0xDA]);
        out.extend_from_slice(&8u16.to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x00, 0, 0, 0]);
        // scan encoded with the same presets
        let ctx = ContextModel::with_presets(maxval, 0, reset, Some(t1), Some(t2), Some(t3));
        encode_scan_t87(&mut out, &pixels, w, h, ctx, 0).unwrap();
        out.extend_from_slice(&[0xFF, 0xD9]); // EOI

        let (decoded, _, _) = decode(&out, w as u32, h as u32).expect("LSE decode");
        assert_eq!(decoded, pixels);
    }

    /// Build SOI + SOF55 + LSE(ID=1) + SOS carrying the given preset fields.
    /// Validation fires before scan decode, so no scan/EOI bytes are needed.
    #[allow(clippy::too_many_arguments)]
    fn lse_preset_stream(
        precision: u8,
        w: u16,
        h: u16,
        maxval: u16,
        t1: u16,
        t2: u16,
        t3: u16,
        reset: u16,
        near: u8,
    ) -> Vec<u8> {
        let mut out: Vec<u8> = vec![0xFF, 0xD8]; // SOI
        out.extend_from_slice(&[0xFF, 0xF7]); // SOF55
        out.extend_from_slice(&11u16.to_be_bytes());
        out.push(precision);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x11, 0x00]);
        out.extend_from_slice(&[0xFF, 0xF8]); // LSE ID=1
        out.extend_from_slice(&13u16.to_be_bytes());
        out.push(1);
        for v in [maxval, t1, t2, t3, reset] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&[0xFF, 0xDA]); // SOS
        out.extend_from_slice(&8u16.to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x00, near, 0, 0]);
        out
    }

    #[test]
    fn sof_zero_dimension_rejected() {
        // height = 0, width = 4 -> reject before allocation.
        let mut out: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xF7];
        out.extend_from_slice(&11u16.to_be_bytes());
        out.push(8);
        out.extend_from_slice(&0u16.to_be_bytes()); // height
        out.extend_from_slice(&4u16.to_be_bytes()); // width
        out.extend_from_slice(&[1, 1, 0x11, 0x00]);
        assert!(matches!(
            decode(&out, 4, 0),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn sof_length_must_match_component_count() {
        // Lf must be exactly 8 + 3*Nf (11 for Nf = 1). A short segment must not
        // read its fields from the next marker; a long one is malformed too.
        let mut buf = Vec::new();
        encode_with_options(&[0u16; 16], 4, 4, &EncodeOptions::default(), &mut buf).unwrap();
        let sof = buf.windows(2).position(|p| p == [0xFF, 0xF7]).unwrap();
        assert_eq!(&buf[sof + 2..sof + 4], &[0x00, 11]);
        for lf in [2u8, 5, 8, 10, 12] {
            let mut bad = buf.clone();
            bad[sof + 3] = lf;
            assert!(
                matches!(decode(&bad, 4, 4), Err(CodecError::InvalidData(_))),
                "Lf = {lf}"
            );
        }
    }

    #[test]
    fn sof_huge_dimensions_rejected_not_aborted() {
        // 65535 x 65535 would demand ~8 GiB; the pixel cap must reject it as a
        // clean Err rather than abort or OOM.
        let mut out: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xF7];
        out.extend_from_slice(&11u16.to_be_bytes());
        out.push(8);
        out.extend_from_slice(&65535u16.to_be_bytes()); // height
        out.extend_from_slice(&65535u16.to_be_bytes()); // width
        out.extend_from_slice(&[1, 1, 0x11, 0x00]);
        assert!(matches!(
            decode(&out, 65535, 65535),
            Err(CodecError::InvalidParameter {
                name: "width*height",
                ..
            })
        ));
    }

    #[test]
    fn lse_maxval_exceeds_precision_rejected() {
        // precision 8 -> MAXVAL must be <= 255; a preset MAXVAL of 65535 fails.
        let out = lse_preset_stream(8, 4, 4, 65535, 0, 0, 0, 64, 0);
        assert!(matches!(
            decode(&out, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn lse_threshold_ordering_rejected() {
        // T1 > T2 violates NEAR < T1 <= T2 <= T3 <= MAXVAL.
        let out = lse_preset_stream(8, 4, 4, 0, 100, 50, 200, 64, 0);
        assert!(matches!(
            decode(&out, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn lse_t3_exceeds_maxval_rejected() {
        // Explicit MAXVAL 200, but T3 = 250 > MAXVAL.
        let out = lse_preset_stream(8, 4, 4, 200, 5, 12, 250, 64, 0);
        assert!(matches!(
            decode(&out, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn lse_reset_below_three_except_zero_rejected() {
        let out = lse_preset_stream(8, 4, 4, 0, 0, 0, 0, 2, 0);
        assert!(matches!(
            decode(&out, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn reject_short_mapping_definition() {
        // SOI, SOF55, LSE ID=2 without width or entries.
        let mut out: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xF7];
        out.extend_from_slice(&11u16.to_be_bytes());
        out.push(8);
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&[1, 1, 0x11, 0x00]);
        out.extend_from_slice(&[0xFF, 0xF8]);
        out.extend_from_slice(&4u16.to_be_bytes());
        out.push(2); // ID=2
        out.push(0);
        assert!(matches!(
            decode(&out, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn dri_zero_interval_is_tolerated() {
        // A benign DRI segment (restart interval 0) before the scan must not
        // fail an otherwise decodable stream — CharLS accepts it. (A non-zero
        // interval that actually emits RSTn markers is still rejected by the
        // scan decoder.)
        let (w, h) = (4u32, 4u32);
        let pixels: Vec<u16> = (0..16).map(|i| i * 4).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, w, h, &EncodeOptions::default(), &mut buf).unwrap();
        let sos = buf
            .windows(2)
            .position(|p| p == [0xFF, 0xDA])
            .expect("SOS present");
        let mut with_dri = buf[..sos].to_vec();
        with_dri.extend_from_slice(&[0xFF, 0xDD, 0x00, 0x04, 0x00, 0x00]); // DRI, interval 0
        with_dri.extend_from_slice(&buf[sos..]);
        let (decoded, _, _) = decode(&with_dri, w, h).expect("benign DRI should decode");
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn fill_bytes_before_marker_tolerated() {
        // 0xFF fill bytes may precede any marker (T.81 B.1.1.2); they must be
        // skipped, not mistaken for a marker.
        let (w, h) = (4u32, 4u32);
        let pixels: Vec<u16> = (0..16).map(|i| i * 4).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, w, h, &EncodeOptions::default(), &mut buf).unwrap();
        // Two 0xFF fill bytes right after SOI, before SOF55.
        let mut filled = buf[..2].to_vec();
        filled.extend_from_slice(&[0xFF, 0xFF]);
        filled.extend_from_slice(&buf[2..]);
        let (decoded, _, _) = decode(&filled, w, h).expect("fill bytes should be skipped");
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn fill_bytes_before_eoi_tolerated() {
        // The EOI after the last scan may be preceded by 0xFF fill bytes too:
        // DCMTK's default padding of an odd-length stream is `FF FF D9`.
        let (w, h) = (4u32, 4u32);
        let pixels: Vec<u16> = (0..16).map(|i| i * 4).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, w, h, &EncodeOptions::default(), &mut buf).unwrap();
        let (scan, eoi) = buf.split_at(buf.len() - 2);
        assert_eq!(eoi, [0xFF, 0xD9]);
        for fill in 1..=3 {
            let mut filled = scan.to_vec();
            filled.extend_from_slice(&vec![0xFF; fill]);
            filled.extend_from_slice(eoi);
            let (decoded, _, _) = decode(&filled, w, h).expect("fill bytes should be skipped");
            assert_eq!(decoded, pixels, "{fill} fill byte(s), decode");
            let image = decode_image(&filled).expect("fill bytes should be skipped");
            assert_eq!(image.samples, pixels, "{fill} fill byte(s), decode_image");
        }
    }

    #[test]
    fn fill_bytes_without_eoi_rejected() {
        // A run of 0xFF fill bytes that ends the data, or that ends in a
        // marker other than EOI, is still not an EOI.
        let (w, h) = (4u32, 4u32);
        let pixels: Vec<u16> = (0..16).map(|i| i * 4).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, w, h, &EncodeOptions::default(), &mut buf).unwrap();
        let scan = &buf[..buf.len() - 2];
        for tail in [&[0xFF][..], &[0xFF, 0xFF], &[0xFF, 0xFF, 0xD8]] {
            let mut bad = scan.to_vec();
            bad.extend_from_slice(tail);
            assert!(decode(&bad, w, h).is_err(), "tail {tail:02X?}");
            assert!(decode_image(&bad).is_err(), "tail {tail:02X?}");
        }
    }

    fn encode_mono_4x4() -> (Vec<u8>, Vec<u16>) {
        let pixels: Vec<u16> = (0..16).map(|i| i * 4).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, 4, 4, &EncodeOptions::default(), &mut buf).unwrap();
        (buf, pixels)
    }

    #[test]
    fn unresolved_mapping_and_nonzero_ah_rejected() {
        // SOS: FF DA | Ls(2) | Ns | Csj | mapping | NEAR | ILV | Ah/Al.
        let (buf, _) = encode_mono_4x4();
        let sos = buf.windows(2).position(|p| p == [0xFF, 0xDA]).unwrap();
        let mut mapping = buf.clone();
        mapping[sos + 6] = 1; // non-zero mapping-table selector
        assert!(matches!(
            decode(&mapping, 4, 4),
            Err(CodecError::Unsupported(_))
        ));
        let mut point = buf.clone();
        point[sos + 9] = 0x10; // reserved Ah nibble
        assert!(matches!(
            decode(&point, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn sos_component_count_is_validated_against_the_frame() {
        // An impossible Ns (0, > 4, or more than the frame's Nf) is malformed;
        // changing Ns alone leaves the scan length inconsistent.
        let (mono, _) = encode_mono_4x4();
        let sos = mono.windows(2).position(|p| p == [0xFF, 0xDA]).unwrap();
        for ns in [0u8, 2, 5, 7] {
            let mut bad = mono.clone();
            bad[sos + 4] = ns;
            match decode(&bad, 4, 4) {
                Err(CodecError::InvalidData(m)) => assert!(m.contains("Ns = "), "{m}"),
                other => panic!("mono Ns = {ns}: {other:?}"),
            }
        }

        let planes: Vec<Vec<u16>> = (0..3).map(|c| vec![c * 40; 16]).collect();
        let rgb = build_planar_rgb(&planes, 4, 4, 8);
        let sos = rgb.windows(2).position(|p| p == [0xFF, 0xDA]).unwrap();
        let mut interleaved = rgb.clone();
        interleaved[sos + 4] = 3;
        assert!(matches!(
            decode_image(&interleaved),
            Err(CodecError::InvalidData(_))
        ));
        let mut too_many = rgb.clone();
        too_many[sos + 4] = 4;
        assert!(matches!(
            decode_image(&too_many),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn sof_sampling_and_component_mapping_validation() {
        // SOF55: FF F7 | Ls(2) | P | H(2) | W(2) | Nf | [Ci, sampling, Tq]...
        let (buf, _) = encode_mono_4x4();
        let sof = buf.windows(2).position(|p| p == [0xFF, 0xF7]).unwrap();
        let mut sub = buf.clone();
        sub[sof + 11] = 0x22; // One component is always full resolution.
        assert_eq!(decode(&sub, 4, 4).unwrap(), decode(&buf, 4, 4).unwrap());
        for invalid in [0, 0x01, 0x10, 0x51, 0x15] {
            sub[sof + 11] = invalid;
            assert!(decode(&sub, 4, 4).is_err());
        }
        let mut tq = buf.clone();
        tq[sof + 12] = 1; // per-component mapping table
        assert!(matches!(decode(&tq, 4, 4), Err(CodecError::Unsupported(_))));
    }

    /// Assemble a 3-component, planar (ILV 0) JPEG-LS stream: one SOS + scan
    /// per plane, sharing one SOF55 (Nf = 3). Lossless, default presets.
    fn build_planar_rgb(planes: &[Vec<u16>], w: usize, h: usize, precision: u8) -> Vec<u8> {
        let nf = planes.len();
        let max_val = (1i32 << precision) - 1;
        let mut out: Vec<u8> = vec![0xFF, 0xD8]; // SOI
                                                 // SOF55: Ls = 8 + 3*Nf.
        out.extend_from_slice(&[0xFF, 0xF7]);
        out.extend_from_slice(&((8 + 3 * nf) as u16).to_be_bytes());
        out.push(precision);
        out.extend_from_slice(&(h as u16).to_be_bytes());
        out.extend_from_slice(&(w as u16).to_be_bytes());
        out.push(nf as u8);
        for c in 0..nf {
            out.extend_from_slice(&[(c as u8) + 1, 0x11, 0x00]); // id, sampling 1:1, Tq 0
        }
        // One SOS + entropy scan per component (ILV 0).
        for (c, plane) in planes.iter().enumerate() {
            out.extend_from_slice(&[0xFF, 0xDA]);
            out.extend_from_slice(&8u16.to_be_bytes()); // Ls = 8 for Ns = 1
            out.push(1); // Ns = 1
            out.extend_from_slice(&[(c as u8) + 1, 0x00]); // Csj, mapping table 0
            out.extend_from_slice(&[0x00, 0x00, 0x00]); // NEAR = 0, ILV = 0, point transform 0
            let ctx = PresetParameters::default().context(max_val, 0);
            encode_scan_t87(&mut out, plane, w, h, ctx, 0).unwrap();
        }
        out.extend_from_slice(&[0xFF, 0xD9]); // EOI
        out
    }

    #[test]
    fn decode_is_grayscale_only() {
        // A well-formed 3-component stream is rejected by the grayscale-only
        // decode() entry; decode_image() handles it (next test).
        let plane: Vec<u16> = (0..16).collect();
        let s = build_planar_rgb(&[plane.clone(), plane.clone(), plane], 4, 4, 8);
        assert!(matches!(decode(&s, 4, 4), Err(CodecError::Unsupported(_))));
    }

    #[test]
    fn decode_image_rgb_planar_roundtrip() {
        let (w, h) = (5usize, 3usize);
        let n = (w * h) as u16;
        let r: Vec<u16> = (0..n).map(|i| i * 3 % 256).collect();
        let g: Vec<u16> = (0..n).map(|i| (i * 7 + 1) % 256).collect();
        let b: Vec<u16> = (0..n).map(|i| 200u16.wrapping_sub(i * 5) % 256).collect();
        let s = build_planar_rgb(&[r.clone(), g.clone(), b.clone()], w, h, 8);
        let img = decode_image(&s).expect("decode_image");
        assert_eq!((img.width, img.height), (w as u32, h as u32));
        assert_eq!(img.components, 3);
        assert_eq!(img.interleave_mode, 0);
        assert_eq!((img.near, img.bits_per_sample), (0, 8));
        // Component-planar layout: R plane, then G, then B.
        let mut expected = r;
        expected.extend_from_slice(&g);
        expected.extend_from_slice(&b);
        assert_eq!(img.samples, expected);
    }

    #[test]
    fn decode_image_mono_matches_source() {
        let (w, h) = (7u32, 5u32);
        let pixels: Vec<u16> = (0..w * h).map(|i| (i * 3 % 256) as u16).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, w, h, &EncodeOptions::default(), &mut buf).unwrap();
        let img = decode_image(&buf).expect("decode_image mono");
        assert_eq!(img.components, 1);
        assert_eq!((img.width, img.height), (w, h));
        assert_eq!(img.samples, pixels);
    }

    #[test]
    fn encode_image_roundtrips_through_decode_image() {
        // Mono.
        let mono: Vec<u16> = (0..35u16).map(|i| i * 3 % 256).collect();
        let mut buf = Vec::new();
        encode_image(&mono, 7, 5, 1, &EncodeOptions::default(), &mut buf).unwrap();
        let img = decode_image(&buf).unwrap();
        assert_eq!((img.components, img.width, img.height), (1, 7, 5));
        assert_eq!(img.samples, mono);

        // 3-component RGB.
        let (w, h) = (5u32, 3u32);
        let n = (w * h) as u16;
        let mut planar: Vec<u16> = Vec::new();
        planar.extend((0..n).map(|i| i * 3 % 256));
        planar.extend((0..n).map(|i| (i * 7 + 1) % 256));
        planar.extend((0..n).map(|i| 200u16.wrapping_sub(i * 5) % 256));
        let mut buf = Vec::new();
        encode_image(&planar, w, h, 3, &EncodeOptions::default(), &mut buf).unwrap();
        let img = decode_image(&buf).unwrap();
        assert_eq!((img.components, img.interleave_mode), (3, 0));
        assert_eq!(img.samples, planar);
    }

    #[test]
    fn precision_out_of_range_rejected() {
        for bad in [0u8, 1, 17] {
            let mut out: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xF7];
            out.extend_from_slice(&11u16.to_be_bytes());
            out.push(bad);
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&[1, 1, 0x11, 0x00]);
            assert!(
                matches!(
                    decode(&out, 4, 4),
                    Err(CodecError::InvalidParameter {
                        name: "precision",
                        ..
                    })
                ),
                "precision {bad} should be rejected"
            );
        }
    }

    #[test]
    fn truncated_scan_is_error_not_panic() {
        let pixels: Vec<u16> = (0..64).map(|i| (i * 4) as u16).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, 8, 8, &EncodeOptions::default(), &mut buf).unwrap();
        // Chop off the tail (scan + EOI) mid-stream.
        let truncated = &buf[..buf.len() - 3];
        let err = decode(truncated, 8, 8).unwrap_err();
        assert!(matches!(
            err,
            CodecError::Truncated { .. } | CodecError::InvalidData(_)
        ));
    }

    #[test]
    fn missing_eoi_rejected() {
        let pixels: Vec<u16> = (0..64).map(|i| (i * 4) as u16).collect();
        let mut buf = Vec::new();
        encode_with_options(&pixels, 8, 8, &EncodeOptions::default(), &mut buf).unwrap();
        // Replace the trailing EOI bytes with garbage.
        let n = buf.len();
        buf[n - 2] = 0x12;
        buf[n - 1] = 0x34;
        assert!(decode(&buf, 8, 8).is_err());
    }

    #[test]
    fn decode_rejects_bad_soi() {
        assert!(decode(&[0x00, 0x00, 0x00, 0x00], 1, 1).is_err());
    }

    #[test]
    fn t87_differs_from_legacy_bytes() {
        let pixels: Vec<u16> = (0..64).map(|i| (i * 4 % 256) as u16).collect();
        let mut t87 = Vec::new();
        encode_with_options(&pixels, 8, 8, &EncodeOptions::default(), &mut t87).unwrap();
        let mut legacy = Vec::new();
        let opts = EncodeOptions {
            near: 0,
            profile: Profile::LegacyGo,
            precision: None,
            ..Default::default()
        };
        encode_with_options(&pixels, 8, 8, &opts, &mut legacy).unwrap();
        assert_ne!(t87, legacy, "default profile must differ from legacy bytes");
        // Only the legacy decoder depends on the feature.
        let d1 = decode_with_options(&t87, 8, 8, &DecodeOptions::default())
            .unwrap()
            .0;
        assert_eq!(d1, pixels);
        let d2 = decode_with_options(
            &legacy,
            8,
            8,
            &DecodeOptions {
                profile: Profile::LegacyGo,
            },
        );
        #[cfg(feature = "legacy-decode")]
        assert_eq!(d2.unwrap().0, pixels);
        #[cfg(not(feature = "legacy-decode"))]
        assert!(matches!(d2, Err(CodecError::Unsupported(_))));
    }
}
