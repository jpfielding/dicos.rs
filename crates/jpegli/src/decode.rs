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
    precision: u8,
    height: u16,
    width: u16,
    ids: Vec<u8>,
    sampling: Vec<(u8, u8)>,
    scan: Vec<(usize, usize)>,
    dc_tables: [Option<HuffmanTable>; 4],
    predictor: u8,
    point_transform: u8,
    restart_interval: u16,
}

impl Decoder {
    fn new() -> Self {
        Self {
            precision: 0,
            height: 0,
            width: 0,
            ids: Vec::new(),
            sampling: Vec::new(),
            scan: Vec::new(),
            dc_tables: [None, None, None, None],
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
    let max_h = planes.iter().map(|p| p.sampling.0 as usize).max().unwrap();
    let max_v = planes.iter().map(|p| p.sampling.1 as usize).max().unwrap();
    for (c, plane) in planes.into_iter().enumerate() {
        let (sx, sy) = (plane.sampling.0 as usize, plane.sampling.1 as usize);
        if (sx, sy) == (max_h, max_v) {
            for (pixel, value) in pixels.iter_mut().zip(plane.samples) {
                pixel[c] = value;
            }
        } else {
            let stride = (w * sx).div_ceil(max_h);
            for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
                let start = ((2 * y + 1) * sy / (2 * max_v)) * stride;
                for (x, pixel) in row.iter_mut().enumerate() {
                    pixel[c] = plane.samples[start + (2 * x + 1) * sx / (2 * max_h)];
                }
            }
        }
    }
    Ok(pixels)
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

    /// Decode complete or abbreviated image data using the installed tables.
    /// In-stream DHT definitions apply to this image and subsequent calls.
    pub fn decode_image(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_with_tables(data, width, height, false, None)
    }

    /// Decode a complete or abbreviated image, requiring predictor 1 in every scan.
    /// A rejected scan leaves all installed destinations unchanged.
    pub fn decode_image_sv1(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<DecodedImage, CodecError> {
        self.decode_with_tables(data, width, height, true, None)
    }

    /// Decode and retain the DC table state at each SOS in scan order.
    /// Ordinary decoding avoids cloning tables for every scan.
    pub fn decode_image_with_history(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(DecodedImage, Vec<ScanTables>), CodecError> {
        let mut history = Vec::new();
        let image = self.decode_with_tables(data, width, height, false, Some(&mut history))?;
        Ok((image, history))
    }

    fn decode_with_tables(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        sv1: bool,
        history: Option<&mut Vec<ScanTables>>,
    ) -> Result<DecodedImage, CodecError> {
        let mut dec = Decoder::new();
        dec.dc_tables.clone_from(&self.dc);
        let image = decode_stream(data, width, height, None, sv1, &mut dec, history)?;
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
    decode_stream(
        data,
        width,
        height,
        expected,
        sv1,
        &mut Decoder::new(),
        None,
    )
}

fn decode_stream(
    data: &[u8],
    width: u32,
    height: u32,
    expected: Option<usize>,
    sv1: bool,
    dec: &mut Decoder,
    mut history: Option<&mut Vec<ScanTables>>,
) -> Result<DecodedImage, CodecError> {
    let mut cursor = Cursor::new(data);

    // Read SOI
    let marker = read_marker(&mut cursor)?;
    if marker != MARKER_SOI {
        return Err(CodecError::InvalidData(format!(
            "expected SOI marker 0xFFD8, got 0x{marker:04X}"
        )));
    }

    let mut planes = Vec::new();
    let mut scans = Vec::new();
    let mut seen = [false; 256];
    let mut grids = Vec::new();
    loop {
        // Parse markers until SOS
        loop {
            let marker = read_marker(&mut cursor)?;
            match marker {
                MARKER_SOF3 if dec.precision != 0 => {
                    return Err(CodecError::InvalidData("duplicate SOF3 marker".into()));
                }
                MARKER_SOF3 => parse_sof3(&mut cursor, dec, expected)?,
                MARKER_DHT => parse_dht(&mut cursor, dec)?,
                MARKER_SOS => {
                    dec.scan.clear();
                    parse_sos(&mut cursor, dec)?;
                    if sv1 && dec.predictor != 1 {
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
                    break;
                }
                MARKER_DNL => return Err(CodecError::InvalidData("misplaced DNL".into())),
                MARKER_DRI => parse_dri(&mut cursor, dec)?,
                MARKER_EOI => {
                    return Err(CodecError::InvalidData(
                        "unexpected EOI before scan data".into(),
                    ));
                }
                m if (0xFFE0..=0xFFEF).contains(&m) => {
                    // APP markers: skip
                    skip_marker_data(&mut cursor)?;
                }
                m if (0xFFC0..=0xFFCF).contains(&m) => {
                    return Err(CodecError::Unsupported(format!(
                        "unsupported SOF marker: 0x{m:04X}"
                    )));
                }
                0xFFFE => {
                    // COM marker: skip
                    skip_marker_data(&mut cursor)?;
                }
                _ => {
                    // Unknown marker: skip its data
                    skip_marker_data(&mut cursor)?;
                }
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
            grids = scan::grids(width as usize, height as usize, &dec.sampling)?;
            // Bound native storage and the expanded RGB output separately.
            let native: u64 = grids.iter().map(|g| g.width as u64 * g.height as u64).sum();
            let samples = if expected == Some(3) {
                u64::from(width) * u64::from(height) * 3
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
            planes = grids
                .iter()
                .enumerate()
                .map(|(i, g)| Component {
                    id: dec.ids[i],
                    sampling: dec.sampling[i],
                    samples: vec![0; g.width * g.height],
                })
                .collect();
        }
        let scan_start = cursor.position() as usize;
        let pending = scan::decode_components(
            &mut cursor,
            &mut planes,
            &tables,
            &layout,
            dec.precision,
            dec.predictor,
            dec.point_transform,
            restart_interval,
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
        })?;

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
        if length >= 4 && lines != 0 && tail.get(usize::from(length)) == Some(&0xff) {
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
fn read_marker<R: Read>(r: &mut R) -> Result<u16, CodecError> {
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
    if !(2..=16).contains(&dec.precision) {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(dec.precision),
            allowed: "2..=16",
        });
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

#[cfg(test)]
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
        use crate::encode::{encode_with_options, EncodeOptions};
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
                    let opts = EncodeOptions {
                        predictor,
                        point_transform: pt,
                        restart_interval_rows: 0,
                        precision,
                        separate_scans: false,
                        scans: Vec::new(),
                        optimize_huffman: false,
                        defer_height: false,
                    };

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
        EncodeOptions {
            predictor,
            point_transform: pt,
            restart_interval_rows: rows,
            precision,
            separate_scans: false,
            scans: Vec::new(),
            optimize_huffman: false,
            defer_height: false,
        }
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
