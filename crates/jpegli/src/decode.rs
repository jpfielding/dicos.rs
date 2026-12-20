//! Full JPEG Lossless decoding pipeline.
//!
//! Parses a complete JPEG Lossless bitstream (SOI through EOI), extracting
//! the frame header (SOF3), Huffman table (DHT), and scan parameters (SOS),
//! then decodes the entropy-coded scan data using DPCM prediction.

use std::io::{self, Cursor, Read};

use crate::error::CodecError;

use crate::huffman::HuffmanTable;
use crate::{scan, Component, ScanSpec};

// ---------------------------------------------------------------------------
// JPEG markers
// ---------------------------------------------------------------------------

const MARKER_SOI: u16 = 0xFFD8;
const MARKER_EOI: u16 = 0xFFD9;
const MARKER_SOF3: u16 = 0xFFC3;
const MARKER_DHT: u16 = 0xFFC4;
const MARKER_SOS: u16 = 0xFFDA;
const MARKER_DNL: u16 = 0xFFDC;
const MARKER_DRI: u16 = 0xFFDD;

/// Hard cap on the number of pixels a single decode will allocate for.
/// Guards against attacker-controlled (or corrupted) SOF3 dimensions forcing
/// an unbounded allocation in `scan::decode_scan`; matches jpegrle's /
/// jpeg2k's image-area cap.
const MAX_PIXELS: usize = 1 << 28;

// ---------------------------------------------------------------------------
// Decoder state
// ---------------------------------------------------------------------------

/// Internal decoder state accumulated while parsing JPEG markers.
struct Decoder {
    options: DecodeOptions,
    valid: Option<Vec<Vec<bool>>>,
    incomplete: bool,
    precision: u8,
    output_bits: u8,
    packed_rgb: bool,
    region: Option<Region>,
    height: u16,
    width: u16,
    ids: Vec<u8>,
    sampling: Vec<(u8, u8)>,
    scan: Vec<(usize, usize)>,
    dc_tables: [Option<HuffmanTable>; 4],
    defined: [bool; 4],
    inherited: [bool; 4],
    predictor: u8,
    point_transform: u8,
    restart_interval: u16,
}

impl Decoder {
    fn new() -> Self {
        Self {
            options: DecodeOptions::default(),
            valid: None,
            incomplete: false,
            precision: 0,
            output_bits: 16,
            packed_rgb: false,
            region: None,
            height: 0,
            width: 0,
            ids: Vec::new(),
            sampling: Vec::new(),
            scan: Vec::new(),
            dc_tables: [None, None, None, None],
            defined: [false; 4],
            inherited: [false; 4],
            predictor: 1,
            point_transform: 0,
            restart_interval: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Decode a JPEG Lossless compressed bitstream into a 16-bit grayscale pixel buffer.
///
/// The `width` and `height` parameters are used for validation against the
/// dimensions encoded in SOF3 or DNL. The actual dimensions come
/// from the JPEG data itself.
///
/// Returns `(pixels, width, height)` where pixels is a row-major `Vec<u16>`.
pub fn decode(data: &[u8], width: u32, height: u32) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let mut planes = decode_components(data, width, height, Some(1), false)?.planes;
    Ok((planes.remove(0).samples, width, height))
}

/// Like [`decode`], requiring first-order prediction (DICOM Process 14 SV1).
pub fn decode_sv1(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let mut planes = decode_components(data, width, height, Some(1), true)?.planes;
    Ok((planes.remove(0).samples, width, height))
}

/// Decode three components in frame order. Lower-resolution components use
/// nearest sample replication. Color space conversion is up to the caller.
pub fn decode_rgb(data: &[u8], width: u32, height: u32) -> Result<Vec<[u16; 3]>, CodecError> {
    decode_color(data, width, height, false)
}

/// Like [`decode_rgb`], requiring predictor 1 in every scan (DICOM Process 14 SV1).
pub fn decode_rgb_sv1(data: &[u8], width: u32, height: u32) -> Result<Vec<[u16; 3]>, CodecError> {
    decode_color(data, width, height, true)
}

fn decode_color(
    data: &[u8],
    width: u32,
    height: u32,
    sv1: bool,
) -> Result<Vec<[u16; 3]>, CodecError> {
    let planes = decode_components(data, width, height, Some(3), sv1)?.planes;
    let (w, h) = (width as usize, height as usize);
    let mut pixels = vec![[0; 3]; w * h];
    interleave(
        &planes,
        Region::full(width, height),
        pixels.as_flattened_mut(),
        3 * w,
        None,
    );
    Ok(pixels)
}

/// Decode full-resolution interleaved samples in SOF3 component order.
/// `stride` counts u16 samples between row starts, including any padding.
/// The last row needs only `width * components` samples. Padding and trailing
/// storage remain unchanged, as does the entire destination on error.
/// Native planes are decoded first, then sampled directly into the output
/// with nearest sample replication and no color conversion.
pub fn decode_into(
    data: &[u8],
    width: u32,
    height: u32,
    components: usize,
    output: &mut [u16],
    stride: usize,
) -> Result<(), CodecError> {
    decode_strided(
        data,
        (width, height),
        Region::full(width, height),
        components,
        output,
        stride,
        DecodeOptions::default(),
    )
}

/// Like [decode_into], requiring predictor 1 in every scan.
pub fn decode_sv1_into(
    data: &[u8],
    width: u32,
    height: u32,
    components: usize,
    output: &mut [u16],
    stride: usize,
) -> Result<(), CodecError> {
    decode_strided(
        data,
        (width, height),
        Region::full(width, height),
        components,
        output,
        stride,
        DecodeOptions::sv1_defaults(),
    )
}

/// Like [decode_into] for 2–8 bit frames. The stride counts bytes.
/// Samples retain their original range. Wider frames leave the buffer unchanged.
pub fn decode_into_u8(
    data: &[u8],
    width: u32,
    height: u32,
    components: usize,
    output: &mut [u8],
    stride: usize,
) -> Result<(), CodecError> {
    decode_strided(
        data,
        (width, height),
        Region::full(width, height),
        components,
        output,
        stride,
        DecodeOptions::default(),
    )
}

/// Like [decode_into_u8], requiring predictor 1 in every scan.
pub fn decode_sv1_into_u8(
    data: &[u8],
    width: u32,
    height: u32,
    components: usize,
    output: &mut [u8],
    stride: usize,
) -> Result<(), CodecError> {
    decode_strided(
        data,
        (width, height),
        Region::full(width, height),
        components,
        output,
        stride,
        DecodeOptions::sv1_defaults(),
    )
}

/// Nonempty rectangle in full-resolution frame coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    // Preserve the sample-center phase of the original frame.
    fn native(self, (h, v): (u8, u8), (mx, my): (usize, usize)) -> Self {
        let axis = |start: u32, len: u32, factor: u8, max: usize| {
            let sample = |x: u32| (2 * x + 1) * u32::from(factor) / (2 * max as u32);
            let first = sample(start);
            // Include the trailing partial sample so a full-frame window
            // uses the native SOF3 pitch even for fractional sampling.
            let end = ((start + len) * u32::from(factor)).div_ceil(max as u32);
            (first, end - first)
        };
        let (x, width) = axis(self.x, self.width, h, mx);
        let (y, height) = axis(self.y, self.height, v, my);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Decode a rectangle into interleaved samples as in [decode_into].
/// Dimensions describe the source. All scans are decoded, retaining only
/// the selected native samples plus prediction rows. Errors leave output unchanged.
pub fn decode_region_into(
    data: &[u8],
    dimensions: (u32, u32),
    region: Region,
    components: usize,
    output: &mut [u16],
    stride: usize,
) -> Result<(), CodecError> {
    DecodeOptions::default()
        .decode_region_into(data, dimensions, region, components, output, stride)
}

/// Like [decode_region_into], requiring predictor 1 throughout.
pub fn decode_sv1_region_into(
    data: &[u8],
    dimensions: (u32, u32),
    region: Region,
    components: usize,
    output: &mut [u16],
    stride: usize,
) -> Result<(), CodecError> {
    DecodeOptions::sv1_defaults()
        .decode_region_into(data, dimensions, region, components, output, stride)
}

/// Decode a rectangle into interleaved samples as in [decode_into].
/// Dimensions describe the source. All scans are decoded, retaining only
/// the selected native samples plus prediction rows. Errors leave output unchanged.
/// Accepts 2–8-bit frames and a byte stride.
pub fn decode_region_into_u8(
    data: &[u8],
    dimensions: (u32, u32),
    region: Region,
    components: usize,
    output: &mut [u8],
    stride: usize,
) -> Result<(), CodecError> {
    DecodeOptions::default()
        .decode_region_into_u8(data, dimensions, region, components, output, stride)
}

/// Like [decode_region_into], requiring predictor 1 throughout.
/// Accepts 2–8-bit frames and a byte stride.
pub fn decode_sv1_region_into_u8(
    data: &[u8],
    dimensions: (u32, u32),
    region: Region,
    components: usize,
    output: &mut [u8],
    stride: usize,
) -> Result<(), CodecError> {
    DecodeOptions::sv1_defaults()
        .decode_region_into_u8(data, dimensions, region, components, output, stride)
}

impl DecodeOptions {
    fn sv1_defaults() -> Self {
        Self {
            require_sv1: true,
            ..Self::default()
        }
    }

    /// Like [decode_region_into] with these settings. Limits apply to
    /// the full source, including samples outside the selected rectangle.
    pub fn decode_region_into(
        &self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Region,
        components: usize,
        output: &mut [u16],
        stride: usize,
    ) -> Result<(), CodecError> {
        decode_strided(data, dimensions, region, components, output, stride, *self)
    }

    /// Like [crate::PackedRgb::decode_into] with these settings.
    /// Source limits apply before cropping or expanding to packed RGB.
    pub fn decode_packed_into(
        &self,
        layout: crate::PackedRgb,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u16],
    ) -> Result<(), CodecError> {
        layout.decode_packed(data, dimensions, region, output, *self)
    }

    /// Like [decode_region_into_u8] with these settings. Limits apply to
    /// the full source, including samples outside the selected rectangle.
    pub fn decode_region_into_u8(
        &self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Region,
        components: usize,
        output: &mut [u8],
        stride: usize,
    ) -> Result<(), CodecError> {
        decode_strided(data, dimensions, region, components, output, stride, *self)
    }

    /// Like [crate::PackedRgb::decode_into_u8] with these settings.
    /// Source limits apply before cropping or expanding to packed RGB.
    pub fn decode_packed_into_u8(
        &self,
        layout: crate::PackedRgb,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u8],
    ) -> Result<(), CodecError> {
        layout.decode_packed(data, dimensions, region, output, *self)
    }
}

trait OutputSample: Sized {
    const BITS: u8;
    fn sample(value: u16) -> Self;
}

impl OutputSample for u16 {
    const BITS: u8 = 16;
    fn sample(value: u16) -> Self {
        value
    }
}

impl OutputSample for u8 {
    const BITS: u8 = 8;
    fn sample(value: u16) -> Self {
        value as u8
    }
}

fn output_len<T>(w: usize, h: usize, components: usize, stride: usize) -> Option<usize> {
    let len = crate::strided_len(w, h, components, stride)?;
    std::alloc::Layout::array::<T>(len).ok()?;
    (w * components <= MAX_PIXELS / h).then_some(len)
}

impl crate::PackedRgb {
    /// Decode RGB in frame order or replicate a grayscale plane, without
    /// color conversion. Pass full frame dimensions and an optional crop.
    /// Alpha is opaque at the encoded precision. Padding is preserved and
    /// errors leave the destination untouched.
    pub fn decode_into(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u16],
    ) -> Result<(), CodecError> {
        self.decode_packed(data, dimensions, region, output, DecodeOptions::default())
    }

