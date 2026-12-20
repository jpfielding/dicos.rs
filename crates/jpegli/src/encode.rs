//! Full JPEG Lossless encoding pipeline.
//!
//! Writes a complete JPEG Lossless bitstream with SOI, optional color metadata, SOF3, DHT, SOS,
//! entropy-coded scan data, and EOI markers.

use std::io::Write;

use crate::error::CodecError;

use crate::huffman::{build_default_table, HuffmanTable};
use crate::{scan, Component};

// ---------------------------------------------------------------------------
// JPEG markers
// ---------------------------------------------------------------------------

const MARKER_SOI: u16 = 0xFFD8;
const MARKER_EOI: u16 = 0xFFD9;
const MARKER_SOF3: u16 = 0xFFC3;
const MARKER_DHT: u16 = 0xFFC4;
const MARKER_SOS: u16 = 0xFFDA;
const MARKER_APP0: u16 = 0xFFE0;
const MARKER_APP14: u16 = 0xFFEE;
const MARKER_DNL: u16 = 0xFFDC;
const MARKER_DRI: u16 = 0xFFDD;

// ---------------------------------------------------------------------------
// Encode options
// ---------------------------------------------------------------------------

/// One JPEG Lossless scan. Components are zero-based indices into the
/// frame, in increasing order within each scan (T.81 A.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanSpec {
    pub components: Vec<usize>,
    /// Predictor selection value from 1 through 7.
    pub predictor: u8,
    /// Low bits to discard before prediction. Must be below the frame precision.
    pub point_transform: u8,
    /// MCU rows per restart interval. Zero disables restarts.
    pub restart_interval_rows: u16,
}

/// Color metadata for a lossless JPEG image. No sample conversion is performed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMarker {
    /// Write JFIF 1.01 for grayscale and omit color markers for other inputs.
    #[default]
    Auto,
    /// Omit both JFIF and Adobe markers.
    None,
    /// Label grayscale or YCbCr samples with a thumbnail-free JFIF APP0.
    Jfif(crate::JfifHeader),
    /// Label RGB, CMYK, YCbCr or YCCK samples with Adobe APP14.
    Adobe(crate::AdobeHeader),
}

/// Options controlling JPEG Lossless (T.81 Annex H) encoding.
///
/// Construct via [`EncodeOptions::default`] and override fields as needed; the
/// struct is `#[non_exhaustive]` so new fields can be added without a breaking
/// change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// DPCM predictor selector (SOS `Ss`), 1..=7. Default 1 (Ra, left neighbor).
    pub predictor: u8,
    /// Point transform (SOS `Al` / `Pt`), 0..=precision-1. Default 0.
    ///
    /// The codec operates in the reduced domain P' = precision - point_transform:
    /// every input sample is shifted right by `point_transform` before coding.
    pub point_transform: u8,
    /// Restart every N MCU rows; 0 disables restart intervals. The emitted DRI
    /// value is `restart_interval_rows * MCUs_per_row` (validated to fit in a `u16`).
    /// Default 0.
    pub restart_interval_rows: u16,
    /// Sample precision P (SOF3), 2..=16. Default 16.
    pub precision: u8,
    /// Write one scan per component. The default is a single interleaved scan.
    pub separate_scans: bool,
    /// When nonempty, replaces the global predictor, point transform, restart
    /// interval and `separate_scans`. Each component must occur exactly once.
    pub scans: Vec<ScanSpec>,
    /// Count prediction differences before coding each scan and select
    /// which components share Huffman tables. Defaults to fixed tables.
    pub optimize_huffman: bool,
    /// Write the height in a DNL segment after the first scan instead of SOF3.
    pub defer_height: bool,
    /// Select the APP0 or APP14 marker immediately following SOI.
    pub color_marker: ColorMarker,
    metadata: Vec<u8>,
    has_icc: bool,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            predictor: 1,
            point_transform: 0,
            restart_interval_rows: 0,
            precision: 16,
            separate_scans: false,
            scans: Vec::new(),
            optimize_huffman: false,
            defer_height: false,
            color_marker: ColorMarker::Auto,
            metadata: Vec::new(),
            has_icc: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

