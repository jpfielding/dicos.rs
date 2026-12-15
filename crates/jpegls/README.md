# JPEG-LS Codec

Pure Rust JPEG-LS encoder and decoder with T.87 baseline coding and
[T.870 Part 2 extensions](#jpeg-ls-part-2-scan-extensions).

## Conformance scope

The default T.87 mode supports LSE ID=1 presets
(MAXVAL/T1/T2/T3/RESET) on encode and decode, run mode, near-lossless, sample
precision `2..=16`, for:

- **Single-component** images (`Nf = 1`) — `encode` / `decode`, and
  `encode_image` / `decode_image`.
- **Multi-component** images with 2 to 255 full-resolution planes through
  `encode_image` and `decode_image`. Each planar scan carries one component.
  Line and sample scans group two to four components. Each scan may
  select its own components, interleave mode and NEAR value.

Use `EncodeOptions::component_ids` to set unique byte identifiers in frame
order. An empty list assigns 1 through N. Scan indices and mapping tables
still follow zero-based plane order. `decode_sampled_image` returns the
original IDs, HP color transform and Annex F lifting transform alongside
the restored samples.

Use `EncodeOptions::scans` for explicit scan order. The default empty
list uses the frame-wide `interleave_mode`, `near` and `point_transform` settings.
An explicit list overrides all three and must cover every zero-based component index once.
For example, this keeps the first plane lossless and allows an error of
two on the remaining planes.

```rust
use jpegls::{decode_sampled_image, encode_image, EncodeOptions, InterleaveMode, ScanSpec};

let mut opts = EncodeOptions::default();
opts.scans = vec![
    ScanSpec { components: vec![0], interleave_mode: InterleaveMode::Planar, near: 0, point_transform: 0 },
    ScanSpec { components: vec![1, 2], interleave_mode: InterleaveMode::Line, near: 2, point_transform: 0 },
];
let mut data = Vec::new();
encode_image(&[11, 12, 21, 22, 31, 32], 2, 1, 3, &opts, &mut data)?;
let image = decode_sampled_image(&data)?;
assert_eq!(image.scans, opts.scans);
assert_eq!(image.near, 2);
# Ok::<(), jpegls::CodecError>(())
```

Decoded samples stay in frame order. Both image APIs report the first
scan's `interleave_mode` and the largest `near` across scans. Use
`decode_sampled_image` for the full scan list.

The T.87 encoder uses an LSE ID=4 segment when either dimension exceeds
65,535. The decoder accepts two-, three- and four-byte dimensions. Each
plane is limited to 2²⁸ pixels and predictor rows to 512 MiB per scan.
The DICOM dataset API retains its 16-bit Rows and Columns limits.

For standalone grayscale streams, `decode_standalone` infers each zero
dimension from the stream and checks any supplied dimension before decoding.
Inferred sizes use the 64 MiB output limit. Use `decode` when both dimensions
are known or `decode_image_with_options` to choose a different limit.

Use `encode_sampled_image` and `decode_sampled_image` for native planes.
Each component has horizontal and vertical sampling factors from 1 through 4.
Its width is the frame width times its horizontal factor divided by the largest
horizontal factor, rounded up. Height follows the same rule. Each `Plane`
reports its dimensions and offset in the concatenated sample buffer.
`decode_image` expands planes by repeating samples, mapping x to
`floor(x * Hi / Hmax)` and y to `floor(y * Vi / Vmax)`.
Sample interleave requires equal stored dimensions within that scan.
HP transforms require equal sampling factors across all three components.

Set `EncodeOptions::presets` to `Some(PresetParameters { max_value: 255,
thresholds: [9; 3], reset: 31 })` to emit custom coding parameters.
The default encoder omits the LSE ID=1 segment. An explicit RESET of zero
selects the default count of 64, as specified in T.87 Table C.2.

Set `EncodeOptions::restart_interval_rows` to reset the predictor and
statistics every N MCU rows. Line interleave groups Vi lines per component. Zero disables restart markers. Decoding checks
restart order for every scan. The decoder accepts changes to the restart
interval and LSE presets between scans.

To write those changes, set `EncodeOptions::scan_parameters` to one
`ScanParameters` per scan in codestream order. These replace both global
settings. The default empty list keeps the global settings. Each entry
accepts a 32-bit restart interval and its own presets. The encoder writes
a new marker only when a setting changes, including a return to defaults.
`decode_sampled_image` reports the parameters alongside `scans`. Mapping
tables must match the MAXVAL of the scan using them.

```rust
use jpegls::{encode_image, EncodeOptions, ScanParameters};

let mut opts = EncodeOptions::default();
let mut first = ScanParameters::default();
first.presets.reset = 31;
first.restart_interval_rows = 2;
opts.scan_parameters = vec![first, ScanParameters::default()];
let mut stream = Vec::new();
encode_image(&[0; 64], 4, 8, 2, &opts, &mut stream)?;
# Ok::<(), jpegls::CodecError>(())
```

### Point transforms

Set `point_transform` on `EncodeOptions` or each `ScanSpec` to discard
0–15 low bits before prediction. T.87 uses the original precision for
the frame and default MAXVAL. Explicit MAXVAL limits the shifted samples.
Decoding restores the scale and clips any near-lossless overshoot to
the frame range. A transformed scan cannot also use mapping tables.
The HP color extensions and scans containing lifted components require
a zero point transform. Other components can use separate point-transformed scans.

NEAR applies in the shifted domain. For example, discarding two bits
with NEAR one permits an absolute error of seven in the original units.
Use `ScanSpec::max_error()` for this bound and `EncodeOptions::is_lossless()`
to check every scan. Use `decode_lossless` or
`decode_lossless_image_with_options` to reject any nonzero shift or NEAR.
Leave the shift at zero for readers such as CharLS that reject nonzero Al.

### Deferred heights and color transforms

Set `EncodeOptions::defer_height` to write the height in a Define Number
of Lines (DNL) segment immediately after the first scan. T.87 decoding
accepts two-, three- and four-byte line counts when the frame height is
zero. The same size limits apply. Leave this option off for interoperability.
Some CharLS versions reject single-scan streams with DNL.

Alternatively, set `EncodeOptions::defer_height_lse` to write an LSE ID 4
with the width and zero height before the first scan, followed immediately
after that scan by an LSE with both dimensions (T.87 Table C.5).
Choose only one deferred-height option. The decoder also accepts an LSE
that completes the height before the first scan or repeats the SOF55
width while supplying the missing height.

For lossless line or sample interleaved RGB at 8 or 16 bits, set
`EncodeOptions::color_transform` to `ColorTransform::Hp1`, `Hp2` or
`Hp3` to emit the optional APP8 `mrfx` extension. Decoding automatically
reverses the transform.

### Mapping tables

Use `decode_mapped_image` for T.87 images with lookup tables. It retains
each plane's indices and exposes mapped entries as opaque bytes. The
application defines how to interpret the bytes. The ordinary grayscale
and image decoders validate unused table definitions without copying their
contents. They reject scans that select a table to prevent confusing
indices with intensities.

```rust
use jpegls::{decode_mapped_image, encode_with_options, EncodeOptions, MappingTable};

let mut opts = EncodeOptions::default();
opts.precision = Some(2);
let colors = vec![0,0,0, 255,0,0, 0,255,0, 0,0,255];
opts.mapping_tables = vec![Some(MappingTable::new(1, 3, colors)?)];
let mut data = Vec::new();
encode_with_options(&[2, 1, 0, 3], 2, 2, &opts, &mut data)?;
let mapped = decode_mapped_image(&data)?;
assert_eq!(mapped.entries(0).unwrap().next(), Some(&[0, 255, 0][..]));
# Ok::<(), jpegls::CodecError>(())
```

Pass one optional table per frame component. A selected table needs
`MAXVAL + 1` entries of 1–255 bytes each at scan start. Later changes to
MAXVAL leave the selected table in place. All input and reconstructed
indices must fit that table. If a later strip increases MAXVAL beyond
the table range, the near-lossless encoder buffers and decodes the frame
to check the reconstructed indices before writing. The encoder writes each ID once
unless a later scan changes its definition. Components in a single
scan must agree on the definition. For CharLS interoperability, use
distinct IDs for different tables. Some readers reject redefinitions
even across scans.
The encoder splits long tables on entry boundaries. Decoding also
handles CharLS streams that split entries across full-length segments.

For abbreviated images, set `external_mapping_tables` and send the
tables separately with `encode_mapping_tables`. Read them with
`decode_mapping_tables` and pass them to `decode_mapped_image_with_options`.
For a mix of embedded and external tables, leave `external_mapping_tables`
false and list the external IDs in `external_mapping_table_ids`. For
example, `vec![7]` omits only ID 7 from the image. Each external ID must
have the same definition throughout the image.

The sample budget excludes the table bytes. Each table is limited to
65,536 entries and shared across its referring components.

### JPEG-LS Part 2 scan extensions

The T.870 encoder selects SOF57 when an extension is requested. Leave
these settings at their defaults to emit T.87 streams. The decoder
recognizes the extensions from the LSE segments.

- `scan_coding` selects one `EntropyCoding` method per scan in wire order.
  For example, `vec![EntropyCoding::Arithmetic, EntropyCoding::ExtendedGolomb,
  EntropyCoding::Golomb]` switches methods twice for three planar scans.
  Leave the frame-wide `arithmetic` and `extended_golomb` flags off when
  using this list. A list containing only `Golomb` needs no extension.
  `decode_sampled_image` reports the methods in `SampledImage::scan_coding`.
  With mixed methods, the frame-wide error bound accounts for NEARRUN
  on Golomb scans.
- `scan_extensions` supplies one `ScanExtensions` entry per scan. Use it
  to limit `fixed_length_rows` to Golomb scans, set `fourth_threshold`
  on arithmetic scans, or schedule different `near_changes` for each
  scan. Leave those three frame-wide fields at their defaults when using
  this list. Row numbers start at zero in each scan. A default entry
  leaves that scan unchanged. On decode, `SampledImage::scan_extensions`
  records the active thresholds and in-scan changes in wire order. This
  includes automatically inserted fixed-length rows and explicit threshold
  resets. Arithmetic scans preserve the encoded NEARRUN value even though
  it does not affect their samples. Expanded pixel decoders skip collecting
  this metadata.
- `arithmetic` selects the radix-255 arithmetic coder. It supports all three
  interleave modes and restart intervals. Set `fourth_threshold` for an
  explicit fourth gradient threshold. Arithmetic scans support
  mid-scan NEAR changes, ignore NEARRUN and exclude fixed-length coding.
- `visual_threshold` increases the regular-mode error bound by one when
  the sum of absolute quantized gradients meets the threshold (0–13).
  A scan inherits the frame threshold unless its `ScanExtensions` sets
  an override. Set `Some(13)` to disable visual quantization for a scan.
  For example, with a frame threshold of 7 and scan thresholds of
  `[None, Some(13), None]`, the effective thresholds are 7, 13 and 7.
  `max_near()` accounts for the threshold active in each scan.
- `lifting_transform` accepts a `LiftingTransform` with a maximum and a
  sequence of `LiftingStep` values. Each step identifies a component by
  its wire ID. Its weights follow step order, excluding itself.
  Participating planes must have equal dimensions. Error bounds apply
  before inverse lifting. Mapping tables apply to the restored components
  in frame order. Use `decode_mapped_image` for embedded tables or
  `decode_mapped_image_with_options` for external tables. If a lifted
  component's table covers less than the full transform range, the
  near-lossless encoder buffers and decodes the frame to verify all
  reconstructed indices before writing it.
- `extended_prediction` enables prediction correction from the first
  scan. Golomb scans also use adaptive symbol packing. To start later,
  set `start_extended_prediction` on the selected `ScanExtensions` entry.
  The setting stays active through later scans and coding method changes.
  On decode, only the first active scan has this flag set.
- `extended_golomb` selects Golomb code completion and omits redundant
  single-component run interruptions for binary images.
- `fixed_length_rows` selects nonempty, ordered, nonadjacent MCU row
  ranges for fixed-length sample coding.
- `ScanExtensions::initial_near_run` sets the run-mode error bound before
  the scan header. For example, `Some(0)` keeps runs lossless when the
  scan's regular-mode NEAR is positive. The encoder writes LSE 6 before
  any custom thresholds so they survive the marker's threshold reset.
  The native decoder reports the effective regular bound in `ScanSpec::near`
  and the explicit run bound in `initial_near_run`.
- `near_changes` sets new error bounds for regular and run mode samples.
  Each change resets the model and preserves the preceding image rows.
  Set `NearChange::presets` to `Some((parameters, t4))` to replace
  coding parameters at that row. A zero fourth threshold emits LSE 1.
  A nonzero value emits LSE 12. With component lifting, each strip's
  MAXVAL must cover the transformed samples and cannot exceed MAXTRANS.
  HP transforms use the frame precision for modular arithmetic. Each
  strip’s transformed samples must fit its active MAXVAL.
  If a smaller MAXVAL leaves the previous row outside the coding range,
  the Golomb encoder signals fixed-length coding for the transition MCU
  row unless a restart already clears the predictors.

Where the worked examples and reference bitstreams disagree, the codec
follows the Annex I files. In particular, T8C0CT stores residuals in step
order, T8A and T8AEP determine the narrow activity class mapping, and
T8AVQ uses a fourth gradient threshold of 5 at 8 bits and NEAR 3.

Row numbers are zero-based within each scan. For example, the following
options select fixed-length coding for lines 65 through 128 and change
the error bounds for the remaining lines of a single-component image.

```rust
use jpegls::{EncodeOptions, NearChange};
let mut opts = EncodeOptions::default();
opts.fixed_length_rows.push(64..128);
opts.near_changes.push(NearChange { row: 128, near: 3, near_run: 2, presets: None });
assert_eq!(opts.max_near(), 3);
```

`decode_image` and `decode_sampled_image` report the largest effective
bound across the image. Each decoded `ScanSpec` reports the initial regular
NEAR value, including any override before SOS. The lossless-only decoders
reject nonzero bounds even when they first appear after the scan starts.

### Interoperability

For the JPEG-LS Part 2 Annex I tests, download the electronic attachment
from [ITU-T T.870](https://www.itu.int/rec/T-REC-T.870-200203-I/en).
Extract it outside the repository and set `T870_FIXTURES` to the directory
containing `TEST8G.PGM` and the `.JLS` files. The directory is named
`Sofware` in the ITU archive.

```sh
T870_FIXTURES=/path/to/Sofware cargo test --locked --release -p pure_jpegls --test extended_scans --test lifting --test visual --test arithmetic -- --ignored
```

Interop is verified against **CharLS** `.jls` fixtures (including an
LSE-bearing stream).

The optional Annex E test compares decoded samples against source planes
and encoded bytes against all 12 reference streams from
[ITU-T T.87](https://www.itu.int/rec/T-REC-T.87-199806-I/en).
Extract `jlsimgV100.zip` from the accompanying `Software.zip` outside
the repository and point `T87_FIXTURES` at the extracted files.

```sh
T87_FIXTURES=/path/to/images cargo test -p pure_jpegls --test interop annex_e -- --ignored
```

### Profiles

- `Profile::T87` (default) — ITU-T T.87 conformant output.
- `Profile::LegacyGo` — reproduces the frozen 1.0.0 / Go-compatible bytes
  (T.81-style `0xFF00` stuffing, no run mode, uncapped Golomb); lossless only.

Near-lossless and explicit precision are set through `EncodeOptions` via
`encode_with_options`; `DecodeOptions` selects the decode profile.

## Features

- **Lossless and near-lossless** compression using the LOCO-I algorithm
- **Context-based adaptive prediction** with Median Edge Detection (MED)
- **Golomb-Rice entropy coding** with adaptive parameter selection
- **Run-length mode** for efficient coding of uniform regions
- **1 to 255 components** at precision `2..=16`
- **DICOS/DICOM compatible**: Transfer Syntax `1.2.840.10008.1.2.4.80`
- **Pure Rust**: No external codec dependencies

## Transfer Syntax

DICOM UID: `1.2.840.10008.1.2.4.80` (JPEG-LS Lossless)

## Usage

Add the package under the plain import name:

```toml
[dependencies]
jpegls = { package = "pure_jpegls", version = "3.1" }
```

### Encoding

```rust
use jpegls::encode;

let pixels: Vec<u16> = (0..256).collect();
let mut compressed = Vec::new();
encode(&pixels, 16, 16, &mut compressed).unwrap();
```

### Decoding

```rust
use jpegls::decode;

let (decoded, width, height) = decode(&compressed, 16, 16).unwrap();
assert_eq!(decoded, pixels);
```

### Multi-component scan layouts

`encode_image` / `decode_image` take and return **component-planar** samples
(all of component 0, then component 1, …). `decode_image` reads the geometry
from the codestream and returns it with the frame metadata. Set
`EncodeOptions::interleave_mode` to `InterleaveMode::Line` or
`InterleaveMode::Sample` for interleaved scans. The default is `Planar`.

`decode_image` limits the output sample buffer to 64 MiB by default. Use
`decode_image_with_options` with `DecodeImageOptions { max_decoded_bytes }`
to select a different budget; every component counts toward this limit.

```rust
use jpegls::{decode_image, encode_image, EncodeOptions};

let (w, h) = (16u32, 16u32);
let planar: Vec<u16> = (0..3 * 256).map(|i| (i % 256) as u16).collect(); // R, G, B planes
let mut rgb = Vec::new();
encode_image(&planar, w, h, 3, &EncodeOptions::default(), &mut rgb).unwrap();

let img = decode_image(&rgb).unwrap();
assert_eq!((img.width, img.height, img.components), (w, h, 3));
assert_eq!(img.samples, planar);
```

## JPEG-LS Algorithm

JPEG-LS uses the LOCO-I (LOw COmplexity LOssless COmpression for Images) algorithm:

1. **Edge detection** using local gradients to classify the coding context
2. **Context modeling** based on neighboring pixel relationships
3. **Adaptive prediction** using the Median Edge Detector (MED)
4. **Golomb-Rice coding** for prediction residuals with adaptive k parameter
5. **Run-length encoding** for uniform regions where all local gradients are zero

### Prediction Context

```
      c  b  d
      a  x
```

Where `x` is the current sample being encoded, and `a`, `b`, `c`, `d` are
neighboring samples used for prediction and context determination:

- **a** = sample immediately to the left
- **b** = sample immediately above
- **c** = sample diagonally above-left
- **d** = sample diagonally above-right

### Context Modeling

The encoder maintains 365 regular contexts plus 2 run-mode contexts, each
with adaptive A/B/C/N statistics that are updated after every sample. These
statistics drive both the bias cancellation and the Golomb-Rice parameter
selection, allowing the codec to adapt to local image characteristics.

## Supported Image Types

| Pixel Type | Precision | Components | Description |
|------------|-----------|------------|-------------|
| `u16` | `2..=16` bits | 1 (`Nf = 1`, `ILV = 0`) | single-component grayscale |
| `u16` | `2..=16` bits | 2–255 (`ILV = 0/1/2`) | subsampling in planar and line modes |

## JPEG-LS Stream Format

```
SOI   - Start of Image (0xFFD8)
SOF55 - Start of Frame, JPEG-LS (0xFFF7)
        Precision, height, width, components
LSE   - JPEG-LS Preset Parameters (0xFFF8, optional)
        Custom MAXVAL, T1, T2, T3, RESET thresholds
SOS   - Start of Scan (0xFFDA)
        Component selector, Near parameter (0 = lossless)
[entropy-coded image data]
(SOS + scan repeat once per component for planar, ILV = 0, multi-component)
EOI   - End of Image (0xFFD9)
```

## Architecture

```
jpegls/src/
  lib.rs        # Public API (encode, decode, encode_image, decode_image, TRANSFER_SYNTAX_UID)
  encode.rs     # Encoder: prediction + context + Golomb-Rice output
  decode.rs     # Decoder: Golomb-Rice input + context + reconstruction
  predictor.rs  # MED predictor and gradient computation
  context.rs    # Context modeling with adaptive A/B/C/N statistics
  run_mode.rs   # Run-length mode for uniform regions
  bitstream.rs  # Bit-level I/O utilities
  error.rs      # Error types
```

## References

- ITU-T Rec. T.87 | ISO/IEC 14495-1 (JPEG-LS baseline)
- M. Weinberger, G. Seroussi, G. Sapiro, "The LOCO-I Lossless Image Compression Algorithm:
  Principles and Standardization into JPEG-LS", IEEE Trans. Image Processing, 2000
- DICOM Transfer Syntax: `1.2.840.10008.1.2.4.80` (JPEG-LS Lossless)
