# JPEG Lossless Codec (jpegli)

Pure Rust implementation of JPEG Lossless (ITU-T T.81 Annex H) encoder and decoder.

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
jpegli = { package = "pure_jpegli", version = "3.1" }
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

For abbreviated SV1 images use `tables.decode_image_sv1`. A predictor
mismatch in any scan leaves the installed tables unchanged.
Use `let (image, history) = tables.decode_image_with_history(data, width, height)?;`
to record the active tables. `history[i].tables` snapshots all active DC destinations at the start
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