impl EncodeOptions {
    /// Append an APP or comment segment after the color marker, in call order.
    /// Pass the marker code without FF and at most 65,533 bytes of payload.
    /// Configure JFIF and Adobe via [Self::color_marker] and ICC via
    /// [Self::add_icc_profile] to avoid conflicting headers.
    pub fn add_marker(&mut self, code: u8, payload: &[u8]) -> Result<(), CodecError> {
        if (code == 0xe0 && payload.starts_with(b"JFIF\0"))
            || (code == 0xee && payload.starts_with(b"Adobe"))
            || (code == 0xe2 && payload.starts_with(crate::markers::ICC))
        {
            return Err(CodecError::InvalidData(
                "reserved JPEG color metadata".into(),
            ));
        }
        crate::markers::append_marker(&mut self.metadata, code, payload)
    }

    /// Embed one nonempty ICC profile in up to 255 numbered APP2 segments.
    /// The bytes are stored as supplied, without transforming the samples.
    pub fn add_icc_profile(&mut self, profile: &[u8]) -> Result<(), CodecError> {
        if self.has_icc {
            return Err(CodecError::InvalidData(
                "JPEG already contains an ICC profile".into(),
            ));
        }
        crate::markers::append_icc(&mut self.metadata, profile)?;
        self.has_icc = true;
        Ok(())
    }

    /// Remove added APP segments, comments and ICC data, keeping [Self::color_marker].
    pub fn clear_metadata(&mut self) {
        self.metadata.clear();
        self.has_icc = false;
    }
}

/// Encode a 16-bit grayscale image into JPEG Lossless format using default
/// options (predictor 1, no point transform, 16-bit precision, no restarts).
///
/// `pixels` is a row-major pixel buffer of length `width * height`.
/// Writes a complete JPEG bitstream (SOI through EOI) to `w`.
pub fn encode(
    pixels: &[u16],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_with_options(pixels, width, height, &EncodeOptions::default(), w)
}

/// Encode a 16-bit grayscale image into JPEG Lossless format with explicit
/// [`EncodeOptions`].
///
/// `pixels` is a row-major pixel buffer of length `width * height`. Writes a
/// complete JPEG bitstream (SOI through EOI) to `w`.
pub fn encode_with_options(
    pixels: &[u16],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_components(
        &[1],
        &[(1, 1)],
        |_| pixels.len(),
        |_, i| pixels[i],
        width,
        height,
        opts,
        TableMode::Inline,
        w,
    )
}

fn triplet_ids(marker: ColorMarker) -> &'static [u8; 3] {
    match marker {
        ColorMarker::Jfif(_) | ColorMarker::Adobe(crate::AdobeHeader { transform: 1, .. }) => {
            &[1, 2, 3]
        }
        _ => b"RGB",
    }
}

/// Write full-resolution SOF3 triplets. Explicit YCbCr markers select
/// numeric component IDs 1, 2, 3. Otherwise the IDs are R, G, B.
/// Supply samples in the selected color space. No conversion is applied.
pub fn encode_rgb(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_components(
        triplet_ids(opts.color_marker),
        &[(1, 1); 3],
        |_| pixels.len(),
        |c, i| pixels[i][c],
        width,
        height,
        opts,
        TableMode::Inline,
        w,
    )
}

/// Encode full-resolution interleaved samples without copying the input.
/// Component IDs give the channel order within each pixel. Use `&[1]`
/// for grayscale or `b"RGB"` to match [encode_rgb]. As in [crate::decode_into],
/// `stride` counts u16 samples. Padding is ignored and optional on the last row.
/// For more than four components use separate scans or a custom scan schedule.
pub fn encode_strided(
    pixels: &[u16],
    width: u32,
    height: u32,
    component_ids: &[u8],
    stride: usize,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_rows(pixels, width, height, component_ids, stride, opts, w)
}

/// Like [encode_strided] for byte samples, with the stride in bytes.
/// Set [EncodeOptions::precision] to 2 through 8. The default is 16.
pub fn encode_strided_u8(
    pixels: &[u8],
    width: u32,
    height: u32,
    component_ids: &[u8],
    stride: usize,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    check_byte_precision(opts)?;
    encode_rows(pixels, width, height, component_ids, stride, opts, w)
}