    /// Like [Self::decode_into], requiring predictor 1 in every scan.
    pub fn decode_sv1_into(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u16],
    ) -> Result<(), CodecError> {
        self.decode_packed(
            data,
            dimensions,
            region,
            output,
            DecodeOptions::sv1_defaults(),
        )
    }

    /// Like [Self::decode_into] for 2–8 bit frames, with a byte stride.
    pub fn decode_into_u8(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u8],
    ) -> Result<(), CodecError> {
        self.decode_packed(data, dimensions, region, output, DecodeOptions::default())
    }

    /// Like [Self::decode_into_u8], requiring predictor 1 in every scan.
    pub fn decode_sv1_into_u8(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<Region>,
        output: &mut [u8],
    ) -> Result<(), CodecError> {
        self.decode_packed(
            data,
            dimensions,
            region,
            output,
            DecodeOptions::sv1_defaults(),
        )
    }

    fn decode_packed<T: OutputSample>(
        self,
        data: &[u8],
        (width, height): (u32, u32),
        region: Option<Region>,
        output: &mut [T],
        options: DecodeOptions,
    ) -> Result<(), CodecError> {
        let region = region.unwrap_or_else(|| Region::full(width, height));
        let stride = self.checked_stride(region.width, region.height, output.len())?;
        let image = decode_output::<T>(data, (width, height), region, None, options)?;
        let opaque = u16::MAX >> (16 - image.precision);
        interleave(&image.planes, region, output, stride, Some((self, opaque)));
        Ok(())
    }
}

fn decode_strided<T: OutputSample>(
    data: &[u8],
    (width, height): (u32, u32),
    region: Region,
    components: usize,
    output: &mut [T],
    stride: usize,
    options: DecodeOptions,
) -> Result<(), CodecError> {
    let invalid = || {
        CodecError::InvalidData("invalid JPEG output dimensions, stride or buffer length".into())
    };
    let (w, h) = (region.width as usize, region.height as usize);
    let len = output_len::<T>(w, h, components, stride).ok_or_else(invalid)?;
    let output = output.get_mut(..len).ok_or_else(invalid)?;
    let image = decode_output::<T>(data, (width, height), region, Some(components), options)?;
    interleave(&image.planes, region, output, stride, None);
    Ok(())
}

fn decode_output<T: OutputSample>(
    data: &[u8],
    (width, height): (u32, u32),
    region: Region,
    components: Option<usize>,
    options: DecodeOptions,
) -> Result<DecodedImage, CodecError> {
    if region.width > width.saturating_sub(region.x)
        || region.height > height.saturating_sub(region.y)
    {
        return Err(CodecError::InvalidData("JPEG region outside frame".into()));
    }
    let mut decoder = Decoder::new();
    decoder.options = options;
    decoder.output_bits = T::BITS;
    decoder.packed_rgb = components.is_none();
    decoder.region = (region != Region::full(width, height)).then_some(region);
    decode_stream(data, width, height, components, &mut decoder, None)
}

fn interleave<T: OutputSample>(
    planes: &[Component],
    region: Region,
    output: &mut [T],
    stride: usize,
    packed: Option<(crate::PackedRgb, u16)>,
) {
    let w = region.width as usize;
    let h = region.height as usize;
    let channels = packed.map_or(planes.len(), |(layout, _)| layout.format.channels());
    let offsets = packed.map(|(layout, _)| layout.format.rgb_offsets());
    if let Some((layout, opaque)) = packed.filter(|_| channels == 4) {
        let alpha = if layout.format.rgb_offsets().contains(&0) {
            3
        } else {
            0
        };
        for row in output.chunks_mut(stride).take(h) {
            for pixel in row[..w * channels].chunks_exact_mut(channels) {
                pixel[alpha] = T::sample(opaque);
            }
        }
    }
    let max_h = planes.iter().map(|p| p.sampling.0 as usize).max().unwrap();
    let max_v = planes.iter().map(|p| p.sampling.1 as usize).max().unwrap();
    for lane in 0..if packed.is_some() { 3 } else { planes.len() } {
        let plane = &planes[if planes.len() == 1 { 0 } else { lane }];
        let c = offsets.map_or(lane, |rgb| rgb[lane]);
        let (sx, sy) = (plane.sampling.0 as usize, plane.sampling.1 as usize);
        let native = region.native(plane.sampling, (max_h, max_v));
        let pitch = native.width as usize;
        for y in 0..h {
            let offset =
                packed.map_or_else(|| y * stride, |(layout, _)| layout.row_start(y, h, stride));
            let row = &mut output[offset..offset + w * channels];
            let start =
                ((2 * (y + region.y as usize) + 1) * sy / (2 * max_v) - native.y as usize) * pitch;
            let samples = &plane.samples[start..start + pitch];
            if channels == 1 {
                for (out, &value) in row.iter_mut().zip(samples) {
                    *out = T::sample(value);
                }
            } else if sx == max_h {
                for (pixel, &value) in row.chunks_exact_mut(channels).zip(samples) {
                    pixel[c] = T::sample(value);
                }
            } else {
                for (x, pixel) in row.chunks_exact_mut(channels).enumerate() {
                    pixel[c] = T::sample(
                        samples[(2 * (x + region.x as usize) + 1) * sx / (2 * max_h)
                            - native.x as usize],
                    );
                }
            }
        }
    }
}

/// Decode native component planes in SOF3 order, without upsampling.
pub fn decode_planes(data: &[u8], width: u32, height: u32) -> Result<Vec<Component>, CodecError> {
    Ok(decode_image(data, width, height)?.planes)
}

/// Decode native planes, requiring predictor 1 in every scan.
pub fn decode_planes_sv1(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Component>, CodecError> {
    Ok(decode_image_sv1(data, width, height)?.planes)
}

/// Native planes in frame order and their coding settings in scan order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub planes: Vec<Component>,
    pub precision: u8,
    pub scans: Vec<ScanSpec>,
}

