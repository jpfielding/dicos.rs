# JPEG Lossless Codec (jpegli)

[![pure_jpegli total downloads](https://img.shields.io/crates/d/pure_jpegli)](https://crates.io/crates/pure_jpegli)
[![pure_jpegli recent downloads](https://img.shields.io/crates/dr/pure_jpegli)](https://crates.io/crates/pure_jpegli)
[![pure_jpegli dependent crates](https://img.shields.io/crates/dependents/pure_jpegli)](https://crates.io/crates/pure_jpegli/reverse_dependencies)
[GitHub dependents](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTAw)

Pure Rust implementation of JPEG Lossless (ITU-T T.81 Annex H) encoder and decoder.

The default `encode` feature enables pixel encoding and metadata writers.
Set `default-features = false` for decoding, marker inspection and
abbreviated stream splitting and reassembly.

## Conformance scope

This crate emits **conformant ITU-T T.81 Process 14 SV1** (non-hierarchical,
first-order) lossless streams by default for grayscale and RGB images. Supported:
predictors **1–7**, **point transform** (reduced-domain coding), and
**restart intervals** (row-aligned per H.1.1 — the DRI value is a multiple of
the scan width in MCUs). Precision `2..=16`. Interop is verified against
**libjpeg-turbo ≥ 3.0** (`cjpeg -lossless` / `djpeg`).

Use `decode_sv1`, `decode_rgb_sv1`, `decode_planes_sv1` or `decode_image_sv1` for DICOM transfer syntax
`1.2.840.10008.1.2.4.70`. They check predictor 1 at the start of every
scan. For general Process 14 (`.57`), `decode` and `decode_rgb` accept
all seven predictors.

Set `DecodeOptions::max_pixels` to bound the source width times the
resolved height, including a height supplied by DNL. Set `max_samples`
to bound the total native samples across components, including rounded-up
chroma sizes. The decoder checks both before allocating sample planes.
Zero leaves each limit at its default. The built-in ceiling of 2^28
samples always applies. Set `require_sv1` to require predictor 1
in every encountered scan. The region and packed output methods on
`DecodeOptions` check the full source even for a small crop. They leave
the destination unchanged if a limit or predictor check fails.

For abbreviated streams, pass the options to
`HuffmanTables::decode_image_with_options`,
`decode_image_with_history_and_options` or `join_image_with_options`.
A failed decode leaves the installed Huffman tables unchanged.

For previews, `DecodeOptions::default().decode_preview(data, width, height)`
can retain samples up to EOF in an entropy scan or between component scans.
If entropy decoding fails before a scheduled restart, the preview skips
the remaining samples in that interval and resumes only at the expected
restart marker. It never searches past another marker to find a match.
Check `preview.incomplete` and `preview.valid[component][sample]` before
using `preview.image.planes[component].samples[sample]`. Missing samples
are zero. A true mask entry indicates a decoded sample and provides no
integrity guarantee. Invalid headers and restart markers still cause errors.

For a known faulty 16-bit encoder, start with `DecodeOptions::default()`
and call `options.decode_image(data, width, height)`. Enable
`predictor_overflow` for signed neighbor arithmetic in predictors 4–7
(DCMTK `+w6`) or `cornell` for the 17-bit Huffman overflow code and
extra half-range amplitudes (DCMTK `+wc`). Both apply only at 16 effective
bits. Neither is automatic. Enabling either on a conforming stream can
silently change pixels. Tests use synthetic malformed frames and DCMTK 3.7.1.

Use `decode_into(data, width, height, components, output, stride)` for
interleaved u16 output in frame order. Stride counts samples, including
padding. A 5-pixel RGB row needs 15 samples, so two rows at stride 16
require at least 31 samples. Use `read_header(data)?.output_len(stride)`
for this minimum u16 sample count or `output_len_u8(stride)` for bytes
at 2–8 bits. Both use SOF3 dimensions and return `None` for deferred
height, invalid stride or excessive size. Padding is preserved. The decoder retains
native planes but allocates no intermediate interleaved image. Use
`decode_sv1_into` for strict predictor 1 validation.

For a full-resolution rectangle use
`decode_region_into(data, (width, height), region, components, output, stride)`
with a nonempty `Region { x, y, width, height }`. The dimensions tuple
describes the original frame. The decoder reads every scan for prediction
and validation, retaining only the selected native area and prediction rows.
Use `decode_sv1_region_into` to require predictor 1. Both functions have
`_u8` variants and preserve the entire destination on error. After the last
scan the decoder checks intervening markers up to EOI. For compatibility,
complete entropy data can still end without a terminal EOI.

For the same full-resolution input layout, use
`encode_strided(pixels, width, height, component_ids, stride, options, writer)`.
Use `&[1]` for grayscale or `b"RGB"` for RGB. Padding is skipped directly.

For byte buffers, use `encode_strided_u8`, `decode_into_u8`, or
`decode_sv1_into_u8` with the same arguments and layout. Set the encoder
precision explicitly to 2–8 bits. These APIs reject higher precisions
even when every sample would fit in a byte.

For RGB, BGR, RGBA, BGRA, ARGB or ABGR rows, use `PackedRgb`. Set
`stride` in samples (zero for tight rows) and `bottom_up` for reversed
row order. Encoding reads RGB directly and skips the fourth lane.
Decoding treats three planes as RGB in frame order and repeats grayscale
across all three lanes. A fourth lane receives the maximum sample at
the JPEG precision. Row padding is preserved.

```rust
use jpegli::{EncodeOptions, PackedRgb, RgbFormat};

let layout = PackedRgb { format: RgbFormat::Bgra, stride: 5, bottom_up: true };
let mut opts = EncodeOptions::default();
opts.precision = 8;
let pixels = [1, 2, 3, 0, 42, 4, 5, 6, 0];
let mut jpeg = Vec::new();
layout.encode_u8(&pixels, (1, 2), &opts, &mut jpeg)?;
let mut output = vec![42; layout.required_samples(1, 2).unwrap()];
layout.decode_sv1_into_u8(&jpeg, (1, 2), None, &mut output)?;
assert_eq!(output, [1, 2, 3, 255, 42, 4, 5, 6, 255]);
# Ok::<(), jpegli::error::CodecError>(())
```

Pass `Some(region)` for a crop and size the destination with the region
dimensions. Use `encode` and `decode_into` for 16-bit sample buffers.

Set `EncodeOptions::optimize_huffman` to `true` to count prediction errors
in an extra pass over each scan. The encoder compares every grouping of
the scan components, including the cost of the table headers. For example,
red and blue can share a table while green uses its own.
Byte stuffing and padding can change the final size. The default uses a
fixed table and reads the samples once.

RGB uses a single interleaved scan by default. Set `EncodeOptions::separate_scans`
to emit one scan per channel. The decoder assembles channels in frame order.

Use `EncodeOptions::scans` to mix interleaved and single-component scans.
A nonempty list supplies the predictor, point transform and restart interval
for each scan and overrides the corresponding global fields and `separate_scans`.
Component indices start at zero. Each component must occur once. Within
a scan the indices must increase in frame order. The order of whole scans
can vary. Use `decode_image` to read the native planes, precision and scan list.

```rust
use jpegli::{decode_image, encode_rgb, EncodeOptions, ScanSpec};

let mut opts = EncodeOptions::default();
opts.precision = 8;
opts.scans = vec![
    ScanSpec { components: vec![1], predictor: 1, point_transform: 0, restart_interval_rows: 2 },
    ScanSpec { components: vec![0, 2], predictor: 7, point_transform: 0, restart_interval_rows: 0 },
];
let mut bytes = Vec::new();
encode_rgb(&[[10, 20, 30]; 64], 8, 8, &opts, &mut bytes)?;
let decoded = decode_image(&bytes, 8, 8)?;
assert_eq!(decoded.scans, opts.scans);
# Ok::<(), jpegli::error::CodecError>(())
```

Set `EncodeOptions::defer_height` to write a zero SOF3 height and place
the 16-bit line count immediately after the first scan in a DNL segment.
The decoder checks the final height against the caller's dimensions,
including when DNL redefines a nonzero SOF3 height (T.81 B.2.5).
The decoder reads the first two payload bytes as the line count and skips
any additional bytes within the declared DNL length (Table B.10).

Use `encode_with_options` to change encoder settings. Plain `encode`
uses predictor 1, no point transform, no restarts and 16-bit precision. Note: the
`.70` transfer syntax specifically means predictor 1, so registry encodes pin
defaults to keep the emitted UID truthful.

## Features

- **Lossless compression** using differential pulse code modulation (DPCM)
- **Predictors 1-7** supported for optimal compression
- **Point transform** and **row-aligned restart intervals**
- **Huffman entropy coding** for prediction residuals
- Grayscale, RGB and native sampled components, precision `2..=16`
- **DICOS/DICOM compatible**: Transfer Syntax `1.2.840.10008.1.2.4.70`
- **Pure Rust**: No external codec dependencies

## Transfer Syntax

DICOM UID: `1.2.840.10008.1.2.4.70` (JPEG Lossless, Non-Hierarchical, Process 14 SV1)

## Usage

Add the package under the plain import name:

```toml
[dependencies]
jpegli = { package = "pure_jpegli", version = "4.0" }
```

### Encoding

```rust
use jpegli::encode;

// Encode with predictor 1 (left neighbor)
let pixels = vec![100u16, 200, 300, 400];
let mut compressed = Vec::new();
encode(&pixels, 2, 2, &mut compressed).unwrap();
```

### Decoding

```rust
use jpegli::decode;

let (decoded, width, height) = decode(&compressed, 2, 2).unwrap();
assert_eq!(decoded, pixels);
```

## Predictors

JPEG Lossless defines 7 predictors based on up to three neighboring samples:

```
      Rc  Rb
      Ra   x
```

Where:
- **Ra** = sample immediately to the left of `x`
- **Rb** = sample immediately above `x`
- **Rc** = sample diagonally above-left of `x` (above Ra, left of Rb)

| Selection | Formula | Name |
|-----------|---------|------|
| 1 | Ra | Left |
| 2 | Rb | Above |
| 3 | Rc | Above-left |
| 4 | Ra + Rb - Rc | Linear interpolation |
| 5 | Ra + (Rb - Rc) / 2 | Weighted left + half vertical gradient |
| 6 | Rb + (Ra - Rc) / 2 | Weighted above + half horizontal gradient |
| 7 | (Ra + Rb) / 2 | Average of left and above |

The default encoding uses predictor 1 (left neighbor). For the first row,
prediction uses the previous sample in scan order. For the first pixel,
prediction uses 2^(precision-1) as the initial value.

## Supported Image Types

| Pixel Type | Precision | Components | Description |
|------------|-----------|------------|-------------|
| `u16` | `2..=16` bits | 1 (`Nf = 1`) | single-component grayscale |
| `[u16; 3]` | `2..=16` bits | 3 | interleaved RGB via `encode_rgb` and `decode_rgb` |
| `Component` | `2..=16` bits | 1–255 | Native planes via `encode_planes` and `decode_planes` |

### Component sampling

`decode_planes` returns each component in frame order with its identifier,
horizontal and vertical sampling factors, and original row-major samples.
For a 13 × 9 frame with factors (2, 2), (1, 1), (1, 1), the three planes
measure 13 × 9, 7 × 5 and 7 × 5. The codec handles edge padding internally.
`decode_rgb` expands three planes using nearest-neighbor sampling and leaves
color conversion to the caller.

`encode_planes` takes the original planes. It performs no downsampling.
An interleaved scan can contain up to four components and ten samples per MCU.
Use explicit groups or `separate_scans` for larger layouts. Restart intervals count MCU rows
in each scan, so the DRI value can change between planes.
See [T.81 A.2, B.2 and H.1](https://www.w3.org/Graphics/JPEG/itu-t81.pdf).

### Abbreviated streams

For standalone JPEG Lossless sequences, `encode_abbreviated` writes two
streams following [T.81 B.4 and B.5](https://www.w3.org/Graphics/JPEG/itu-t81.pdf).
Install the table stream into a fresh `HuffmanTables` with `install`, then call
`decode_image` on that object for each image in sequence. The decoder retains
the four DC table destinations across successful calls. Per-image restart
intervals and scan settings reset for the next image. Optimized scans may
replace earlier tables, so install the matching table stream before decoding
each independently encoded image.

For an existing standalone image, `split_jpeg_tables(frame)?` returns
`(tables, image)` without decoding pixels. Install the extracted tables
before decoding the abbreviated image. Definitions between scans stay
in the image, as do restart intervals, metadata and entropy bytes.

Use `tables.join_image(data, width, height)?` to produce a standalone image.
The method validates by decoding once, then inserts only inherited DC
definitions after leading metadata. All original scan bytes and embedded
table replacements remain intact. The installed tables stay unchanged.

For abbreviated SV1 images use `tables.decode_image_sv1`. A predictor
mismatch in any scan leaves the installed tables unchanged.
Use `let (image, history) = tables.decode_image_with_history(data, width, height)?;`
to record the active tables. Use `decode_image_sv1_with_history` to require
predictor 1 in every scan while capturing those same snapshots.
`history[i].tables` snapshots all active DC destinations at the start
of scan `i`, including inherited definitions. `history[i].selectors[j]`
identifies the destination used by `image.scans[i].components[j]`.
Use `history[i].tables.write_tables(&mut snapshot)?` to export an
earlier definition even after a later scan replaces it.

Use `tables.write_tables(&mut snapshot)?` after a successful decode to
save the current DC definitions, including their destination IDs. Install
that snapshot in a fresh decoder to resume at the next abbreviated image.
It contains only the latest definition for each destination.

To reuse installed tables across a sequence, call
`tables.encode_image(&planes, width, height, &options, &mut image)?`.
This writes an abbreviated image without table definitions. It checks
all scans before writing and chooses the compatible DC table with the
lowest estimated bit count for each component. The table set stays
unchanged even when `optimize_huffman` is enabled. If a component needs
a category missing from every compatible table, provide a new table set
or encode a self-contained image. DICOM frame writers always include
their own tables.

## JPEG Lossless Stream Format

```
SOI  - Start of Image (0xFFD8)
SOF3 - Start of Frame, Lossless Huffman (0xFFC3)
       Precision, height, width, components
DHT  - Define Huffman Table (0xFFC4)
       Table class, table ID, code counts, code values
SOS  - Start of Scan (0xFFDA)
       Component selector, predictor selection, point transform
[entropy-coded DPCM differences]
EOI  - End of Image (0xFFD9)
```

The SOF3 marker (0xFFC3) distinguishes JPEG Lossless from other JPEG modes.
The entropy-coded segment contains Huffman-coded prediction residuals, where
each residual is the difference between the actual pixel value and the
predicted value from the selected predictor.

## Architecture

```
jpegli/src/
  lib.rs      # Public API (encode, decode, TRANSFER_SYNTAX_UID)
  encode.rs   # Encoder: DPCM prediction + Huffman output
  decode.rs   # Decoder: Huffman input + DPCM reconstruction
  huffman.rs  # Huffman table construction and coding
  scan.rs     # Scan-level encode/decode (SOS segment processing)
  error.rs    # Error types
```

## References

- ITU-T Rec. T.81 | ISO/IEC 10918-1 (JPEG), Annex H (Lossless Mode)
- DICOM Transfer Syntax: `1.2.840.10008.1.2.4.70` (JPEG Lossless, First-Order Prediction, Process 14 SV1)

### APP and COM metadata

Use `EncodeOptions::add_marker` and `add_icc_profile` to write metadata
during encoding. Each image gets the configured segments in call order
after its optional color marker and before SOF3. Abbreviated images retain
the metadata in the image stream. The tables stream is unchanged.

```rust
let mut options = jpegli::EncodeOptions::default();
options.add_marker(0xfe, b"sensor 2")?;
let mut frame = Vec::new();
jpegli::encode_with_options(&[10, 20], 2, 1, &options, &mut frame)?;
# Ok::<(), jpegli::error::CodecError>(())
```

`add_marker` accepts APP0–APP15 and COM. Configure JFIF and Adobe markers
with `color_marker`. Use `add_icc_profile` for one nonempty profile of up
to 255 chunks. These methods copy the supplied bytes into the options.
`clear_metadata()` removes added markers and the profile, leaving the
color marker setting intact.

`visit_markers(frame, |code, payload| ...)` borrows each APP or comment
payload in file order across all scans. `write_marker(frame, 0xfe, b"note")`
returns a copy with a comment after any leading metadata. APP codes are
`0xe0..=0xef`. Payloads may contain up to 65,533 bytes. Both functions
check marker framing through EOI without decoding pixels.

Set `EncodeOptions::color_marker` before encoding to control the first
application marker. `ColorMarker::Auto` keeps the original output, JFIF
1.01 for grayscale and no color marker for other inputs. Use
`ColorMarker::None` to omit the marker or `ColorMarker::Jfif(header)` for
grayscale or YCbCr. `ColorMarker::Adobe(AdobeHeader::default())` writes
APP14 with transform 0 for direct RGB or CMYK. Set `transform` to 1 for
YCbCr or 2 for YCCK. Supply samples in the indicated color space. The
encoder performs no conversion or inversion. Abbreviated streams carry
this marker in the image, outside the shared tables.

`read_adobe_header` returns the version, flags and transform from a single
Adobe APP14. It preserves unknown transform values for inspection and
rejects malformed or duplicate Adobe markers.

For grayscale or YCbCr frames, `read_jfif_header` reads the APP0 version
and pixel density. `write_jfif_header` inserts or updates those fields
without changing an existing RGB thumbnail or any encoded samples.
`JfifHeader::default()` selects version 1.01 with square pixels.
Both helpers reject duplicate JFIF markers and malformed thumbnail lengths.

Use `write_icc_profile(frame, profile)` to add up to 255 numbered APP2
chunks. `read_icc_profile(frame)` borrows a single chunk or assembles the
bytes in sequence order across scans. To replace an existing profile use
`replace_icc_profile(frame, Some(profile))`, or pass `None` to remove it.
These operations leave compressed samples unchanged.