fn check_byte_precision(opts: &EncodeOptions) -> Result<(), CodecError> {
    if !(2..=8).contains(&opts.precision) {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(opts.precision),
            allowed: "2..=8 for byte buffers",
        });
    }
    Ok(())
}

impl crate::PackedRgb {
    /// Encode packed rows as three lossless RGB components in frame order.
    /// Dimensions are (width, height). Alpha and row padding are ignored.
    pub fn encode(
        self,
        pixels: &[u16],
        dimensions: (u32, u32),
        opts: &EncodeOptions,
        w: &mut dyn Write,
    ) -> Result<(), CodecError> {
        self.encode_packed(pixels, dimensions, opts, w)
    }

    /// Like [Self::encode] for byte samples. Set [EncodeOptions::precision]
    /// to 2 through 8.
    pub fn encode_u8(
        self,
        pixels: &[u8],
        dimensions: (u32, u32),
        opts: &EncodeOptions,
        w: &mut dyn Write,
    ) -> Result<(), CodecError> {
        check_byte_precision(opts)?;
        self.encode_packed(pixels, dimensions, opts, w)
    }

    fn encode_packed<T: Copy + Into<u16>>(
        self,
        pixels: &[T],
        (width, height): (u32, u32),
        opts: &EncodeOptions,
        w: &mut dyn Write,
    ) -> Result<(), CodecError> {
        let stride = self.checked_stride(width, height, pixels.len())?;
        let (cols, rows) = (width as usize, height as usize);
        let offsets = self.format.rgb_offsets();
        let channels = self.format.channels();
        encode_components(
            triplet_ids(opts.color_marker),
            &[(1, 1); 3],
            |_| cols * rows,
            |c, i| {
                let row = self.row_start(i / cols, rows, stride);
                pixels[row + (i % cols) * channels + offsets[c]].into()
            },
            width,
            height,
            opts,
            TableMode::Inline,
            w,
        )
    }
}

fn encode_rows<T: Copy + Into<u16>>(
    pixels: &[T],
    width: u32,
    height: u32,
    component_ids: &[u8],
    stride: usize,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let cols = width as usize;
    let rows = height as usize;
    let n = component_ids.len();
    crate::strided_len(cols, rows, n, stride)
        .filter(|&len| len <= pixels.len())
        .ok_or_else(|| {
            CodecError::InvalidData("invalid JPEG input dimensions, stride or buffer length".into())
        })?;
    encode_components(
        component_ids,
        &[(1, 1); 255][..n],
        |_| cols * rows,
        |c, i| pixels[i / cols * stride + (i % cols) * n + c].into(),
        width,
        height,
        opts,
        TableMode::Inline,
        w,
    )
}

/// Encode native JPEG Lossless planes without resampling or color conversion.
/// Set `separate_scans` when more than four components or ten samples
/// would be interleaved in one MCU.
pub fn encode_planes(
    planes: &[Component],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    write_planes(planes, width, height, opts, TableMode::Inline, w)
}

/// Encode native planes as separate table-specification and abbreviated
/// image streams (T.81 B.4–B.5). Install the first stream with
/// [`crate::HuffmanTables::install`] before decoding the second.
/// With optimized coding, later scans may redefine tables inside the image.
///
/// ```
/// use jpegli::{Component, EncodeOptions, HuffmanTables, encode_abbreviated};
/// let plane = Component { id: 1, sampling: (1, 1), samples: vec![10, 20] };
/// let (mut tables, mut image) = (Vec::new(), Vec::new());
/// encode_abbreviated(&[plane], 2, 1, &EncodeOptions::default(), &mut tables, &mut image)?;
/// let mut decoder = HuffmanTables::default();
/// decoder.install(&tables)?;
/// let decoded = decoder.decode_image(&image, 2, 1)?;
/// assert_eq!(decoded.planes[0].samples, [10, 20]);
/// # Ok::<(), jpegli::error::CodecError>(())
/// ```
pub fn encode_abbreviated(
    planes: &[Component],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    tables: &mut dyn Write,
    image: &mut dyn Write,
) -> Result<(), CodecError> {
    write_planes(
        planes,
        width,
        height,
        opts,
        TableMode::Separate(tables),
        image,
    )
}