/// DC definitions and component selectors in effect at one scan header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanTables {
    pub tables: HuffmanTables,
    pub selectors: Vec<u8>,
}

/// Source limits and compatibility settings for JPEG Lossless.
/// Leave both legacy flags disabled for ordinary streams. These encodings cannot be
/// reliably detected, and a wrong setting can silently change samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodeOptions {
    /// Require predictor 1 at each encountered scan, including previews.
    /// Explicit SV1 entry points enforce this regardless of this setting.
    pub require_sv1: bool,
    /// Maximum source width times resolved height. Zero adds no limit.
    pub max_pixels: u64,
    /// Maximum total native samples across all components, after sampling
    /// and rounding each plane. Zero retains the built-in 2^28 sample limit.
    /// Larger settings cannot raise that limit.
    pub max_samples: u64,
    /// Treat neighbors as signed 16-bit words in predictors 4–7 (DCMTK +w6).
    pub predictor_overflow: bool,
    /// Recover extra category-16 payloads from Cornell encoders (DCMTK +wc).
    pub cornell: bool,
}

/// Native samples recovered from a possibly truncated entropy stream.
#[derive(Debug)]
pub struct Preview {
    /// Only scans reached by the decoder are listed. Missing samples are zero.
    pub image: DecodedImage,
    /// One mask per native component in the same order and shape as its samples.
    /// A set entry means decoding produced a sample, not that it was verified.
    pub valid: Vec<Vec<bool>>,
    /// An entropy scan or the sequence of component scans ended prematurely.
    pub incomplete: bool,
}

impl DecodeOptions {
    /// Decode a preview up to physical EOF in entropy data or between scans.
    /// A damaged interval can resume at the next correctly numbered restart
    /// marker. Invalid headers and restart order still fail. Inspect [Preview::valid]
    /// before displaying the result. Use [Self::decode_image] for exact reads.
    pub fn decode_preview(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Preview, CodecError> {
        let mut decoder = Decoder {
            options: *self,
            valid: Some(Vec::new()),
            ..Decoder::new()
        };
        let image = decode_stream(data, width, height, None, &mut decoder, None)?;
        Ok(Preview {
            image,
            valid: decoder.valid.unwrap_or_default(),
            incomplete: decoder.incomplete,
        })
    }

    /// Like [Self::decode_preview], requiring predictor 1 in every encountered scan.
    pub fn decode_preview_sv1(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Preview, CodecError> {
        Self {
            require_sv1: true,
            ..*self
        }
        .decode_preview(data, width, height)
    }

    /// Like [decode_image], with explicit limits and compatibility settings.
    pub fn decode_image(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        let mut decoder = Decoder {
            options: *self,
            ..Decoder::new()
        };
        decode_stream(data, width, height, None, &mut decoder, None)
    }

    /// Like [Self::decode_image], requiring predictor 1 in every encountered scan.
    pub fn decode_image_sv1(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        Self {
            require_sv1: true,
            ..*self
        }
        .decode_image(data, width, height)
    }
}

/// Decode native planes and report the settings used for each scan.
/// Point transforms are reversed by restoring discarded bits as zeros.
pub fn decode_image(data: &[u8], width: u32, height: u32) -> Result<DecodedImage, CodecError> {
    decode_components(data, width, height, None, false)
}

/// Decode native planes and scan settings, requiring predictor 1 in every scan.
pub fn decode_image_sv1(data: &[u8], width: u32, height: u32) -> Result<DecodedImage, CodecError> {
    decode_components(data, width, height, None, true)
}

/// JPEG Lossless DC tables retained across abbreviated streams (T.81 B.4–B.5).
///
/// Create one table set per independent sequence. A successful installation
/// or image decode replaces only the destinations it defines. Failed operations
/// leave the previous tables intact.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HuffmanTables {
    pub(crate) dc: [Option<HuffmanTable>; 4],
}

impl HuffmanTables {
    /// Install a standalone SOI ... EOI table-specification stream.
    /// Quantization, AC, comment and application segments are skipped.
    pub fn install(&mut self, data: &[u8]) -> Result<(), CodecError> {
        let mut input = data;
        if read_marker(&mut input)? != MARKER_SOI {
            return Err(CodecError::InvalidData("missing table stream SOI".into()));
        }
        let mut dec = Decoder::new();
        dec.dc_tables.clone_from(&self.dc);
        loop {
            match read_marker(&mut input)? {
                MARKER_DHT => parse_dht(&mut input, &mut dec)?,
                0xffdb | 0xffe0..=0xffef | 0xfffe => skip_marker_data(&mut input)?,
                MARKER_EOI if input.is_empty() => {
                    self.dc = dec.dc_tables;
                    return Ok(());
                }
                _ => return Err(CodecError::InvalidData("invalid JPEG table stream".into())),
            }
        }
    }

