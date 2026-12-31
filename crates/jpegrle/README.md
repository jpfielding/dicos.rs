# DICOM RLE Codec

[![pure_jpegrle total downloads](https://img.shields.io/crates/d/pure_jpegrle)](https://crates.io/crates/pure_jpegrle)
[![pure_jpegrle recent downloads](https://img.shields.io/crates/dr/pure_jpegrle)](https://crates.io/crates/pure_jpegrle)
[![pure_jpegrle dependent crates](https://img.shields.io/crates/dependents/pure_jpegrle)](https://crates.io/crates/pure_jpegrle/reverse_dependencies)
[GitHub dependents](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4ODky)

Pure Rust implementation of DICOM RLE (Run Length Encoding) using PackBits compression.

The default `encode` feature includes all writers. Set `default-features = false`
for a decoder-only build.

## Features

- **Lossless compression** using PackBits algorithm
- **1-, 8- and 16-bit** grayscale with `encode_gray` and `decode`
- **8-bit and 16-bit** RGB images and a 32-bit extension for grayscale and RGB
- Independent PackBits coding for each row, with even-length segment padding
- Raw byte planes with all 1–15 RLE header slots
- **Byte-plane separation** for 16-bit images (improved compression)
- **DICOS/DICOM compatible**: Transfer Syntax `1.2.840.10008.1.2.5`
- **Pure Rust**: No external codec dependencies

## Transfer Syntax

DICOM UID: `1.2.840.10008.1.2.5` (RLE Lossless)

## Usage

Add the package under the plain import name:

```toml
[dependencies]
jpegrle = { package = "pure_jpegrle", version = "4.0" }
```

### Encoding

All encoders make two passes over the input. The first measures segment
offsets for the header. The second writes compressed rows directly to any
`Write` sink, including non-seekable streams. Scratch memory scales with row
width. Raw planes use one compressed row buffer. Typed grayscale and RGB
inputs also use one byte row for sample extraction. Wrap a file in
`BufWriter` to combine small writes.

```rust
use jpegrle::encode;

let pixels: Vec<u16> = vec![100, 200, 300, 400];
let mut compressed = Vec::new();
encode(&pixels, 2, 2, &mut compressed).unwrap();
```

### Decoding

```rust
use jpegrle::decode;

// Width and height must be provided (not stored in RLE stream)
let (decoded, width, height) = decode(&compressed, 2, 2).unwrap();
assert_eq!(decoded, pixels);
```

When Bits Allocated is available, call `decode_gray(data, width, height, bits)`
to validate the segment count and binary padding bits. The decoder checks
header offsets, run boundaries and expanded length. The encoder pads each
segment to an even byte count per [PS3.5 G.3](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_G.3.html).
The decoder also accepts frames with unpadded internal segments, as found in
`rtdose_rle.dcm`, when segment offsets and decoded lengths agree.
Use `decode_byte_planes_strict(data, width, height)` to require even segment
lengths and nonzero dimensions. The default APIs allow zero width or height
only with empty sample buffers and empty segments.

## RLE Algorithm

DICOM RLE uses the PackBits algorithm, a simple run-length encoding scheme
that compresses data by replacing repeated byte sequences with a control byte
and a single copy of the repeated value.

| Control Byte | Action |
|--------------|--------|
| 0 to 127 | Copy next (n+1) bytes literally |
| -1 to -127 | Repeat next byte (-n+1) times |
| -128 | No operation (padding) |

### RGB

`encode_rgb` and `decode_rgb` use row-major `[u16; 3]` triplets and an
explicit bit depth of 8 or 16. Each channel occupies one or two segments,
in RGB order with the most significant byte first. `encode_rgb32` and
`decode_rgb32` use `[u32; 3]` and four segments per channel.

### 16-bit Image Handling

For 16-bit grayscale images, pixels are split into two segments:
1. **Segment 1**: High bytes of all pixels
2. **Segment 2**: Low bytes of all pixels

This byte-plane separation improves compression because adjacent high bytes
often have similar values. For example, a row of 16-bit pixels where values
change slowly will have many identical high bytes, producing long runs that
PackBits compresses efficiently.

### Raw byte planes

`encode_byte_planes` and `decode_byte_planes` handle the full 1–15 segment
range of the [Annex G header](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_G.5.html).
Each plane has one byte per pixel in row-major order. Supply all bytes for
each component in descending significance before the next component.

```rust
let planes = [[0x12, 0x56], [0x34, 0x78]];
let mut frame = Vec::new();
jpegrle::encode_byte_planes(&planes, 2, 1, &mut frame).unwrap();
assert_eq!(jpegrle::decode_byte_planes(&frame, 2, 1).unwrap(), planes);
assert_eq!(jpegrle::decode_gray(&frame, 2, 1, 16).unwrap(), [0x1234, 0x5678]);
```

The header records only segment count and offsets. Use the typed APIs to
check the expected plane count against the dataset. The caller must choose
a layout permitted by [PS3.5 Table 8.2.2-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.2.html)
for a standard DICOM Photometric Interpretation.

## DICOM RLE Format

```
Header (64 bytes):
  Bytes 0-3:   Number of segments (uint32 LE)
  Bytes 4-7:   Offset to segment 1
  Bytes 8-11:  Offset to segment 2
  ...
  Bytes 60-63: Offset to segment 15 (if present)

Segments:
  [PackBits compressed data for segment 1]
  [PackBits compressed data for segment 2]
  ...
```

The header always occupies 64 bytes regardless of the number of segments.
Up to 15 segment offsets can be stored (bytes 4-63, four bytes each).

## Architecture

```
jpegrle/src/
  lib.rs       # Public API (encode, decode, TRANSFER_SYNTAX_UID)
  encode.rs    # Encoder: pixel splitting + PackBits compression
  decode.rs    # Decoder: PackBits decompression + pixel reassembly
  packbits.rs  # PackBits run-length encoding/decoding
  error.rs     # Error types
```

## References

- DICOM Part 5, Section 8.2.2 / Annex G (RLE Compression)
- DICOM Transfer Syntax: `1.2.840.10008.1.2.5` (RLE Lossless)
- Apple PackBits compression format

For nonstandard least-significant-byte-first streams (DCMTK `dcmdrle +br`),
use `SegmentOrder::LsbFirst.decode_gray(data, width, height, bits)` or the
corresponding `decode_rgb`, `decode_gray32`, or `decode_rgb32` method.
Free functions retain standard MSB-first decoding. Raw planes stay in wire order.

### Strided region reads

`decode_region_into` checks the entire frame with strict segment and row
validation. It copies only the selected bytes directly into caller buffers,
without allocating a decoded row or frame. Supply one buffer per segment in
wire order. The final row needs no trailing padding. The decoder validates all
segments before a second pass writes the crop. Errors leave every output
buffer unchanged, including row padding.

```rust
let mut frame = Vec::new();
jpegrle::encode_byte_planes(&[[1, 2, 3, 4, 5, 6]], 3, 2, &mut frame)?;
let mut plane = [0; 5];
jpegrle::decode_region_into(&frame, 3, 2, 1..3, 0..2, 3, &mut [&mut plane])?;
assert_eq!(plane, [2, 3, 0, 5, 6]);
Ok::<(), jpegrle::error::CodecError>(())
```

For typed output, use `SegmentOrder::MsbFirst` with `decode_gray_region_into`,
`decode_rgb_region_into`, `decode_gray32_region_into` or
`decode_rgb32_region_into`. The stride counts pixels, including for RGB.
The same validation and output guarantees apply. For example,
the following crop preserves the padding between rows.

```rust
use jpegrle::{encode_gray_strided, SegmentOrder};
let mut frame = Vec::new();
encode_gray_strided(&[1, 2, 3, 999, 4, 5, 6], 3, 2, 8, 4, &mut frame)?;
let mut pixels = [99; 5];
SegmentOrder::MsbFirst.decode_gray_region_into(
    &frame, (3, 2), 1..3, 0..2, 8, 3, &mut pixels,
)?;
assert_eq!(pixels, [2, 3, 99, 5, 6]);
Ok::<(), jpegrle::error::CodecError>(())
```

### Strided region writes

Use `encode_gray_strided`, `encode_rgb_strided`, `encode_gray32_strided`
or `encode_rgb32_strided` for typed input. Pass the stride in pixels before
the writer. Only active samples are checked and encoded.

Use `encode_byte_planes_strided(&planes, width, height, stride, &mut out)`
for positive-sized planes in segment order. Each input slice begins at the
first selected byte. The encoder skips padding between rows and ignores
trailing bytes. It compresses each row twice to calculate segment offsets
before writing, with a single reusable row buffer.

### Streaming a single segment

When you already have validated frame offsets, `decode_segment_into`
accepts a `Read` source positioned at the first control byte of a segment.
It reads through fragmented literal and repeat runs without buffering the
compressed plane. Pass the byte distance to the next offset or frame end,
including any zero pad. The output length determines the number of rows.
On failure some output bytes may already have changed.

```rust
let mut input = &[255, 7, 255, 8, 255, 9][..];
let mut plane = [0; 4];
jpegrle::decode_segment_into(&mut input, 4, 2, &mut plane)?;
assert_eq!(plane, [7, 7, 8, 8]);
assert_eq!(input, [255, 9]);
Ok::<(), jpegrle::error::CodecError>(())
```

### Independent 32-bit checks

Run `cargo test -p dicos --features rle --test dcmtk wide_rle_both_directions -- --ignored`
with DCMTK installed to check two-frame grayscale and RGB in both directions.
The public fixture suite also compares 32-bit RGB against the 8-bit reference.