enum TableMode<'a> {
    Inline,
    Separate(&'a mut dyn Write),
    Installed(&'a crate::HuffmanTables),
}

impl crate::HuffmanTables {
    /// Write the current DC definitions as a T.81 B.5 tables-only stream.
    /// Preserves destination IDs, including gaps. A fresh decoder can load
    /// this snapshot with [Self::install] before reading the next image.
    /// Empty sets and invalid lossless tables fail before any bytes are written.
    pub fn write_tables(&self, w: &mut dyn Write) -> Result<(), CodecError> {
        let tables = self.dc.each_ref().map(Option::as_ref);
        if tables.iter().all(Option::is_none)
            || tables
                .iter()
                .flatten()
                .any(|t| t.encoding_lengths().is_none())
        {
            return Err(CodecError::InvalidData(
                "expected a nonempty set of valid lossless DC tables".into(),
            ));
        }
        write_table_stream(w, tables)
    }

    /// Encode an abbreviated Process 14 image using only installed DC tables.
    /// No DHT segments are written and the installed tables stay unchanged.
    /// Each component uses the compatible table with the lowest estimated bit
    /// count, regardless of `opts.optimize_huffman`. A missing category in
    /// any scan is reported before writing the image.
    pub fn encode_image(
        &self,
        planes: &[Component],
        width: u32,
        height: u32,
        opts: &EncodeOptions,
        w: &mut dyn Write,
    ) -> Result<(), CodecError> {
        write_planes(planes, width, height, opts, TableMode::Installed(self), w)
    }

    fn select_tables(
        &self,
        histograms: &[crate::huffman::Histogram],
    ) -> Result<[u8; 4], CodecError> {
        let mut selectors = [0; 4];
        for (slot, hist) in histograms.iter().enumerate() {
            selectors[slot] = self
                .dc
                .iter()
                .enumerate()
                .filter_map(|(id, table)| Some((table.as_ref()?.encoding_cost(hist)?, id as u8)))
                .min()
                .map(|(_, id)| id)
                .ok_or_else(|| {
                    CodecError::InvalidData(format!(
                        "no installed DC table covers scan component {slot}"
                    ))
                })?;
        }
        Ok(selectors)
    }
}

fn write_planes(
    planes: &[Component],
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    tables: TableMode<'_>,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    if !(1..=255).contains(&planes.len()) {
        return Err(CodecError::InvalidData(
            "expected 1 to 255 components".into(),
        ));
    }
    let ids: Vec<_> = planes.iter().map(|p| p.id).collect();
    let factors: Vec<_> = planes.iter().map(|p| p.sampling).collect();
    encode_components(
        &ids,
        &factors,
        |c| planes[c].samples.len(),
        |c, i| planes[c].samples[i],
        width,
        height,
        opts,
        tables,
        w,
    )
}