    /// Make an abbreviated image self-contained without recompressing its scans.
    ///
    /// Decodes once for validation and inserts only DC destinations needed
    /// before their first in-image definition. Leading metadata, later table
    /// changes and entropy bytes are preserved. The installed tables stay unchanged.
    pub fn join_image(&self, data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, CodecError> {
        self.join_image_with_options(data, width, height, DecodeOptions::default())
    }

    /// Like [Self::join_image] with limits and predictor checks during validation.
    pub fn join_image_with_options(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
        options: DecodeOptions,
    ) -> Result<Vec<u8>, CodecError> {
        let offset = crate::markers::walk(data, |_, _| {})?;
        let mut dec = Decoder {
            options,
            ..Decoder::new()
        };
        dec.dc_tables.clone_from(&self.dc);
        decode_stream(data, width, height, None, &mut dec, None)?;
        if !dec.inherited.contains(&true) {
            return Ok(data.to_vec());
        }
        let required = std::array::from_fn(|i| self.dc[i].as_ref().filter(|_| dec.inherited[i]));
        let mut out = Vec::new();
        out.extend_from_slice(&data[..offset]);
        crate::huffman::write_dht(&mut out, required)?;
        out.extend_from_slice(&data[offset..]);
        Ok(out)
    }

    /// Decode complete or abbreviated image data using the installed tables.
    /// In-stream DHT definitions apply to this image and subsequent calls.
    pub fn decode_image(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_image_with_options(data, width, height, DecodeOptions::default())
    }

    /// Decode with installed tables, source limits and explicit compatibility settings.
    /// Failure leaves the previous tables intact.
    pub fn decode_image_with_options(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        options: DecodeOptions,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_with_tables(data, width, height, options, None)
    }

    /// Decode a complete or abbreviated image, requiring predictor 1 in every scan.
    /// A rejected scan leaves all installed destinations unchanged.
    pub fn decode_image_sv1(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_image_sv1_with_options(data, width, height, DecodeOptions::default())
    }

    /// Like [Self::decode_image_with_options], requiring predictor 1 in every scan.
    pub fn decode_image_sv1_with_options(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        options: DecodeOptions,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_with_tables(
            data,
            width,
            height,
            DecodeOptions {
                require_sv1: true,
                ..options
            },
            None,
        )
    }

    /// Decode and retain the DC table state at each SOS in scan order.
    /// Ordinary decoding avoids cloning tables for every scan.
    pub fn decode_image_with_history(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(DecodedImage, Vec<ScanTables>), CodecError> {
        self.decode_image_with_history_and_options(data, width, height, DecodeOptions::default())
    }

    /// Like [Self::decode_image_with_history], requiring predictor 1 in every scan.
    /// An error leaves the installed tables unchanged.
    pub fn decode_image_sv1_with_history(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(DecodedImage, Vec<ScanTables>), CodecError> {
        self.decode_image_with_history_and_options(
            data,
            width,
            height,
            DecodeOptions::sv1_defaults(),
        )
    }

    /// Like [Self::decode_image_with_history] with source limits and predictor checks.
    pub fn decode_image_with_history_and_options(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        options: DecodeOptions,
    ) -> Result<(DecodedImage, Vec<ScanTables>), CodecError> {
        let mut history = Vec::new();
        let image = self.decode_with_tables(data, width, height, options, Some(&mut history))?;
        Ok((image, history))
    }

    fn decode_with_tables(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        options: DecodeOptions,
        history: Option<&mut Vec<ScanTables>>,
    ) -> Result<DecodedImage, CodecError> {
        let mut dec = Decoder {
            options,
            ..Decoder::new()
        };
        dec.dc_tables.clone_from(&self.dc);
        let image = decode_stream(data, width, height, None, &mut dec, history)?;
        self.dc = dec.dc_tables;
        Ok(image)
    }
}

fn decode_components(
    data: &[u8],
    width: u32,
    height: u32,
    expected: Option<usize>,
    sv1: bool,
) -> Result<DecodedImage, CodecError> {
    let mut decoder = Decoder::new();
    decoder.options.require_sv1 = sv1;
    decode_stream(data, width, height, expected, &mut decoder, None)
}

/// Frame metadata available through the first SOS, without decoding pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub width: u16,
    /// SOF3 height. A later DNL marker can supply or override this value.
    pub height: u16,
    pub precision: u8,
    /// Component IDs in frame order.
    pub component_ids: Vec<u8>,
    /// Horizontal and vertical sampling factors in frame order.
    pub sampling: Vec<(u8, u8)>,
}

impl Header {
    /// Minimum number of interleaved u16 samples for [decode_into], given a
    /// stride in samples. The final row needs no trailing padding. Returns
    /// None for deferred height, invalid geometry, insufficient stride,
    /// unrepresentable slice lengths or frames over the output sample limit.
    /// Uses the SOF3 dimensions before any later DNL override.
    pub fn output_len(&self, stride: usize) -> Option<usize> {
        self.len_for::<u16>(stride)
    }

    /// Like [Self::output_len] for [decode_into_u8]. Both stride and length
    /// count bytes. Returns None for precision above eight bits.
    pub fn output_len_u8(&self, stride: usize) -> Option<usize> {
        self.len_for::<u8>(stride)
    }

    fn len_for<T: OutputSample>(&self, stride: usize) -> Option<usize> {
        if !(2..=T::BITS).contains(&self.precision) {
            return None;
        }
        output_len::<T>(
            self.width.into(),
            self.height.into(),
            self.component_ids.len(),
            stride,
        )
    }
}

/// Read through the first scan header. Entropy data, later scans and EOI
/// are neither required nor validated. A zero height awaits a DNL marker.
pub fn read_header(data: &[u8]) -> Result<Header, CodecError> {
    let mut cursor = Cursor::new(data);
    let mut dec = Decoder::new();
    read_soi(&mut cursor)?;
    read_scan_header(&mut cursor, &mut dec, None)?;
    Ok(Header {
        width: dec.width,
        height: dec.height,
        precision: dec.precision,
        component_ids: dec.ids,
        sampling: dec.sampling,
    })
}

fn read_soi(cursor: &mut impl Read) -> Result<(), CodecError> {
    // Read SOI
    let marker = read_marker(cursor)?;
    if marker != MARKER_SOI {
        return Err(CodecError::InvalidData(format!(
            "expected SOI marker 0xFFD8, got 0x{marker:04X}"
        )));
    }

    Ok(())
}

fn read_scan_header(
    cursor: &mut impl Read,
    dec: &mut Decoder,
    expected: Option<usize>,
) -> Result<(), CodecError> {
    // Parse markers until SOS
    loop {
        let marker = read_marker(cursor)?;
        match marker {
            MARKER_SOF3 if dec.precision != 0 => {
                return Err(CodecError::InvalidData("duplicate SOF3 marker".into()));
            }
            MARKER_SOF3 => parse_sof3(cursor, dec, expected)?,
            MARKER_DHT => parse_dht(cursor, dec)?,
            MARKER_SOS => {
                dec.scan.clear();
                parse_sos(cursor, dec)?;
                return Ok(());
            }
            MARKER_DNL => return Err(CodecError::InvalidData("misplaced DNL".into())),
            MARKER_DRI => parse_dri(cursor, dec)?,
            MARKER_EOI => {
                return Err(CodecError::InvalidData(
                    "unexpected EOI before scan data".into(),
                ));
            }
            m if (0xFFE0..=0xFFEF).contains(&m) => {
                // APP markers: skip
                skip_marker_data(cursor)?;
            }
            m if (0xFFC0..=0xFFCF).contains(&m) => {
                return Err(CodecError::Unsupported(format!(
                    "unsupported SOF marker: 0x{m:04X}"
                )));
            }
            0xFFFE => {
                // COM marker: skip
                skip_marker_data(cursor)?;
            }
            _ => {
                // Unknown marker: skip its data
                skip_marker_data(cursor)?;
            }
        }
    }
}

fn decode_stream(
    data: &[u8],
    width: u32,
    height: u32,
    expected: Option<usize>,
    dec: &mut Decoder,
    mut history: Option<&mut Vec<ScanTables>>,
) -> Result<DecodedImage, CodecError> {
    let mut cursor = Cursor::new(data);

    read_soi(&mut cursor)?;
    let mut planes = Vec::new();
    let mut scans = Vec::new();
    let mut seen = [false; 256];
    let mut grids = Vec::new();
    let mut windows = Vec::new();
    loop {
        if dec.valid.is_some() && !planes.is_empty() && cursor.position() == data.len() as u64 {
            dec.incomplete = true;
            return Ok(DecodedImage {
                planes,
                precision: dec.precision,
                scans,
            });
        }
        read_scan_header(&mut cursor, dec, expected)?;
        if dec.options.require_sv1 && dec.predictor != 1 {
            return Err(CodecError::InvalidData(format!(
                "SV1 requires predictor 1, found {} in scan {}",
                dec.predictor,
                scans.len() + 1
            )));
        }
        for &(channel, _) in &dec.scan {
            if std::mem::replace(&mut seen[channel], true) {
                return Err(CodecError::InvalidData(
                    "component repeated across scans".into(),
                ));
            }
        }
        // T.81 B.2.5 allows DNL to redefine even a nonzero SOF3 height.
        // Only search the entropy stream if SOF3 cannot validate the caller's
        // height. Confirm the segment at the decoded scan boundary below.
        let first_scan = planes.is_empty();
        let needs_dnl = first_scan && (dec.height == 0 || u32::from(dec.height) != height);
        if needs_dnl {
            let entropy = &data[cursor.position() as usize..];
            if let Some(offset) = entropy
                .windows(2)
                .position(|b| b[0] == 0xff && !matches!(b[1], 0x00 | 0xff | 0xd0..=0xd7))
            {
                if let Some((lines, _)) = dnl_height(&entropy[offset..])? {
                    dec.height = lines;
                }
            }
            if dec.height == 0 {
                return Err(CodecError::InvalidData("missing DNL".into()));
            }
        }

        // Validate dimensions
        let jpeg_w = dec.width as u32;
        let jpeg_h = dec.height as u32;
        if jpeg_w != width || jpeg_h != height {
            return Err(CodecError::DimensionMismatch {
                expected: (width as usize).saturating_mul(height as usize),
                actual: (jpeg_w as usize) * (jpeg_h as usize),
            });
        }

        if first_scan {
            let pixels = u64::from(width) * u64::from(height);
            if dec.options.max_pixels != 0 && pixels > dec.options.max_pixels {
                return Err(CodecError::InvalidParameter {
                    name: "width*height",
                    value: pixels as i64,
                    allowed: "at most max_pixels source pixels",
                });
            }
            grids = scan::grids(width as usize, height as usize, &dec.sampling)?;
            // Bound native storage and the expanded RGB output separately.
            let native: u64 = grids.iter().map(|g| g.width as u64 * g.height as u64).sum();
            if dec.options.max_samples != 0 && native > dec.options.max_samples {
                return Err(CodecError::InvalidParameter {
                    name: "native samples",
                    value: native as i64,
                    allowed: "at most max_samples native samples",
                });
            }
            let samples = if expected == Some(3) || dec.packed_rgb {
                pixels * 3
            } else {
                native
            };
            if samples > MAX_PIXELS as u64 {
                return Err(CodecError::InvalidParameter {
                    name: "width*height",
                    value: samples as i64,
                    allowed: "at most 268435456 decoded samples",
                });
            }
        }
        let layout = scan::Layout::new(&grids, dec.scan.iter().map(|&(c, _)| c))?;
        let tables = dec
            .scan
            .iter()
            .map(|&(_, t)| {
                let ht = dec.dc_tables[t]
                    .as_ref()
                    .ok_or_else(|| CodecError::InvalidData("missing Huffman table".into()))?;
                Ok(ht)
            })
            .collect::<Result<Vec<_>, CodecError>>()?;

        let restart_interval = dec.restart_interval as usize;
        if restart_interval % layout.columns != 0 {
            return Err(CodecError::InvalidData(format!(
                "restart interval {restart_interval} is not a multiple of MCU row width {} (H.1.1)",
                layout.columns
            )));
        }
        if let Some(log) = history.as_deref_mut() {
            log.push(ScanTables {
                tables: HuffmanTables {
                    dc: dec.dc_tables.clone(),
                },
                selectors: dec.scan.iter().map(|&(_, t)| t as u8).collect(),
            });
        }
        scans.push(ScanSpec {
            components: dec.scan.iter().map(|&(c, _)| c).collect(),
            predictor: dec.predictor,
            point_transform: dec.point_transform,
            restart_interval_rows: (restart_interval / layout.columns) as u16,
        });
        if first_scan {
            if let Some(region) = dec.region {
                let max = dec.sampling.iter().fold((1, 1), |(x, y), &(h, v)| {
                    (x.max(h as usize), y.max(v as usize))
                });
                windows = dec
                    .sampling
                    .iter()
                    .map(|&f| region.native(f, max))
                    .collect();
            }
            planes = grids
                .iter()
                .enumerate()
                .map(|(i, g)| Component {
                    id: dec.ids[i],
                    sampling: dec.sampling[i],
                    samples: vec![
                        0;
                        windows
                            .get(i)
                            .map_or(g.width * g.height, |r| r.width as usize
                                * r.height as usize)
                    ],
                })
                .collect();
        }
        if first_scan {
            if let Some(valid) = &mut dec.valid {
                valid.extend(planes.iter().map(|p| vec![false; p.samples.len()]));
            }
        }
        let scan_start = cursor.position() as usize;
        let recovery = dec.valid.is_some().then_some(&mut dec.incomplete);
        let pending = scan::decode_components(
            &mut cursor,
            |c, index, value| {
                let dst = if let Some(r) = windows.get(c) {
                    let pitch = grids[c].width;
                    let x = (index % pitch).wrapping_sub(r.x as usize);
                    let y = (index / pitch).wrapping_sub(r.y as usize);
                    if x >= r.width as usize || y >= r.height as usize {
                        return;
                    }
                    y * r.width as usize + x
                } else {
                    index
                };
                planes[c].samples[dst] = value;
                if let Some(valid) = &mut dec.valid {
                    valid[c][dst] = true;
                }
            },
            &tables,
            &layout,
            dec.precision,
            dec.predictor,
            dec.point_transform,
            restart_interval,
            dec.options,
            recovery,
        )
        .map_err(|e| {
            // A prematurely exhausted entropy stream surfaces as UnexpectedEof; map
            // it to the dedicated Truncated variant so callers can distinguish
            // truncation from other malformed-scan errors.
            if e.kind() == io::ErrorKind::UnexpectedEof {
                CodecError::Truncated {
                    offset: scan_start,
                    context: "entropy scan",
                }
            } else {
                CodecError::InvalidData(format!("scan decode error: {e}"))
            }
        });
        if dec.valid.is_some()
            && !needs_dnl
            && cursor.position() == data.len() as u64
            && matches!(pending, Err(CodecError::Truncated { .. }))
        {
            dec.incomplete = true;
            return Ok(DecodedImage {
                planes,
                precision: dec.precision,
                scans,
            });
        }
        let pending = pending?;

        // The Huffman reader can consume the next marker while filling its
        // bit buffer. Give the marker parser the prefix and code together.
        if pending.is_some() {
            cursor.set_position(cursor.position() - 2);
        }
        let tail = &data[cursor.position() as usize..];
        if let Some((lines, length)) = dnl_height(tail)? {
            if !first_scan || lines != dec.height {
                return Err(CodecError::InvalidData(
                    "inconsistent or misplaced DNL".into(),
                ));
            }
            read_marker(&mut cursor)?;
            cursor.set_position(cursor.position() + u64::from(length));
            if dnl_height(&data[cursor.position() as usize..])?.is_some() {
                return Err(CodecError::InvalidData("duplicate DNL".into()));
            }
        } else if needs_dnl {
            return Err(CodecError::InvalidData(
                "DNL must end the first scan".into(),
            ));
        }
        if seen[..dec.ids.len()].iter().all(|&v| v) {
            // Check intervening markers before publishing any samples. Keep
            // accepting complete entropy data with a missing terminal EOI.
            let mut tail = &data[cursor.position() as usize..];
            while !tail.is_empty() {
                match read_marker(&mut tail)? {
                    MARKER_EOI => break,
                    MARKER_DHT => parse_dht(&mut tail, dec)?,
                    MARKER_DRI => parse_dri(&mut tail, dec)?,
                    0xffdb | 0xffcc | 0xffe0..=0xffef | 0xfffe => skip_marker_data(&mut tail)?,
                    _ => {
                        return Err(CodecError::InvalidData(
                            "unexpected marker after final JPEG scan".into(),
                        ))
                    }
                }
            }
            return Ok(DecodedImage {
                planes,
                precision: dec.precision,
                scans,
            });
        }
    }
}

fn dnl_height(mut tail: &[u8]) -> Result<Option<(u16, u16)>, CodecError> {
    if !tail.starts_with(&[0xff]) || read_marker(&mut tail).ok() != Some(MARKER_DNL) {
        return Ok(None);
    }
    // T.81 Table B.10 permits additional bytes after the line count.
    if let [a, b, hi, lo, ..] = tail {
        let length = u16::from_be_bytes([*a, *b]);
        let lines = u16::from_be_bytes([*hi, *lo]);
        // A preview or a stream without EOI can end exactly after DNL.
        if length >= 4
            && lines != 0
            && matches!(tail.get(usize::from(length)..), Some([] | [0xff, ..]))
        {
            return Ok(Some((lines, length)));
        }
    }
    Err(CodecError::InvalidData(
        "invalid DNL length or height".into(),
    ))
}

// ---------------------------------------------------------------------------
// Marker parsing
// ---------------------------------------------------------------------------

/// Read a 2-byte JPEG marker, skipping any fill bytes (0xFF).
pub(crate) fn read_marker<R: Read>(r: &mut R) -> Result<u16, CodecError> {
    let mut buf = [0u8; 2];
    r.read_exact(&mut buf)?;
    if buf[0] != 0xFF {
        return Err(CodecError::InvalidData(format!(
            "expected marker prefix 0xFF, got 0x{:02X}",
            buf[0]
        )));
    }
    // Skip fill bytes
    while buf[1] == 0xFF {
        r.read_exact(&mut buf[1..2])?;
    }
    Ok(u16::from_be_bytes(buf))
}

/// Read the 2-byte marker data length and skip that many bytes.
fn skip_marker_data<R: Read>(r: &mut R) -> Result<(), CodecError> {
    let mut len_buf = [0u8; 2];
    r.read_exact(&mut len_buf)?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length < 2 {
        return Err(CodecError::InvalidData("invalid marker length".into()));
    }
    let skip = (length - 2) as u64;
    if io::copy(&mut r.take(skip), &mut io::sink())? != skip {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(())
}

/// Parse SOF3 (Start of Frame - Lossless Huffman).
fn parse_sof3<R: Read>(
    r: &mut R,
    dec: &mut Decoder,
    expected: Option<usize>,
) -> Result<(), CodecError> {
    let mut len_buf = [0u8; 2];
    r.read_exact(&mut len_buf)?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length < 2 {
        return Err(CodecError::InvalidData("SOF3 length too short".into()));
    }
    let payload_len = length - 2;
    let mut data = vec![0u8; payload_len];
    r.read_exact(&mut data)?;

    if data.len() < 6 {
        return Err(CodecError::InvalidData(
            "SOF3 payload too short for header".into(),
        ));
    }

    dec.precision = data[0];
    dec.height = u16::from_be_bytes([data[1], data[2]]);
    dec.width = u16::from_be_bytes([data[3], data[4]]);
    let components = usize::from(data[5]);

    // Only Y may be deferred until the end of the first scan.
    if dec.width == 0 {
        return Err(CodecError::InvalidParameter {
            name: "dimensions",
            value: 0,
            allowed: "width > 0",
        });
    }

    // T.81 B.2.2: sample precision P for lossless is 2..=16.  Rejecting the
    // out-of-range values here prevents the `1 << (precision - 1)` underflow
    // (P == 0/1) and out-of-bounds shifts (P > 16) in the DPCM loop.
    if !(2..=dec.output_bits).contains(&dec.precision) {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(dec.precision),
            allowed: if dec.output_bits == 8 {
                "2..=8 for byte buffers"
            } else {
                "2..=16"
            },
        });
    }

    if dec.packed_rgb && !matches!(components, 1 | 3) {
        return Err(CodecError::Unsupported(
            "packed RGB requires one or three components".into(),
        ));
    }
    if let Some(expected) = expected.filter(|&n| n != components) {
        return Err(CodecError::Unsupported(format!(
            "expected {expected} SOF3 components, found {}",
            components
        )));
    }
    if components == 0 || !dec.ids.is_empty() || data.len() != 6 + 3 * components {
        return Err(CodecError::InvalidData(
            "invalid SOF3 component list".into(),
        ));
    }
    for spec in data[6..].chunks_exact(3) {
        if spec[2] != 0 {
            return Err(CodecError::InvalidData(
                "nonzero lossless quantizer selector".into(),
            ));
        }
        dec.sampling.push((spec[1] >> 4, spec[1] & 15));
        if dec.ids.contains(&spec[0]) {
            return Err(CodecError::InvalidData(
                "duplicate SOF3 component ID".into(),
            ));
        }
        dec.ids.push(spec[0]);
    }

    Ok(())
}

/// Parse DHT (Define Huffman Table).
fn parse_dht<R: Read>(r: &mut R, dec: &mut Decoder) -> Result<(), CodecError> {
    let mut len_buf = [0u8; 2];
    r.read_exact(&mut len_buf)?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length < 2 {
        return Err(CodecError::InvalidData("DHT length too short".into()));
    }
    let payload_len = length - 2;
    let mut data = vec![0u8; payload_len];
    r.read_exact(&mut data)?;

    let mut offset = 0;
    while offset < data.len() {
        let table_info = data[offset];
        let table_class = table_info >> 4;
        let table_id = (table_info & 0x0F) as usize;
        offset += 1;
        if table_class > 1 || table_id >= 4 {
            return Err(CodecError::InvalidData(
                "invalid Huffman table selector".into(),
            ));
        }

        // Read BITS[1..=16]
        let mut bits = [0u8; 17];
        let mut total_codes = 0usize;
        for i in 0..16 {
            if offset + i >= data.len() {
                return Err(CodecError::InvalidData("DHT data truncated".into()));
            }
            bits[i + 1] = data[offset + i];
            total_codes += data[offset + i] as usize;
        }
        offset += 16;

        // Read HUFFVAL
        if total_codes > 256 || offset + total_codes > data.len() {
            return Err(CodecError::InvalidData("DHT values truncated".into()));
        }
        let values = &data[offset..offset + total_codes];
        offset += total_codes;
        if table_class == 1 {
            // An AC table can share a DHT segment with a DC table.
            continue;
        }

        // Reject an oversubscribed (invalid) code assignment before building the
        // table: canonical code generation on such counts overflows the 8-bit
        // fast-lookup index (T.81 Annex C / Kraft inequality).
        if !crate::huffman::bits_valid(&bits) {
            return Err(CodecError::InvalidData(
                "oversubscribed Huffman table (T.81 Annex C)".into(),
            ));
        }

        dec.defined[table_id] = true;
        dec.dc_tables[table_id] = Some(HuffmanTable::from_bits_values(bits, values.to_vec()));
    }

    Ok(())
}

/// Parse SOS (Start of Scan).
fn parse_sos<R: Read>(r: &mut R, dec: &mut Decoder) -> Result<(), CodecError> {
    let mut len_buf = [0u8; 2];
    r.read_exact(&mut len_buf)?;
    let length = u16::from_be_bytes(len_buf) as usize;
    if length < 2 {
        return Err(CodecError::InvalidData("SOS length too short".into()));
    }
    let payload_len = length - 2;
    let mut data = vec![0u8; payload_len];
    r.read_exact(&mut data)?;

    if data.is_empty() {
        return Err(CodecError::InvalidData("SOS payload empty".into()));
    }

    let num_components = data[0] as usize;
    if num_components == 0 || num_components > dec.ids.len() || data.len() != 4 + 2 * num_components
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG Lossless scan component list".into(),
        ));
    }
    let mut offset = 1;

    for _ in 0..num_components {
        if offset + 1 >= data.len() {
            return Err(CodecError::InvalidData(
                "SOS payload too short for component specs".into(),
            ));
        }
        let selector = data[offset];
        let table_mapping = data[offset + 1];
        offset += 2;

        // Td (high nibble) selects the DC Huffman table; it indexes the 4-entry
        // `dc_tables` array, so a value >= 4 is out of range and would panic on
        // lookup (T.81 B.2.3: Td in 0..=3).
        if table_mapping & 15 != 0 {
            return Err(CodecError::InvalidData(
                "nonzero lossless AC selector".into(),
            ));
        }
        let dc_selector = (table_mapping >> 4) as usize;
        if dc_selector >= dec.dc_tables.len() {
            return Err(CodecError::InvalidParameter {
                name: "dc_table_selector",
                value: dc_selector as i64,
                allowed: "< 4",
            });
        }

        let c = dec
            .ids
            .iter()
            .position(|&id| id == selector)
            .ok_or_else(|| CodecError::InvalidData("unknown scan component".into()))?;
        if dec.scan.iter().any(|&(id, _)| id == c) {
            return Err(CodecError::InvalidData("duplicate scan component".into()));
        }
        dec.inherited[dc_selector] |= !dec.defined[dc_selector];
        dec.scan.push((c, dc_selector));
    }

    // Need three more bytes: Ss, Se, Ah|Al (T.81 B.2.3).
    if offset + 2 >= data.len() {
        return Err(CodecError::InvalidData(
            "SOS payload too short for spectral selection".into(),
        ));
    }

    // Ss = predictor selection.  Table B.3 restricts lossless Ss to 1..=7:
    // 0 selects the hierarchical-only "no prediction" mode and > 7 is undefined.
    dec.predictor = data[offset];
    offset += 1;
    if !(1..=7).contains(&dec.predictor) {
        return Err(CodecError::InvalidParameter {
            name: "predictor",
            value: i64::from(dec.predictor),
            allowed: "1..=7",
        });
    }

    // Se must be 0 for lossless.
    let se = data[offset];
    offset += 1;
    if se != 0 {
        return Err(CodecError::InvalidParameter {
            name: "Se",
            value: i64::from(se),
            allowed: "0 (lossless)",
        });
    }

    // Ah (high nibble) must be 0; Al (low nibble) = Pt = point transform.
    let ah = data[offset] >> 4;
    let al = data[offset] & 0x0F;
    if ah != 0 {
        return Err(CodecError::InvalidParameter {
            name: "Ah",
            value: i64::from(ah),
            allowed: "0 (lossless)",
        });
    }
    // Pt must be strictly less than the sample precision (T.81 Table B.3).
    if al >= dec.precision {
        return Err(CodecError::InvalidParameter {
            name: "point_transform",
            value: i64::from(al),
            allowed: "< sample precision",
        });
    }
    dec.point_transform = al;

    Ok(())
}

