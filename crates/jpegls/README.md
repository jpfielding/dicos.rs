# JPEG-LS Codec

[![pure_jpegls total downloads](https://img.shields.io/crates/d/pure_jpegls)](https://crates.io/crates/pure_jpegls)
[![pure_jpegls recent downloads](https://img.shields.io/crates/dr/pure_jpegls)](https://crates.io/crates/pure_jpegls)
[![pure_jpegls dependent crates](https://img.shields.io/crates/dependents/pure_jpegls)](https://crates.io/crates/pure_jpegls/reverse_dependencies)
[GitHub dependents](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4ODk2)

Pure Rust JPEG-LS encoder and decoder with T.87 baseline coding and
[T.870 Part 2 extensions](#jpeg-ls-part-2-scan-extensions).

Use `jpegls::read_header(data)?` to inspect frame dimensions, native sampling,
first-scan settings and borrowed APP/COM markers without decoding pixels.
The first scan header is sufficient unless the height is deferred to DNL.
Use `visit_metadata(data, |preceding_scans, segment| { ... Ok(()) })` to
inspect APP and COM payloads through EOI without decoding pixels or building
a marker list. Payloads borrow the input. The callback can return an error to
stop early. SPIFF directories appear as raw APP8 segments. For parsed tags
and values, use `visit_spiff_entries(data, |entry| { ... })`, which returns
the optional SPIFF header. Both visitors can report a later framing error
after delivering earlier entries.

Use `read_stream_info(data)?` to inspect all scan headers through EOI.
It reports the component IDs, each scan’s settings and mapping selectors,
and whether the stream is self-contained, requires external mapping tables,
or supplies only tables. Entropy data, mid-scan changes and mapping indices
still require full decoding for validation.

`decode_into(data, &mut output, stride, layout)` fills a caller-owned
`u16` buffer in planar, line or sample order. Stride counts samples, with
one stride per component row for planar output or per whole row otherwise.
Subsampled components expand directly from temporary native planes. Row
padding stays untouched and decode failures leave the buffer unchanged.

For mixed scans, `DecodeImageOptions::decode_scan_order_into(data, &mut bytes)`
matches CharLS 3 tightly packed output. Scans follow codestream order.
Equal-size components are packed together per pixel. Each sample
uses one byte through 8 bits and two native-endian bytes above 8 bits.
Line scans with unequal planes use native MCU order. Each component
contributes its vertical sampling count of complete native rows per MCU,
omitting padding in the last group.

For a crop, pass a nonempty `Region { x, y, width, height }` in full-resolution
coordinates to `decode_region_into(data, region, &mut output, stride, layout)`
or `decode_region_into_u8`. Use
`header.region_destination_len(region, layout, Some(stride))?` to size the
output. For tight rows, pass the crop width as the planar stride or multiply
it by the component count for line and sample layouts. The decoder validates every scan
through EOI. It retains full-width predictor rows and stores only the native
samples needed by the rectangle under the 64 MiB sample limit. Fractional
sampling stays aligned to the frame origin. HP transforms operate on the
crop. T.870 lifting retains the bounding rectangle of the participating
native crops, even if different sampling factors project the same reference
pixel to different positions. Per-component peaks validate discarded
residuals. A transform first encountered between scans requires a second
pass only when it enlarges a native crop.

For a custom byte limit, call `DecodeImageOptions::decode_into` or
`decode_into_u8` with `None` for the whole frame or `Some(region)` for a crop.
The limit counts two bytes per expanded sample for whole frames and two per
retained native sample for crops, even with byte output. It excludes predictor
rows and the destination. Use `decode_lossless_into` or
`decode_lossless_into_u8` on the same options to reject nonzero NEAR and
point transforms throughout the stream. Errors leave the buffer untouched.

`encode_from(samples, width, height, components, stride, layout, opts, output)`
accepts the same full-resolution layouts. Padding is ignored. Input layout
is independent of the encoded scan order. Packed planar input is borrowed.

For 2–8 bit images, `encode_from_u8` and `decode_into_u8` use byte
buffers with the same layouts. The encoder defaults to eight bits.
Use `header.destination_len(layout, Some(stride))?` for the required
number of samples, or pass `None` for tight rows. The calculation expands
subsampled planes and omits padding after the final row.

## SPIFF files

For direct SPIFF output, call `EncodeOptions::set_spiff`. It copies the
directory entries, so their source buffers can be reused immediately.
The encoder checks the dimensions, component count and final precision
before writing the frame. Set `precision` explicitly to prevent automatic
precision selection from disagreeing with the directory. Image metadata
follows the directory. `even_destination_size` counts the entire file.

```rust
use jpegls::{EncodeOptions, PlanarEncoder, SpiffEntry, SpiffHeader};
let mut opts = EncodeOptions::default();
opts.precision = Some(8);
let header = SpiffHeader::from_dimensions(2, 1, 8, 1, 8)?;
opts.set_spiff(header, &[SpiffEntry { tag: 6, data: b"Example" }])?;
let mut file = Vec::new();
let mut encoder = PlanarEncoder::new(2, 1, 1, &opts, &mut file)?;
encoder.encode_plane(&[12, 34])?;
let size = encoder.finish_with_size()?;
assert_eq!(size, file.len() as u64);
# Ok::<(), jpegls::CodecError>(())
```

`PlanarEncoder::bytes_written()` reports bytes accepted by the writer so far.
Buffered scans contribute when emitted. `finish_with_size()` includes the
final padding and EOI and excludes preexisting destination bytes.
Use `opts.clear_spiff()` to reuse the options for bare JPEG-LS.

Use `read_spiff` to borrow directory entries and the enclosed JPEG-LS
stream. Ordinary JPEG-LS streams return `Ok(None)`. Header inspection and
pixel decoding accept SPIFF directly and check its dimensions, precision,
component count and color space against the frame. `write_with_metadata`
places image markers after the directory.

```rust
let mut image = Vec::new();
jpegls::encode(&[12, 34], 2, 1, &mut image)?;
let header = jpegls::SpiffHeader::new(&jpegls::read_header(&image)?, 8)?;
let title = jpegls::SpiffEntry { tag: 6, data: b"Example" };
let mut file = Vec::new();
jpegls::write_spiff(&image, &header, &[title], &mut file)?;
assert_eq!(jpegls::read_spiff(&file)?.unwrap().image, image);
# Ok::<(), jpegls::CodecError>(())
```

The writer uses SPIFF 2.0 and retains the original compressed bytes.
The ordinary encoder still emits an unwrapped JPEG-LS stream.

For incremental T.87 or T.870 encoding, set `EncodeOptions::precision` explicitly.
Use `PlanarEncoder::new` for full-size planes or `new_sampled` for native
sampling factors. Call `encode_scan` with consecutive row-major planes in
scan order, then `finish` after the last scan. For a single-component scan,
`encode_plane` also works. The encoder interleaves lines or samples internally.

For padded rows, use `encode_scan_strided` with `u16` samples or
`encode_scan_strided_u8` with byte samples at 2–8 bits. Supply one scan
at a time in planar order. The stride counts samples between row starts,
including the transition to the next plane. A zero stride packs each plane
at its native width. Padding after the last row of a scan is optional.

Use `encode_scan_from` or `encode_scan_from_u8` to choose the input layout
per scan. Components follow scan order. Line and sample layouts require
equal plane dimensions and count all components in each row. Planar input
also supports unequal native grids. The input layout is independent of the
encoded scan mode. For example, to encode packed RGB pixels as a line scan:

```rust
use jpegls::{EncodeOptions, InterleaveMode, PlanarEncoder};

let mut options = EncodeOptions::default();
options.precision = Some(8);
options.interleave_mode = InterleaveMode::Line;
let mut bytes = Vec::new();
let mut encoder = PlanarEncoder::new(2, 1, 3, &options, &mut bytes)?;
encoder.encode_scan_from_u8(&[255, 0, 0, 0, 255, 0], 0, InterleaveMode::Sample)?;
encoder.finish()?;
# Ok::<(), jpegls::CodecError>(())
```

Set `scans` to choose component order, NEAR and point transform per scan.
Set `scan_parameters` to one entry per scan for independent presets and
restart intervals. Component IDs and mapping tables stay in frame order.
Tables can be embedded, external or mixed. Embedded table IDs may be
redefined between scans.

Independent scans stream directly, including arithmetic and extended Golomb
coding, visual quantization, fixed-length rows and changes in NEAR. HP1–HP3
require one lossless interleaved RGB scan at 8 or 16 bits. Lifting transforms
and mappings combined with mid-scan preset changes can require the entire
frame. The encoder retains these planes until the last scan and validates
the restored indices before writing. A failed output write invalidates the
encoder.

Call `EncodeOptions::add_metadata(MetadataSegment::Comment(b"title"))?`
or pass `MetadataSegment::Application(3, bytes)` before encoding. The
encoder copies each payload and writes segments in order after SOI, before
the optional version comment. This works with `PlanarEncoder` and counts
toward even-length padding. Use `clear_metadata()` to reuse the options
without those segments. Reserve APP8 mrfx and SPIFF headers for the color
transform and SPIFF APIs. The legacy Go profile rejects added metadata.

Use `opts.add_scan_metadata(1, MetadataSegment::Comment(b"second scan"))?`
to place a marker before the second scan in transmission order. Scan
indices start at zero. The encoder rejects missing scans before writing
the header. With incremental input, `encoder.add_metadata(segment)?` queues
a marker after the configured markers for the next scan. Retrying invalid
samples preserves the queue. The size estimate includes markers configured
on the options. Reserve additional space for markers queued at runtime.
`clear_metadata()` removes both frame and scan markers from the options.

Use `EncodeOptions::estimated_destination_size(width, height, components)`
to reserve a growable output buffer. This CharLS-style estimate assumes
full-resolution planes and 16 bits for automatic precision. It includes
metadata, SPIFF and embedded tables, including continuation markers and
redefinitions in scan order. The header allowance grows
beyond 1024 bytes when needed for one scan per component. Actual output
can be larger.

Three optional `EncodeOptions` flags default to false. The legacy Go
profile rejects them.

- `even_destination_size` adds a fill byte before EOI when needed to make
  the encoded frame length even. Later metadata edits can change the length.
- `include_version` adds a COM segment after SOI with the crate name and version.
- `jai_presets` writes explicit coding parameters above 12 bits for Java
  Advanced Imaging readers. Explicit overrides still apply.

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
Set `mapping_tables_at_scan` to emit selected embedded tables just before
the first scan that uses them. Unselected extra tables stay in the frame
header. The default writes initial definitions in the header.

The encoder splits long tables on entry boundaries. Decoding also
handles CharLS streams that split entries across full-length segments.

For abbreviated images, set `external_mapping_tables` and send the
tables separately with `encode_mapping_tables`. Read them with
`decode_mapping_tables` and pass them to `decode_mapped_image_with_options`.
For a mix of embedded and external tables, leave `external_mapping_tables`
false and list the external IDs in `external_mapping_table_ids`. For
example, `vec![7]` omits only ID 7 from the image. Each external ID must
have the same definition throughout the image.

When only the external IDs are available, set `external_mapping_selectors`
in frame order. For example, `vec![7, 0, 7]` assigns external ID 7 to the
first and third components. Zero leaves the component's normal mapping
unchanged. Keep these external IDs separate from supplied table IDs.
The caller must provide compatible tables to the reader.

Use `extra_mapping_tables` for embedded definitions that no component
selects. These stay embedded even with `external_mapping_tables` enabled.
For standalone tables, `encode_mapping_tables_with_metadata` writes APP
and COM segments before the table definitions.

Use `read_stream_info(image)?.external_mapping_table_ids` to find missing
tables in first-use order. `visit_mapping_tables` reports each embedded
definition with the number of preceding scans, including replacements
and unused tables.

If the tables arrive later, call `decode_indices` and inspect the native
planes with `image()` and the frame-order table IDs with `selectors()`.
Zero means no mapping. Once the tables arrive, `resolve(&tables)` consumes
the indexed image and applies the table selection for each scan without
decoding the pixels again.

To produce a self-contained stream, use `join_mapping_tables(image, &tables)`.
It decodes once under the default sample budget to validate the indices,
then inserts only required tables while preserving SPIFF and compressed
scan bytes.

To send tables separately, call `split_mapping_tables(image)` on a
self-contained image. It validates the samples under the default budget
and returns the image bytes without table segments plus a list of tables
in definition order. Identical definitions share an entry. Different
definitions for one ID are rejected because an external table cannot
change between scans. Joining again preserves the compressed scans,
but may move table definitions and omit unused ones.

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
LSE-bearing stream). The mixed-scan tests require CharLS 3 and a C++17
compiler. Both directions cover seven-component frames with line, planar and
sample scans at 8, 12 and 16 bits, including different NEAR values per scan.
The mapping-table test checks definitions between scans in both directions.
Use `read_stream_info(data)?.component_scan(index)` to look up the scan and
mapping selector by zero-based frame component index.

```sh
cargo test --locked -p pure_jpegls --test incremental_charls --test mixed_charls --test destination_charls --test scan_tables_charls -- --ignored
```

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

## Cargo features

All three features are enabled by default. Set `default-features = false` and
enable each independently as needed.

- `encode` enables image and mapping table encoders. Decoder-only builds
  retain metadata rewriting, SPIFF wrapping and table joining and splitting.

- `legacy-decode` enables decoding with `Profile::LegacyGo`. Without it,
  selecting the legacy profile for a valid grayscale stream returns
  `CodecError::Unsupported`. Legacy encoding requires only `encode`.
- `part2` enables T.870 decoding and, with `encode`, encoding. Without it, the arithmetic
  coder is omitted, SOF57 frames are rejected and encoding requests with
  `EncodeOptions::uses_extensions()` return `CodecError::Unsupported`
  before writing the frame. Shared option types remain available.

T.87 decoding requires no features. T.87 encoding requires only `encode`.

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
jpegls = { package = "pure_jpegls", version = "4.0" }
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