#[allow(clippy::too_many_arguments)]
fn encode_components(
    ids: &[u8],
    factors: &[(u8, u8)],
    len: impl Fn(usize) -> usize,
    pixel: impl Fn(usize, usize) -> u16,
    width: u32,
    height: u32,
    opts: &EncodeOptions,
    mut mode: TableMode<'_>,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    if width_usize == 0 || height_usize == 0 {
        return Err(CodecError::InvalidData(
            "image dimensions must be non-zero".into(),
        ));
    }
    if width_usize > 65535 || height_usize > 65535 {
        return Err(CodecError::InvalidData(
            "image dimensions exceed JPEG maximum (65535)".into(),
        ));
    }

    // --- Option validation (T.81 Table B.3 / B.2.2) --------------------------
    if !(2..=16).contains(&opts.precision) {
        return Err(CodecError::InvalidParameter {
            name: "precision",
            value: i64::from(opts.precision),
            allowed: "2..=16",
        });
    }
    let grids = scan::grids(width_usize, height_usize, factors)?;
    let sample_limit = 1u32 << opts.precision;
    for (c, g) in grids.iter().enumerate() {
        if ids[..c].contains(&ids[c]) {
            return Err(CodecError::InvalidData(
                "duplicate SOF3 component ID".into(),
            ));
        }
        let expected = g.width * g.height;
        if len(c) != expected {
            return Err(CodecError::DimensionMismatch {
                expected,
                actual: len(c),
            });
        }
        if let Some(value) = (0..expected)
            .map(|i| pixel(c, i))
            .find(|&v| u32::from(v) >= sample_limit)
        {
            return Err(CodecError::InvalidParameter {
                name: "sample_value",
                value: i64::from(value),
                allowed: "< 2^precision",
            });
        }
    }
    // Validate every scan and DRI before emitting any bytes.
    let defaults;
    let specs = if opts.scans.is_empty() {
        let size = if opts.separate_scans { 1 } else { ids.len() };
        defaults = (0..ids.len())
            .step_by(size)
            .map(|start| ScanSpec {
                components: (start..start + size).collect(),
                predictor: opts.predictor,
                point_transform: opts.point_transform,
                restart_interval_rows: opts.restart_interval_rows,
            })
            .collect::<Vec<_>>();
        &defaults
    } else {
        &opts.scans
    };
    let mut seen = [false; 256];
    let mut scans = Vec::new();
    for spec in specs {
        if !(1..=7).contains(&spec.predictor) {
            return Err(CodecError::InvalidParameter {
                name: "predictor",
                value: i64::from(spec.predictor),
                allowed: "1..=7",
            });
        }
        if spec.point_transform >= opts.precision {
            return Err(CodecError::InvalidParameter {
                name: "point_transform",
                value: i64::from(spec.point_transform),
                allowed: "< precision",
            });
        }

        if spec.components.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(CodecError::InvalidData(
                "scan components must follow frame order".into(),
            ));
        }
        for &c in &spec.components {
            if c >= ids.len() || std::mem::replace(&mut seen[c], true) {
                return Err(CodecError::InvalidData(
                    "invalid or repeated scan component".into(),
                ));
            }
        }
        let layout = scan::Layout::new(&grids, spec.components.iter().copied())?;
        let interval = u16::try_from(usize::from(spec.restart_interval_rows) * layout.columns)
            .map_err(|_| {
                CodecError::InvalidData(
                    "restart interval does not fit in the 16-bit DRI field".into(),
                )
            })?;
        let selectors = if let TableMode::Installed(installed) = &mode {
            let histograms = scan::histograms(&pixel, &layout, opts.precision, spec)?;
            installed.select_tables(&histograms)?
        } else {
            [0; 4]
        };
        scans.push((spec, layout, interval, selectors));
    }
    if seen[..ids.len()].contains(&false) {
        return Err(CodecError::InvalidData("missing scan component".into()));
    }

    let mut tables = Vec::new();

    write_image_start(w, ids.len(), opts.color_marker)?;
    w.write_all(&opts.metadata)?;
    write_sof3(
        w,
        width_usize,
        if opts.defer_height { 0 } else { height_usize },
        opts.precision,
        ids,
        factors,
    )?;

    let mut previous_interval = 0;
    for (index, (spec, layout, interval, mut selectors)) in scans.into_iter().enumerate() {
        let active = if let TableMode::Installed(installed) = &mode {
            installed.dc.each_ref().map(Option::as_ref)
        } else {
            if opts.optimize_huffman {
                let histograms = scan::histograms(&pixel, &layout, opts.precision, spec)?;
                (tables, selectors) = crate::huffman::scan_tables(&histograms);
            } else if index == 0 {
                tables.push(build_default_table());
            }
            let slots = std::array::from_fn(|id| tables.get(id));
            if let TableMode::Separate(target) = &mut mode {
                write_table_stream(*target, slots)?;
                mode = TableMode::Inline;
            } else if index == 0 || opts.optimize_huffman {
                write_dht(w, slots)?;
            }
            slots
        };
        if interval != previous_interval {
            write_dri(w, interval)?;
            previous_interval = interval;
        }
        write_marker(w, MARKER_SOS)?;
        let count = spec.components.len() as u8;
        w.write_all(&(6 + 2 * u16::from(count)).to_be_bytes())?;
        w.write_all(&[count])?;
        for (slot, &c) in spec.components.iter().enumerate() {
            w.write_all(&[ids[c], selectors[slot] << 4])?;
        }
        w.write_all(&[spec.predictor, 0, spec.point_transform])?;
        scan::encode_components(
            &mut *w,
            active,
            &selectors,
            &pixel,
            &layout,
            opts.precision,
            spec,
        )?;
        if index == 0 && opts.defer_height {
            write_marker(w, MARKER_DNL)?;
            w.write_all(&4u16.to_be_bytes())?;
            w.write_all(&(height as u16).to_be_bytes())?;
        }
    }
    write_marker(w, MARKER_EOI)?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Marker writers