/// Parse DRI (Define Restart Interval).
fn parse_dri<R: Read>(r: &mut R, dec: &mut Decoder) -> Result<(), CodecError> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf)?;
    // buf[0..2] = length (always 4), buf[2..4] = restart interval
    dec.restart_interval = u16::from_be_bytes([buf[2], buf[3]]);
    Ok(())
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;

    /// Build a minimal valid JPEG Lossless bitstream for a 2x2 image
    /// and verify it can be decoded.
    #[test]
    fn decode_minimal_roundtrip() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 2, 2, &mut encoded).unwrap();

        let (decoded, w, h) = decode(&encoded, 2, 2).unwrap();
        assert_eq!(w, 2);
        assert_eq!(h, 2);
        assert_eq!(decoded, vec![100, 200, 300, 400]);
    }

    #[test]
    fn decode_dimension_mismatch() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 2, 2, &mut encoded).unwrap();

        // Ask for wrong dimensions
        let result = decode(&encoded, 3, 3);
        assert!(result.is_err());
    }

    #[test]
    fn decode_missing_soi() {
        let data = [0x00, 0x00, 0xFF, 0xD9];
        let result = decode(&data, 1, 1);
        assert!(result.is_err());
    }

    #[test]
    fn decode_truncated() {
        // Just SOI, nothing else
        let data = [0xFF, 0xD8];
        let result = decode(&data, 1, 1);
        assert!(result.is_err());
    }

    #[test]
    fn decode_unsupported_sof() {
        // SOI + SOF0 (baseline DCT, not lossless)
        let data = [0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x02];
        let result = decode(&data, 1, 1);
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // Validation (J1): SOF3 / SOS contract per T.81 Table B.3.
    // -----------------------------------------------------------------------

    /// Build a SOI + SOF3 (only) stream with the given precision / component count.
    fn sof3_stream(precision: u8, ncomp: u8) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8]; // SOI
                                      // payload: P, H(2), W(2), Nf, then Nf * (Ci, Hi|Vi, Tqi)
        let mut payload = vec![precision, 0x00, 0x01, 0x00, 0x01, ncomp];
        for i in 0..ncomp {
            payload.extend_from_slice(&[i + 1, 0x11, 0x00]);
        }
        let len = (payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xC3]);
        v.extend_from_slice(&len.to_be_bytes());
        v.extend_from_slice(&payload);
        v
    }

    #[test]
    fn duplicate_frame_headers_are_ambiguous() {
        let mut stream = sof3_stream(12, 1);
        stream.extend_from_slice(&sof3_stream(8, 1)[2..]);
        assert!(
            matches!(decode(&stream, 1, 1), Err(CodecError::InvalidData(msg)) if msg.contains("duplicate SOF3"))
        );
    }

    /// Build a SOI + valid-SOF3 (P=8, 1 comp) + SOS stream with the given
    /// Ss / Se / (Ah|Al) bytes so SOS validation can be exercised in isolation.
    fn sos_stream(ss: u8, se: u8, ah_al: u8) -> Vec<u8> {
        let mut v = sof3_stream(8, 1);
        let payload = vec![1u8, 1, 0x00, ss, se, ah_al];
        let len = (payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xDA]);
        v.extend_from_slice(&len.to_be_bytes());
        v.extend_from_slice(&payload);
        v
    }

    #[test]
    fn reject_precision_zero() {
        assert!(matches!(
            decode(&sof3_stream(0, 1), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "precision",
                ..
            })
        ));
    }

    #[test]
    fn reject_precision_one() {
        assert!(matches!(
            decode(&sof3_stream(1, 1), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "precision",
                ..
            })
        ));
    }

    #[test]
    fn reject_precision_seventeen() {
        assert!(matches!(
            decode(&sof3_stream(17, 1), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "precision",
                ..
            })
        ));
    }

    #[test]
    fn reject_multi_component() {
        // Nf = 3 must be rejected as Unsupported (single-component only).
        assert!(matches!(
            decode(&sof3_stream(8, 3), 1, 1),
            Err(CodecError::Unsupported(_))
        ));
    }

    #[test]
    fn reject_predictor_zero() {
        // Ss = 0 (hierarchical-only) is illegal for lossless.
        assert!(matches!(
            decode(&sos_stream(0, 0, 0), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "predictor",
                ..
            })
        ));
    }

    #[test]
    fn reject_predictor_eight() {
        assert!(matches!(
            decode(&sos_stream(8, 0, 0), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "predictor",
                ..
            })
        ));
    }

    #[test]
    fn reject_nonzero_se() {
        assert!(matches!(
            decode(&sos_stream(1, 5, 0), 1, 1),
            Err(CodecError::InvalidParameter { name: "Se", .. })
        ));
    }

    #[test]
    fn reject_nonzero_ah() {
        // Ah = high nibble = 1.
        assert!(matches!(
            decode(&sos_stream(1, 0, 0x10), 1, 1),
            Err(CodecError::InvalidParameter { name: "Ah", .. })
        ));
    }

    #[test]
    fn reject_point_transform_ge_precision() {
        // precision = 8, Al = 8 must be rejected.
        assert!(matches!(
            decode(&sos_stream(1, 0, 0x08), 1, 1),
            Err(CodecError::InvalidParameter {
                name: "point_transform",
                ..
            })
        ));
    }

    #[test]
    fn decode_huge_dims_rejected_not_abort() {
        // SOF3 width/height are 16-bit stream fields, so the largest
        // representable (and thus the largest that can pass the
        // DimensionMismatch check against caller-supplied dims) is 65535 x
        // 65535 -- ~4.29 billion pixels, which would otherwise force an
        // 8+ GiB `Vec<u16>` allocation in `scan::decode_scan`. Must return an
        // error, not abort. A minimal valid SOS is included so parsing
        // reaches the post-header dimension/cap checks.
        let mut v = vec![0xFF, 0xD8]; // SOI
        let sof_payload = vec![8u8, 0xFF, 0xFF, 0xFF, 0xFF, 1, 1, 0x11, 0x00]; // P, H, W, Nf, comp
        let sof_len = (sof_payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xC3]);
        v.extend_from_slice(&sof_len.to_be_bytes());
        v.extend_from_slice(&sof_payload);
        let sos_payload = vec![1u8, 1, 0x00, 1, 0, 0]; // Nf, (id,table), Ss, Se, Ah|Al
        let sos_len = (sos_payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xDA]);
        v.extend_from_slice(&sos_len.to_be_bytes());
        v.extend_from_slice(&sos_payload);

        let result = decode(&v, 0xFFFF, 0xFFFF);
        assert!(matches!(
            result,
            Err(CodecError::InvalidParameter {
                name: "width*height",
                ..
            })
        ));
    }

    /// An oversubscribed DHT (three length-1 codes -- length-consistent but far
    /// beyond the 2-code length-1 space) must be rejected, not panic while
    /// building the fast-lookup index.
    #[test]
    fn reject_oversubscribed_dht() {
        let mut v = vec![0xFF, 0xD8]; // SOI
                                      // DHT payload: Tc|Th = 0 (DC, id 0), BITS[1..=16], HUFFVAL.
        let mut bits = [0u8; 16];
        bits[0] = 3; // three 1-bit codes -> oversubscribed (max is 2)
        let mut payload = vec![0x00u8];
        payload.extend_from_slice(&bits);
        payload.extend_from_slice(&[0u8, 1, 2]); // 3 HUFFVAL entries
        let len = (payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xC4]);
        v.extend_from_slice(&len.to_be_bytes());
        v.extend_from_slice(&payload);

        assert!(matches!(decode(&v, 1, 1), Err(CodecError::InvalidData(_))));
    }

    /// A SOS DC table selector (Td, high nibble) of 4 indexes past the 4-entry
    /// table array; it must be rejected rather than panicking on lookup.
    #[test]
    fn reject_dc_selector_out_of_range() {
        let mut v = sof3_stream(8, 1);
        // SOS payload: Ns=1, (Cs=1, Td|Ta=0x40 -> Td=4), Ss=1, Se=0, Ah|Al=0.
        let payload = vec![1u8, 1, 0x40, 1, 0, 0];
        let len = (payload.len() + 2) as u16;
        v.extend_from_slice(&[0xFF, 0xDA]);
        v.extend_from_slice(&len.to_be_bytes());
        v.extend_from_slice(&payload);

        assert!(matches!(
            decode(&v, 1, 1),
            Err(CodecError::InvalidParameter {
                name: "dc_table_selector",
                ..
            })
        ));
    }

    #[test]
    fn reject_zero_width_or_missing_dnl() {
        // Build SOI + SOF3 with explicit width/height.
        let sof3 = |w: u16, h: u16| {
            let mut v = vec![0xFF, 0xD8];
            let mut payload = vec![8u8];
            payload.extend_from_slice(&h.to_be_bytes());
            payload.extend_from_slice(&w.to_be_bytes());
            payload.extend_from_slice(&[1u8, 1, 0x11, 0x00]); // Nf=1, comp spec
            let len = (payload.len() + 2) as u16;
            v.extend_from_slice(&[0xFF, 0xC3]);
            v.extend_from_slice(&len.to_be_bytes());
            v.extend_from_slice(&payload);
            v
        };

        assert!(decode(&sof3(0, 4), 0, 4).is_err());
        assert!(decode(&sof3(4, 0), 4, 0).is_err());

        // DRI + zero-width SOF3: must error (no div-by-zero), not panic.
        let mut with_dri = vec![0xFF, 0xD8];
        with_dri.extend_from_slice(&[0xFF, 0xDD, 0x00, 0x04, 0x00, 0x04]); // DRI, Ri=4
        with_dri.extend_from_slice(&sof3(0, 4)[2..]); // append SOF3 (skip its SOI)
        assert!(decode(&with_dri, 0, 4).is_err());
    }

    // -----------------------------------------------------------------------
    // Full-pipeline round-trips: predictor x point-transform x precision.
    // -----------------------------------------------------------------------

    #[test]
    fn roundtrip_matrix_predictor_pt_precision() {
        use crate::encode::encode_with_options;
        let (w, h) = (5usize, 4usize);
        for &precision in &[2u8, 8, 12, 16] {
            let modulus: u64 = 1u64 << precision;
            // Deterministic image whose samples all fit in `precision` bits.
            let pixels: Vec<u16> = (0..(w * h))
                .map(|i| ((i as u64 * 2_654_435_761) % modulus) as u16)
                .collect();
            for predictor in 1..=7u8 {
                for &pt in &[0u8, 2u8] {
                    if pt >= precision {
                        continue;
                    }
                    let opts = restart_opts(predictor, pt, precision, 0);

                    let mut buf = Vec::new();
                    encode_with_options(&pixels, w as u32, h as u32, &opts, &mut buf).unwrap();
                    let (decoded, dw, dh) = decode(&buf, w as u32, h as u32).unwrap();
                    assert_eq!((dw, dh), (w as u32, h as u32));
                    let expected: Vec<u16> = pixels.iter().map(|&p| (p >> pt) << pt).collect();
                    assert_eq!(
                        decoded, expected,
                        "roundtrip mismatch predictor={predictor} pt={pt} precision={precision}"
                    );
                }
            }
        }
    }

    #[test]
    fn roundtrip_constant_image() {
        let val = 12345u16;
        let pixels = vec![val; 64];
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 8, 8, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 8, 8).unwrap();
        assert_eq!(decoded, vec![val; 64]);
    }

    #[test]
    fn roundtrip_gradient() {
        let pixels: Vec<u16> = (0..256).collect();
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 16, 16, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 16, 16).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn roundtrip_16bit_full_range() {
        // Exercise full 16-bit range
        let pixels: Vec<u16> = vec![0, 1, 65534, 65535, 32768, 32767, 100, 60000];
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 4, 2, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 4, 2).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn roundtrip_large_image() {
        // A larger image to stress-test the codec
        let width = 64u32;
        let height = 64u32;
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                // A pattern that exercises the predictor
                pixels.push(((x * 100 + y * 200) % 65536) as u16);
            }
        }
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, width, height, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, width, height).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn roundtrip_single_pixel() {
        let pixels = vec![42000u16];
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 1, 1, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 1, 1).unwrap();
        assert_eq!(decoded, vec![42000]);
    }

    #[test]
    fn roundtrip_single_row() {
        let pixels: Vec<u16> = (0..128).map(|i| i * 512).collect();
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 128, 1, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 128, 1).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn roundtrip_single_column() {
        let pixels: Vec<u16> = (0..128).map(|i| i * 512).collect();
        let mut encoded = Vec::new();
        crate::encode::encode(&pixels, 1, 128, &mut encoded).unwrap();

        let (decoded, _, _) = decode(&encoded, 1, 128).unwrap();
        assert_eq!(decoded, pixels);
    }

    // -----------------------------------------------------------------------
    // Restart intervals (J4): T.81 Annex H.1.1 row-aligned restarts.
    // -----------------------------------------------------------------------

    use crate::encode::{encode_with_options, EncodeOptions};

    /// Deterministic image whose samples all fit in `precision` bits.
    fn det_image(w: usize, h: usize, precision: u8) -> Vec<u16> {
        let modulus: u64 = 1u64 << precision;
        (0..(w * h))
            .map(|i| ((i as u64 * 2_654_435_761 + 12345) % modulus) as u16)
            .collect()
    }

    fn restart_opts(predictor: u8, pt: u8, precision: u8, rows: u16) -> EncodeOptions {
        let mut opts = EncodeOptions::default();
        opts.predictor = predictor;
        opts.point_transform = pt;
        opts.restart_interval_rows = rows;
        opts.precision = precision;
        opts
    }

    /// Collect the restart-marker indices (RST0..RST7 -> 0..7) appearing in the
    /// stream, in order.  Any `0xFF Dn` with n in 0xD0..=0xD7 is unambiguously a
    /// restart marker: entropy `0xFF` bytes are always stuffed as `0xFF 0x00`.
    fn restart_markers(buf: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 1 < buf.len() {
            if buf[i] == 0xFF && (0xD0..=0xD7).contains(&buf[i + 1]) {
                out.push(buf[i + 1] - 0xD0);
                i += 2;
            } else {
                i += 1;
            }
        }
        out
    }

    #[test]
    fn restart_roundtrip_matrix() {
        // rows x predictor x pt x precision on several deterministic images.
        for &(w, h) in &[(8usize, 6usize), (5, 5), (1, 4)] {
            for &precision in &[8u8, 16u8] {
                let pixels = det_image(w, h, precision);
                for &rows in &[1u16, 2, 3, h as u16] {
                    for &predictor in &[1u8, 4, 7] {
                        for &pt in &[0u8, 2u8] {
                            if pt >= precision {
                                continue;
                            }
                            let opts = restart_opts(predictor, pt, precision, rows);
                            let mut buf = Vec::new();
                            encode_with_options(&pixels, w as u32, h as u32, &opts, &mut buf)
                                .unwrap();
                            let (decoded, dw, dh) = decode(&buf, w as u32, h as u32).unwrap();
                            assert_eq!((dw, dh), (w as u32, h as u32));
                            let expected: Vec<u16> =
                                pixels.iter().map(|&p| (p >> pt) << pt).collect();
                            assert_eq!(
                                decoded, expected,
                                "restart roundtrip mismatch w={w} h={h} rows={rows} \
                                 predictor={predictor} pt={pt} precision={precision}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn restart_markers_cycle_mod_8() {
        // A tall 1-wide image with rows=1 forces one restart per row after the
        // first: 10 rows -> 9 restarts, indices cycling 0..7 then wrapping to 0.
        let (w, h) = (1usize, 10usize);
        let pixels = det_image(w, h, 8);
        let opts = restart_opts(1, 0, 8, 1);
        let mut buf = Vec::new();
        encode_with_options(&pixels, w as u32, h as u32, &opts, &mut buf).unwrap();

        assert_eq!(
            restart_markers(&buf),
            vec![0, 1, 2, 3, 4, 5, 6, 7, 0],
            "restart indices must cycle mod 8"
        );

        // And it still round-trips exactly.
        let (decoded, _, _) = decode(&buf, w as u32, h as u32).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn restart_dri_value_is_rows_times_width() {
        let (w, h) = (6usize, 4usize);
        let pixels = det_image(w, h, 8);
        let opts = restart_opts(1, 0, 8, 2); // 2 rows x 6 width = 12
        let mut buf = Vec::new();
        encode_with_options(&pixels, w as u32, h as u32, &opts, &mut buf).unwrap();

        let dri = buf
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xDD)
            .expect("DRI present");
        assert_eq!(&buf[dri + 2..dri + 4], &[0x00, 0x04]);
        assert_eq!(
            u16::from_be_bytes([buf[dri + 4], buf[dri + 5]]),
            12,
            "Ri must equal rows * width"
        );
    }

    /// Restart resets prediction (H.1.2.1): the segment after a restart is coded
    /// independently of the rows before it, so two images that share row 1 but
    /// differ in row 0 must produce byte-identical entropy after the RST0 marker.
    /// A decoder that failed to reset would make row 1 depend on row 0.
    #[test]
    fn restart_resets_predictor_row_independence() {
        let (w, h) = (3usize, 2usize);
        let row1 = [100u16, 110, 120];
        let img_a: Vec<u16> = [10, 20, 30].into_iter().chain(row1).collect();
        let img_b: Vec<u16> = [200, 150, 90].into_iter().chain(row1).collect();
        let opts = restart_opts(4, 0, 8, 1); // restart after every row

        let mut a = Vec::new();
        let mut b = Vec::new();
        encode_with_options(&img_a, w as u32, h as u32, &opts, &mut a).unwrap();
        encode_with_options(&img_b, w as u32, h as u32, &opts, &mut b).unwrap();

        // Slice from the RST0 marker (0xFF 0xD0) to just before EOI (0xFF 0xD9).
        let tail = |buf: &[u8]| -> Vec<u8> {
            let start = buf
                .windows(2)
                .position(|x| x[0] == 0xFF && x[1] == 0xD0)
                .expect("RST0 present");
            let end = buf.len() - 2; // strip trailing EOI
            buf[start..end].to_vec()
        };
        assert_eq!(
            tail(&a),
            tail(&b),
            "row-1 entropy must be independent of row 0 across a restart"
        );

        // Both must also decode exactly.
        assert_eq!(decode(&a, w as u32, h as u32).unwrap().0, img_a);
        assert_eq!(decode(&b, w as u32, h as u32).unwrap().0, img_b);
    }

    // --- Error cases -------------------------------------------------------

    /// Build a valid restart-bearing stream for corruption tests.
    fn restart_stream(w: usize, h: usize, rows: u16) -> Vec<u8> {
        let pixels = det_image(w, h, 8);
        let opts = restart_opts(1, 0, 8, rows);
        let mut buf = Vec::new();
        encode_with_options(&pixels, w as u32, h as u32, &opts, &mut buf).unwrap();
        buf
    }

    #[test]
    fn reject_ri_not_multiple_of_width() {
        // width 4, valid Ri = 4; corrupt the DRI value to 3 (not a multiple).
        let mut buf = restart_stream(4, 4, 1);
        let dri = buf
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xDD)
            .unwrap();
        buf[dri + 4] = 0x00;
        buf[dri + 5] = 0x03;
        assert!(matches!(
            decode(&buf, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn reject_restart_out_of_order() {
        // Corrupt the first RST0 (0xD0) into RST3 (0xD3): expected index mismatch.
        let mut buf = restart_stream(4, 4, 1);
        let rst = buf
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xD0)
            .unwrap();
        buf[rst + 1] = 0xD3;
        assert!(matches!(
            decode(&buf, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn reject_restart_without_dri() {
        // Remove the DRI segment (6 bytes: marker + len + Ri) but keep the RSTn
        // markers in the entropy: an unexpected restart must be rejected.
        let mut buf = restart_stream(4, 4, 1);
        let dri = buf
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xDD)
            .unwrap();
        buf.drain(dri..dri + 6);
        assert!(matches!(
            decode(&buf, 4, 4),
            Err(CodecError::InvalidData(_))
        ));
    }

    #[test]
    fn reject_missing_restart_marker() {
        // Splice out the first RST marker bytes so the expected restart is gone.
        let mut buf = restart_stream(4, 6, 1);
        let rst = buf
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xD0)
            .unwrap();
        buf.drain(rst..rst + 2);
        assert!(decode(&buf, 4, 6).is_err());
    }

    #[test]
    fn truncation_inside_restart_interval_errors_not_panics() {
        // Truncating mid-scan (before later restarts / EOI) must error, not panic.
        let full = restart_stream(4, 8, 1);
        let sos = full
            .windows(2)
            .position(|x| x[0] == 0xFF && x[1] == 0xDA)
            .unwrap();
        // Keep the SOS header (8 bytes) plus a few entropy bytes, drop the rest.
        let cut = sos + 8 + 3;
        let truncated = &full[..cut.min(full.len())];
        assert!(decode(truncated, 4, 8).is_err());
    }
}