// ---------------------------------------------------------------------------

fn write_marker(w: &mut dyn Write, marker: u16) -> Result<(), CodecError> {
    w.write_all(&marker.to_be_bytes())?;
    Ok(())
}

fn write_image_start(
    w: &mut dyn Write,
    components: usize,
    marker: ColorMarker,
) -> Result<(), CodecError> {
    let jfif;
    let adobe;
    let segment: Option<(u16, &[u8])> = match marker {
        ColorMarker::Auto if components == 1 => {
            jfif = crate::JfifHeader::default().payload()?;
            Some((MARKER_APP0, &jfif))
        }
        ColorMarker::Auto | ColorMarker::None => None,
        ColorMarker::Jfif(header) if matches!(components, 1 | 3) => {
            jfif = header.payload()?;
            Some((MARKER_APP0, &jfif))
        }
        ColorMarker::Adobe(header)
            if matches!((header.transform, components), (0, 3 | 4) | (1, 3) | (2, 4)) =>
        {
            adobe = header.payload();
            Some((MARKER_APP14, &adobe))
        }
        _ => {
            return Err(CodecError::InvalidData(
                "invalid JPEG color marker for component count".into(),
            ))
        }
    };
    write_marker(w, MARKER_SOI)?;
    if let Some((code, payload)) = segment {
        write_marker(w, code)?;
        w.write_all(&(payload.len() as u16 + 2).to_be_bytes())?;
        w.write_all(payload)?;
    }
    Ok(())
}

/// Write SOF3 (Start of Frame -- Lossless Huffman) marker segment.
fn write_sof3(
    w: &mut dyn Write,
    width: usize,
    height: usize,
    precision: u8,
    ids: &[u8],
    factors: &[(u8, u8)],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_SOF3)?;
    w.write_all(&(8 + 3 * ids.len() as u16).to_be_bytes())?;
    w.write_all(&[precision])?;
    w.write_all(&(height as u16).to_be_bytes())?;
    w.write_all(&(width as u16).to_be_bytes())?;
    w.write_all(&[ids.len() as u8])?;
    for (&id, &(h, v)) in ids.iter().zip(factors) {
        w.write_all(&[id, h << 4 | v, 0])?;
    }
    Ok(())
}

fn write_table_stream(
    w: &mut dyn Write,
    tables: [Option<&HuffmanTable>; 4],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_SOI)?;
    write_dht(w, tables)?;
    write_marker(w, MARKER_EOI)
}

/// Write DHT (Define Huffman Table) marker segment.
pub(crate) fn write_dht(
    w: &mut dyn Write,
    tables: [Option<&HuffmanTable>; 4],
) -> Result<(), CodecError> {
    write_marker(w, MARKER_DHT)?;
    // Each DC table has a selector byte, 16 code counts and the symbols.
    let length = 2 + tables
        .iter()
        .flatten()
        .map(|t| 17 + t.values.len() as u16)
        .sum::<u16>();
    w.write_all(&length.to_be_bytes())?;
    for (id, table) in tables.into_iter().enumerate() {
        let Some(table) = table else { continue };
        w.write_all(&[id as u8])?;
        w.write_all(&table.bits[1..])?;
        w.write_all(&table.values)?;
    }
    Ok(())
}

/// Write DRI (Define Restart Interval) marker segment (T.81 B.2.4).
fn write_dri(w: &mut dyn Write, restart_interval: u16) -> Result<(), CodecError> {
    write_marker(w, MARKER_DRI)?;
    // Length = 4 (2 length bytes + 2 interval bytes), then Ri.
    let mut data = [0u8; 4];
    data[0..2].copy_from_slice(&4u16.to_be_bytes());
    data[2..4].copy_from_slice(&restart_interval.to_be_bytes());
    w.write_all(&data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_writes_soi_and_eoi() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        // Starts with SOI
        assert_eq!(buf[0], 0xFF);
        assert_eq!(buf[1], 0xD8);
        // Ends with EOI
        let len = buf.len();
        assert_eq!(buf[len - 2], 0xFF);
        assert_eq!(buf[len - 1], 0xD9);
    }

    #[test]
    fn encode_contains_sof3() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        // Search for SOF3 marker 0xFFC3
        let has_sof3 = buf.windows(2).any(|w| w[0] == 0xFF && w[1] == 0xC3);
        assert!(has_sof3, "output should contain SOF3 marker");
    }

    #[test]
    fn encode_contains_dht() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        let has_dht = buf.windows(2).any(|w| w[0] == 0xFF && w[1] == 0xC4);
        assert!(has_dht, "output should contain DHT marker");
    }

    #[test]
    fn encode_contains_sos() {
        let pixels = vec![100u16, 200, 300, 400];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        let has_sos = buf.windows(2).any(|w| w[0] == 0xFF && w[1] == 0xDA);
        assert!(has_sos, "output should contain SOS marker");
    }

    #[test]
    fn encode_zero_dimension_fails() {
        let pixels: Vec<u16> = vec![];
        let mut buf = Vec::new();
        let result = encode(&pixels, 0, 10, &mut buf);
        assert!(result.is_err());
    }

    #[test]
    fn encode_nonempty_output() {
        let pixels = vec![0u16; 16];
        let mut buf = Vec::new();
        encode(&pixels, 4, 4, &mut buf).unwrap();
        // A valid JPEG must be longer than just SOI+EOI (4 bytes)
        assert!(buf.len() > 4);
    }

    #[test]
    fn sof3_encodes_dimensions() {
        let mut buf = Vec::new();
        write_sof3(&mut buf, 320, 240, 16, &[1], &[(1, 1)]).unwrap();
        // write_sof3 writes: marker(2) + data(11) = 13 bytes
        // Marker: FF C3 at [0..2]
        assert_eq!(buf[0], 0xFF);
        assert_eq!(buf[1], 0xC3);
        // Length bytes at [2..4] = 0x000B = 11
        assert_eq!(buf[2], 0x00);
        assert_eq!(buf[3], 0x0B);
        // Precision at [4]
        assert_eq!(buf[4], 16);
        // Height = 240 = 0x00F0 at [5..7]
        assert_eq!(buf[5], 0x00);
        assert_eq!(buf[6], 0xF0);
        // Width = 320 = 0x0140 at [7..9]
        assert_eq!(buf[7], 0x01);
        assert_eq!(buf[8], 0x40);
    }

    // -----------------------------------------------------------------------
    // EncodeOptions (J2)
    // -----------------------------------------------------------------------

    #[test]
    fn default_options_values() {
        let opts = EncodeOptions::default();
        assert_eq!(opts.predictor, 1);
        assert_eq!(opts.point_transform, 0);
        assert_eq!(opts.restart_interval_rows, 0);
        assert_eq!(opts.precision, 16);
    }

    fn opts(predictor: u8, point_transform: u8, precision: u8) -> EncodeOptions {
        EncodeOptions {
            predictor,
            point_transform,
            restart_interval_rows: 0,
            precision,
            ..EncodeOptions::default()
        }
    }

    #[test]
    fn options_write_ss_and_al() {
        // Encode with predictor 5 and point transform 2; confirm the SOS bytes.
        let pixels = vec![0u16, 4, 8, 12];
        let mut buf = Vec::new();
        encode_with_options(&pixels, 2, 2, &opts(5, 2, 12), &mut buf).unwrap();

        // Find SOS marker (0xFFDA); the 8-byte header follows.
        let pos = buf
            .windows(2)
            .position(|w| w[0] == 0xFF && w[1] == 0xDA)
            .expect("SOS present");
        // header layout: FF DA, len(2)=0008, ncomp=1, id=1, table=00, Ss, Se, Ah|Al
        assert_eq!(buf[pos + 7], 5, "Ss should equal predictor");
        assert_eq!(buf[pos + 8], 0, "Se should be 0");
        assert_eq!(
            buf[pos + 9],
            2,
            "Ah|Al low nibble should equal point transform"
        );

        // SOF3 precision byte.
        let sof = buf
            .windows(2)
            .position(|w| w[0] == 0xFF && w[1] == 0xC3)
            .expect("SOF3 present");
        assert_eq!(
            buf[sof + 4],
            12,
            "SOF3 precision should equal opts.precision"
        );
    }

    #[test]
    fn reject_predictor_out_of_range() {
        let pixels = vec![0u16; 4];
        let mut buf = Vec::new();
        assert!(matches!(
            encode_with_options(&pixels, 2, 2, &opts(0, 0, 16), &mut buf),
            Err(CodecError::InvalidParameter {
                name: "predictor",
                ..
            })
        ));
        buf.clear();
        assert!(matches!(
            encode_with_options(&pixels, 2, 2, &opts(8, 0, 16), &mut buf),
            Err(CodecError::InvalidParameter {
                name: "predictor",
                ..
            })
        ));
    }

    #[test]
    fn reject_precision_out_of_range() {
        let pixels = vec![0u16; 4];
        for p in [0u8, 1, 17] {
            let mut buf = Vec::new();
            assert!(
                matches!(
                    encode_with_options(&pixels, 2, 2, &opts(1, 0, p), &mut buf),
                    Err(CodecError::InvalidParameter {
                        name: "precision",
                        ..
                    })
                ),
                "precision {p} should be rejected"
            );
        }
    }

    #[test]
    fn reject_point_transform_ge_precision() {
        let pixels = vec![0u16; 4];
        let mut buf = Vec::new();
        assert!(matches!(
            encode_with_options(&pixels, 2, 2, &opts(1, 8, 8), &mut buf),
            Err(CodecError::InvalidParameter {
                name: "point_transform",
                ..
            })
        ));
    }

    #[test]
    fn reject_sample_exceeding_precision() {
        // precision 8 => samples must be < 256.
        let pixels = vec![10u16, 20, 300, 40];
        let mut buf = Vec::new();
        assert!(matches!(
            encode_with_options(&pixels, 2, 2, &opts(1, 0, 8), &mut buf),
            Err(CodecError::InvalidParameter {
                name: "sample_value",
                ..
            })
        ));
    }

    #[test]
    fn restart_interval_emits_dri_marker() {
        // Valid restart math (1 row x 4 width = 4 <= 65535); J4 emits DRI + RSTn.
        let pixels = vec![0u16; 16];
        let mut buf = Vec::new();
        let o = EncodeOptions {
            predictor: 1,
            point_transform: 0,
            restart_interval_rows: 1,
            precision: 16,
            ..EncodeOptions::default()
        };
        encode_with_options(&pixels, 4, 4, &o, &mut buf).unwrap();

        // DRI marker 0xFFDD carrying Ri = rows * width = 1 * 4 = 4, positioned
        // before SOS.
        let dri = buf
            .windows(2)
            .position(|w| w[0] == 0xFF && w[1] == 0xDD)
            .expect("DRI present");
        let sos = buf
            .windows(2)
            .position(|w| w[0] == 0xFF && w[1] == 0xDA)
            .expect("SOS present");
        assert!(dri < sos, "DRI must precede SOS");
        // Layout: FF DD, len(2)=0004, Ri(2).
        assert_eq!(
            &buf[dri + 2..dri + 4],
            &[0x00, 0x04],
            "DRI length must be 4"
        );
        assert_eq!(
            &buf[dri + 4..dri + 6],
            &[0x00, 0x04],
            "Ri must be rows*width"
        );
    }

    #[test]
    fn restart_interval_overflow_is_invalid() {
        // 100 rows x 1000 width = 100_000 does not fit the 16-bit DRI field.
        let pixels = vec![0u16; 1000];
        let mut buf = Vec::new();
        let o = EncodeOptions {
            predictor: 1,
            point_transform: 0,
            restart_interval_rows: 100,
            precision: 16,
            ..EncodeOptions::default()
        };
        assert!(matches!(
            encode_with_options(&pixels, 1000, 1, &o, &mut buf),
            Err(CodecError::InvalidData(_))
        ));
    }
}
