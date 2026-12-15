# JPEG 2000 Codec

Pure Rust implementation of JPEG 2000 Part-1 (ITU-T T.800 / ISO/IEC 15444-1) encoder and decoder.

## JPIP tile and precinct responses

Use `jpeg2k::reassemble_jpt(csn, &[&first_response, &next_response])?` to
recover a raw codestream from [ITU-T T.808](https://www.itu.int/rec/T-REC-T.808)
JPT response bodies. Pass complete bodies from one target, including each
end-of-response message. The function selects the wire codestream ID,
ignores metadata and assembles byte ranges in tile order. It accepts
overlapping ranges if the bytes match. Missing ranges, missing completion
flags and conflicts are errors. No allocation is based on a reported
offset. At most 2^20 selected messages are accepted.

Use `JpipStream::Jpp.validate_response(body)?` or its `Jpt` counterpart to
check message classes and framing and read the `JpipEnd` reason before
decoding. This accepts partial transfers that end with a valid EOR.
Reassembly and decoding check byte ranges and packet contents.

Optional tile and packet length tables are discarded when reordering
multiple tiles. For packed main-header packets (PPM) with multiple tiles,
the decoder uses the tile-part length table (TLM) to restore the original
order and checks each tile-part length. TLM may be absent when all PPM
records are byte-identical and the tile bins account for every record.
JPT counts SOT markers. For JPP, separate parts with SOD markers in each
tile header. In window requests, an omitted tile can account for 1–255
identical records without affecting the requested pixels. For distinct records
without TLM, use `reassemble_jpt_with_order` or `decode_jpp_planar64_with_order`
with a trusted index of the same target. The final argument lists zero-based
tile indices in original codestream order, one per tile-part. For example,
`&[1, 0, 1, 0]` interleaves two parts of each tile starting with tile 1.
Message arrival order cannot establish this sequence. A wrong sequence can
pass structural checks and produce incorrect pixels. Without an index the
decoder rejects ambiguous order. Decode reassembled bytes to validate packets.

For a preview, use `jpeg2k::decode_jpt_planar64(csn, &responses, options)?`.
For a region, use
`jpeg2k::decode_jpt_window64(csn, &responses, options, 32..96, 8..40)?`.
Supply a complete main header. Each intersecting tile needs a contiguous
prefix through its last required packet, including any intervening packets
in codestream order. Fully requested tiles need complete bins. Other tile
bins may be absent. A byte limit can stop partway into a later packet.
With PPM, the TLM describes every tile-part so the decoder can skip
omitted headers in order.
For a complete codestream, use
`jpeg2k::decode_window64(&bytes, options, 32..96, 8..40)?`.
Both use the same reduction, layer limits and window coordinates as JPP.

For JPP, use `jpeg2k::decode_jpp_planar64(csn, &responses, options)?`.
This returns native component samples and applies the same response and
message limits. Supply the main header, every tile header (including empty
ones) and every precinct needed for the selected resolution. Headers can be inline, in the main header
(PPM) or in tile headers (PPT). Multi-tile PPM follows the same ordering
rules as JPT. Keep SOD markers between successive sets of PPT indices.
Each precinct has a separate read boundary across all quality layers.
For a full-quality decode, include a completion message even for a
precinct with no body bytes.

Set `DecodeOptions::reduce` to omit the finest wavelet levels and their
precincts. When `max_layers` is less than the tile's layer count, a
contiguous prefix of each required precinct covering the requested layers
is sufficient. A prefix may include bytes from later layers. The decoder
still needs the packed headers for the requested tiles.

For a spatial window, use
`jpeg2k::decode_jpp_window64(csn, &responses, options, 32..96, 8..40)?`.
This returns a 64 × 32 reference-grid region. Both ranges are relative to
the reduced image, exclude their upper endpoints and must lie inside the
image. The returned origin is absolute. Each component retains its own
sampling grid, so a narrow crop can contain no samples of a coarse plane.

Tiles outside the window can be omitted. For intersecting tiles, supply
the tile header and every precinct contributing to synthesis, including
neighbors needed by the wavelet filters. The decoder traces those
dependencies and rejects missing data. It still allocates reconstruction
buffers for each intersecting tile in turn. These APIs perform no network
operations.

## Conformance scope

The codec supports one or more tiles with 1 to 16,384 independently sampled
components (1–38 bits), all five progression orders, all six Part 1 code-block flags, nonzero image and tile origins,
and code-block exponents `2..=10` (sum ≤ 12). Set `Jpeg2kOptions::precision`
to select the encoded precision. It defaults to 16 and out-of-range input fails.

Encoding defaults to one reversible 5/3 layer. Both directions
support irreversible 9/7 with scalar derived or expounded quantization.
Both directions support multiple quality layers. Set
`DecodeOptions::require_reversible` for lossless-only transfer syntaxes.
`encode_rgb` and `encode_planar` default to independent components. Set
`options.multi_component_transform = true` for equally sampled first three
components. Reversible quantization selects RCT and scalar quantization
selects ICT. The transform runs after level shifting and before the wavelet
transform. Coding overrides and regions refer to the transformed components.
Decoding reverses the transform automatically.

Main and first tile-part headers
can specify component coding (COC) and quantization (QCC). Tile settings take
precedence over main-header settings, and within each header a component
setting takes precedence over its default. Independent components can use
different wavelet transforms. The decoder skips optional PLM and PLT indexes
and accepts inline packet headers, main-header PPM and tile-part PPT segments.
The decoder supports main and tile-part progression order changes (POC) and
Maxshift region-of-interest coding (RGN). The 16-bit API accepts up to 31
magnitude planes before scaling. The 32- and 64-bit APIs accept up to 37.
Scaled magnitudes wider than 74 bits are rejected.

Set `Jpeg2kOptions::code_block_style` to a `CodeBlockStyle` to enable selective
arithmetic bypass, context reset, termination after each pass, vertical causal
contexts, predictable termination or segmentation symbols. All default to
off. The decoder checks segmentation symbols and accepts predictable termination
without verifying its padding. The interop suite exercises all 64 combinations
and compares partial reconstructions in both directions.

### Native sample planes

`decode_planar(bytes, options)` returns a `PlanarImage` with the reference-grid
origin and extent. Each `ComponentPlane` carries its native width, height,
precision, signedness, sampling intervals and row-major samples. Signed values
are sign-extended to the word width. Cast to `i16`, `i32` or `i64` to recover the value.
For a horizontal sampling interval `dx`, plane width is
`ceil((origin_x + width) / dx) - ceil(origin_x / dx)`. Height follows the same rule.
`DecodeOptions::max_samples` can limit the sum of native sample counts.
Set `expected_layout` to `Some((width, height, component_count))` to require
equal native plane dimensions and an exact component count before reconstruction.
With `allow_subsampled_chroma`, this check also accepts a full-resolution first
plane and two chroma planes with matching sampling intervals. To replicate a
plane's samples on the reference grid, call `plane.sample_at(image.origin, x, y)`
with zero-based image coordinates. It returns `None` before the first sample
on an offset grid.

Use `component_registration(bytes)` to read T.800 CRG offsets from raw
codestreams, JP2 or JPH. Pass the result to `Jpeg2kOptions::component_registration`
to retain them when re-encoding the same coded components. An empty vector
means no marker. Each pair gives the horizontal and vertical offset in
1/65536 of the component's own sampling interval. For example, `(16384, 0)`
on a plane sampled every two columns means half a reference-grid column.
These offsets guide rendering and leave the decoded samples unchanged.

`encode_planar(&image, &options, writer)` takes precision, signedness, sampling
and origin from the image. Tile coordinates in the options are absolute.
The first three components may have individual
coding overrides. The remaining components use the default coding style.
RPCL and PCRL require power-of-two sampling intervals.

For raw codestreams, `decode` and `decode_rgb` check native sample dimensions.
Raw RGB requires three unsigned components with matching precision and sampling.
With a JP2 header, `decode_rgb` checks the rendered reference-grid dimensions.
The planar decoder preserves unequal planes without upsampling or interpreting
JP2 color metadata.

Interop is verified in CI against **OpenJPEG** (`opj_compress`/`opj_decompress`)
in both directions.

### Legacy (1.0.0 / Go) files

1.0.0 shipped a non-conformant raw-DWT format. Those files remain decodable via
`DecodeOptions::legacy`: `decode()` uses `Auto` (try standard,
fall back to the legacy fingerprint), and `StandardOnly` / `LegacyOnly` are
available. For zero-origin legacy images, `reduce` reconstructs the
low-pass coefficients up to the last level encoded before either axis
reached one sample. The dicos registry adapter uses `StandardOnly` for untrusted,
transfer-syntax-tagged data.

## Features

- **Lossless compression** using 5/3 reversible discrete wavelet transform (DWT)
- **EBCOT tier-1 block coding** with the MQ arithmetic coder
- **MQ arithmetic coder** (ITU-T T.800 Annex C)
- **Configurable decomposition levels** and code-block sizes
- **1–38 bit** grayscale and RGB images
- **DICOS/DICOM** transfer syntaxes `1.2.840.10008.1.2.4.90` and `1.2.840.10008.1.2.4.91`
- **Pure Rust**: No external codec dependencies

## HT block coding

The optional `htj2k` feature adds Part 15 block coding via the pure Rust
`htj2k` crate. Set `high_throughput = true` on both `Jpeg2kOptions` and
`DecodeOptions` for raw HT codestreams. Part 1 remains the default.
By default the encoder emits one cleanup pass per nonempty block.
With `preview_layers` it emits cleanup passes at the requested precisions,
skipping intermediate planes with empty sets. When the final preview
withholds one bit (for example, `vec![5, 1]`), the final layer uses HT
significance propagation and magnitude refinement to restore that bit.
Blocks with isolated new coefficients that propagation cannot reach get
a full cleanup instead. Set `DecodeOptions::max_layers` to reconstruct a preview.
The encoder supports reversible, scalar derived and scalar expounded quantization,
vertical causal coding, tiles, precincts, reduced resolution and all five
progression orders. RPCL without progression changes emits a tile-part length
table for all tiles. Inline packet headers split each tile by resolution.
Packed headers use one tile-part per tile.

The decoder handles placeholder passes, multiple HT sets and refinement
segments split across layers ([T.814 Annex B](https://www.itu.int/rec/T-REC-T.814/en)).
Maxshift is supported up to 56 magnitude planes including the region shift.
The block coder can also run out of buffer space with large high-precision
blocks. Use smaller blocks in that case.

The packet decoder accepts Part 1 and HT coding in separate tile-components
(HTDECLARED) and within one tile-component (MIXED). With `high_throughput`
enabled, set `ht_block_coding = HtBlockCoding::Part1Components(vec![0, 2])`
to select Part 1 for the first and third transformed components. For
per-block selection, use `HtBlockCoding::Mixed`. The encoder
tries both coders for each nonempty block and compares payload sizes before
packet headers. When HT capacity is exceeded, it uses Part 1. This costs
extra CPU time and requires a reader that supports MIXED. Selective bypass
and per-pass termination are unavailable in this mode (T.814 A.4).
The [wide coefficient limits](#wide-grayscale-rgb-and-native-planes) apply
to HT as well. In particular a 38-bit unsigned zero at zero decomposition
requires 38 magnitude planes after level shifting. Encoding rejects that
case because the band can signal at most 37.

### JPH files

With the `htj2k` feature and `high_throughput = true`, the `encode_jp2_planar`
and `encode_jp2_rgba` families write JPH files. Set the same flag on
`DecodeOptions` to read them. Use native planes for unspecified color or
unsupported display transforms. DICOM frames carry raw codestreams without
the file wrapper.

For JPH method 5, `decode_rgb` and `decode_rgba` convert SDR signals to
sRGB using [H.273](https://www.itu.int/rec/T-REC-H.273-202407-I) code points.
The conversion expands the video range, converts YCbCr to RGB when needed,
applies the inverse transfer function and converts linear primaries before
sRGB encoding. Output uses the highest color-channel precision. Opacity
retains its full range.

| Field | Supported values |
|---|---|
| D65 primaries | 1, 5, 6, 7, 9, 12, 22 |
| Other primaries | 4 (BT.470 M), 8 (film), 10 (XYZ), 11 (DCI-P3) |
| Transfer characteristics | 1, 4–15, 17 |
| Matrix coefficients | 0 (RGB), 1, 4–7, 9, 12 (non-constant luminance YCbCr), 10, 13 (constant luminance), 11 (SMPTE ST 2085), 8, 16, 17 (YCgCo) |
| Video range | Full, or limited for channels of at least 8 bits |

For display, the decoder uses Bradford adaptation from the source white
to D65. XYZ uses equal-energy white. Cinema transfer 17 treats 48 cd/m²
as reference white and preserves headroom until sRGB output.
Matrices 12 and 13 derive the luma weights before white adaptation.
Constant-luminance decoding recovers green from linear luminance.

For YCgCo, supply Y, Cg and Co planes in that order, with equal Cg and Co
precision. Matrix 8 uses the rounded transform for equal-depth planes and
the reversible transform when chroma and luma depths differ. Matrices 16
and 17 use reversible lifting with RGB precision two bits and one bit below
the Y precision, respectively. Limited range requires at least eight RGB
bits. The decoder expands the range after recovering the integer RGB codes,
then scales the result to the highest color-channel precision.

For logarithmic transfers 9 and 10, signal zero decodes to the upper end of
the collapsed shadow range (0.01 and √10/1000 respectively).
The encoder stores the supplied code points and native samples as provided.
Use `decode_planar` or its wider variants to retrieve the original planes.

For HDR JPH method 5, `decode_jph_hdr` selects HT decoding automatically.
It accepts PQ (16) or HLG (18) with the primaries, matrices and ranges
listed above. ICtCp (14) additionally requires BT.2020 primaries (9).
IPT-C2 (15) supports BT.2020 primaries (9) with PQ (16) in both ranges.
The decoder converts linear source values to BT.2020 before applying
the HLG display transform or scaling PQ to absolute luminance.
Each pixel contains three linear BT.2020 display values in cd/m² and
straight opacity from 0 to 1. PQ uses the absolute 10,000 cd/m² scale.
HLG assumes zero black and defaults to a 1,000 cd/m² display peak.

```rust,ignore
let mut options = jpeg2k::DecodeOptions::default();
options.hlg_peak_nits = std::num::NonZeroU16::new(600);
let hdr = jpeg2k::decode_jph_hdr(&bytes, options)?;
```

The integer RGB and RGBA APIs reject HDR. Applications targeting SDR
can choose their own tone mapping and gamut conversion.

### JPEG 2000 Part 2

The raw decoder applies Annex K nonlinear point transforms after spatial
and component synthesis. It supports gamma, interpolated lookup tables
with 1–32 bit entries, binary complement to sign-magnitude conversion and
identity overrides. Gamma and lookup tables can change output precision
and signedness. The final layout of each plane must agree across tiles.
Sign-magnitude conversion returns integer words, preserving the bit patterns.
Strict reversible decoding rejects effective gamma and lookup-table curves.
Raw encoders accept per-plane `Jpeg2kOptions::point_transforms` before
component prediction, color conversion or wavelet analysis. Plane indices
are zero-based, including frame-major input to `encode_component_planes`.
Use `tile_point_transforms` to override a curve for a zero-based
`(tile, input_plane)` pair. Tiles follow raster order on the reference grid.
`PointTransform::Identity` cancels an inherited curve for that tile and plane.
Encoding preserves the source depth and sign. Gamma parameters use the
precision stored in the marker. Lookup tables must be monotone, ascending
or descending, with at least two distinct values. The encoder clips to the
table range and uses the first matching entry on a plateau. Both curves
can lose precision even when spatial coding is reversible.

```rust
use jpeg2k::{encode, Jpeg2kOptions, PointTransform};

let mut options = Jpeg2kOptions::default();
options.signed = true;
options.point_transforms.insert(0, PointTransform::SignMagnitude);
options.tile_width = 2;
options.tile_point_transforms.insert((1, 0), PointTransform::Identity);
let mut bytes = Vec::new();
encode(&[0x8000, 0xffff, 0, 1], 4, 1, &options, &mut bytes)?;
# Ok::<(), jpeg2k::error::CodecError>(())
```

Raw codestreams can combine HT block coding with custom kernels,
component transforms and Annex K point transforms. Enable `htj2k` and
set `high_throughput` on both encode and decode. JP2, JPH and DICOM writers
reject custom kernels and Annex K options. DICOM Part 2 collections use
Part 1 block coding and Annex J transforms.

For interoperability with OpenJPH 0.33.0, use the built-in reversible
5/3 kernel. An equivalent custom ATK kernel produces identical tile packets
here, but OpenJPH reconstructs different pixels. It reads the two lifting
steps in synthesis order. This crate writes them in decomposition order
(−1, then +1), as in [ITU-T T.801, clause A.3.5 and Table G.2](https://www.itu.int/epublications/publication/itu-t-t-801-v3-2023-08-information-technology-jpeg-2000-image-coding-system-extensions).

To check sign-magnitude conversion in both directions and decode an ATK
kernel with identical lifting steps, put OpenJPH's
`ojph_compress` and `ojph_expand` on the search path and run

```sh
DICOS_OPENJPH_INTEROP=1 cargo test --locked -p pure_jpeg2k --features htj2k --test nlt ht_sign_magnitude_float_words
DICOS_OPENJPH_INTEROP=1 cargo test --locked -p pure_jpeg2k --features htj2k --test atk ht_spatial_kernel_openjph
```

The separate custom 5/3 check fails on OpenJPH 0.33.0. To test another version, run

```sh
DICOS_OPENJPH_ATK53=1 cargo test --locked -p pure_jpeg2k --features htj2k --test atk ht_custom_53_openjph
```

`decode_planar` and its wide variants reconstruct Part 2 component collections
on a common sampling grid. The main header can specify multiple stages of
reversible or irreversible matrix decorrelation, dependency prediction,
and component wavelets with offsets and channel reordering. In addition
to 5/3 and 9/7, the raw decoder accepts Annex G/H custom spatial and component kernels
(ATK) with symmetric or constant boundary extension. Parameters can be
signed 8/16-bit integers or binary32/64/128. Scale-only kernels with zero
lifting steps require binary32, binary64 or binary128 to meet the minimum
ATK marker length. The decoder rounds binary128
to binary64 once, using nearest with ties to even. It rejects nonfinite
parameters, overflow and nonzero values that round to zero. Reversible
lifting also rejects inexact conversions and requires integral parameters
and intermediate samples within the exact 53-bit range.
The first tile-part can replace kernels (ATK), arrays (MCT), collections (MCC)
or the stage order (MCO). An empty order disables the component transform
for that tile and restores ordinary DC level shifting. CBD defines the
output count and precision for the whole image.
Both coded and reconstructed sample counts must fit the decode limit.
Segmented MCT and MCC definitions may be interleaved and have a combined
payload limit of 32 MiB per header.

`encode_component_wavelet` accepts up to 16,384 frame-major planes of signed or
unsigned samples. It applies one wavelet level across frames
independently for each channel. Reversible quantization uses integer 5/3.
Scalar derived and expounded quantization use floating-point 9/7 across
frames and within tiles. Fractional coefficients are retained until spatial
quantization. The DICOS crate handles fragmentation and groups larger frame
sets into separate codestreams.

For multiple levels set `options.part2_transform` to
`ComponentTransform::MultilevelWavelet { levels: 3, origin: 0 }` and call
`encode_component_planes`. The origin sets the first frame's phase.
The coded and reconstructed images each allow up to 16,384 planes.
Previous-frame prediction and explicit transform arrays retain a 256-frame limit.

Both component encoders accept 1–38 bit samples. Reversible coding uses
integer coefficients. Scalar quantization uses floating-point spatial
coefficients and can lose low bits before quantization. Raw component
collections also accept custom wavelets and point transforms above 32 bits.
At 38 bits reversible coefficients must fit 37 magnitude planes.
On `CodecError::CoefficientOverflow`, a caller can retry smaller collections
when no coefficient array fixes the group size.

For a single frame the encoder adjusts the synthesis offset
independently for each tile and channel. If both 38-bit endpoints occur
in one channel, choose a tile size that separates them. Set `num_decomp_levels` to zero to avoid
spatial wavelet growth at high precision.

`encode_component_planes` uses the same input layout. Set
`Jpeg2kOptions::part2_transform` to `ComponentTransform::PreviousFrame`
for Annex J dependency coding. Each channel starts with a centered sample
and continues with signed differences from the preceding frame. Scalar
quantization can accumulate error across frames. The default is `Wavelet`.

For reversible quantization, pass `ReversibleMatrix` or
`ReversibleDependency` with signed 32-bit coefficients in Annex J synthesis
order. For N frames a matrix has N+1 rows of N coefficients. Each dependency
row j from 1 through N−1 has j prediction weights and a power-of-two divisor.
Both transforms operate independently per channel. The encoder expands the
coded precision as needed up to 17 bits for 1–16 bit output and 33 bits for
17–32 bit output. The limit for 33–38 bit output is 38 bits. Excess precision returns an error.

Scalar quantization also accepts `IrreversibleDependency` with packed
fractional weights (no divisors) and `IrreversibleMatrix` with separate
row-major analysis and synthesis arrays. For M frames and N coded planes
per channel, provide an N × M analysis array and an M × N synthesis array.
Only the synthesis array is stored. The caller chooses the reconstruction
and any intentional dimensionality reduction. The encoder checks dimensions
and finite coefficients, without assuming that the matrices are inverses.
For explicit matrices, each frame dimension must fit within 256.

Use `Jpeg2kOptions::part2_tile_transforms` with `encode_component_planes` to
override the default by zero-based tile index in raster order. For example,
`options.part2_tile_transforms.insert(1, ComponentTransform::PreviousFrame);`
selects prediction for the second tile. Each tile must use the same coded
and reconstructed plane counts and the same quantization mode. The encoder
chooses a shared coded precision large enough for all transformed tiles.
The dedicated `encode_component_wavelet` function always uses wavelets.

Raw encoders accept one `Jpeg2kOptions::spatial_kernel` for all tiles and
coded components. Supply steps in analysis order. `first_odd` describes the
last analysis step. Reversible coding defaults to signed 16-bit parameters.
Scalar quantization defaults to binary64 and needs a nonzero scale with
zero shifts and residues. Set `wavelet_parameter_format` to override the
storage format of both spatial and component kernels. Binary128 stores
the supplied binary64 parameters exactly. Binary32 rounds lossy parameters
before analysis. Integer formats and reversible coding require exact
representation. The encoder tracks
lifting dependencies when generating Maxshift ROI masks. Coefficients must
fit the signaled band precision.

A reversible Haar kernel (T.801 Table H.4) can be specified as follows.

```rust
use jpeg2k::{Jpeg2kOptions, LiftingStep, WaveletExtension, WaveletKernel};

let mut options = Jpeg2kOptions::default();
options.spatial_kernel = Some(WaveletKernel {
    extension: WaveletExtension::Constant,
    first_odd: false,
    scale: None,
    steps: vec![
        LiftingStep { offset: 0, shift: 0, residue: 0, taps: vec![-1.] },
        LiftingStep { offset: 0, shift: 1, residue: 1, taps: vec![1.] },
    ],
});
options.validate()?;
# Ok::<(), jpeg2k::error::CodecError>(())
```

For `encode_component_planes`, select
`ComponentTransform::CustomWavelet { kernel, levels, origin }` in
`part2_transform` or a tile override. Each channel is transformed across
frames independently. Choose 1–32 dyadic levels and a component-grid
origin. The origin sets the low/high parity at each level. Spatial and
component kernels may coexist and must match the quantization mode.
Use the DICOS crate to assemble DICOM multi-frame collections. DICOM
writers exclude ATK definitions even when used only in a tile override.

### ISO reference tests

To test 23 Profile 0 and 1 streams, two high-fidelity streams, four Part 2 streams, three JPX files, 40 raw HT streams and 20 JPH files, extract the
[ISO/IEC 15444-4 electronic insert](https://standards.iso.org/iso-iec/15444/-4/ed-4/en/electronic_insert.zip)
under `target/fixtures/iso15444-4` and run from the workspace root. The test
compares the highest-budget JPH files to nine JP2 images and five PGM planes.
The profile tests check per-plane peak and mean squared error against
[ITU-T T.803](https://www.itu.int/rec/T-REC-T.803-202402-I/en) Tables C.1, C.4 and C.6–C.8.
Class 0 checks include the prescribed resolution reductions, color
transforms, bit-depth shifts and upper-left crops. The same reference
checks run on the highest supplied bit budget for each of 23 HT and two
mixed coding sets when `htj2k` is enabled.
The Part 2 tests compare each reconstructed component with its PGX reference.
The JPX tests compare both images in `multi_img.jpx`, the first layer of
`reboxing.jpx` and all three planes of `float.jpx` against the supplied TIFFs.
The second reboxed layer has no separate reference TIFF. Its rendered gray
values are compared to its native samples.
The dataset test wraps the ISO grayscale and RGB streams in synthetic DICOM
files and reads the last frame after fragmentation.

```sh
JPEG2000_CONFORMANCE="$PWD/target/fixtures/iso15444-4/files" \
  cargo test --locked --release -p pure_jpeg2k --all-features --test profiles --test jph --test jpx --test nlt --test mct -- --ignored
JPEG2000_CONFORMANCE="$PWD/target/fixtures/iso15444-4/files" \
  cargo test --locked --release -p dicos --features jpeg2k --test jpeg2k_mc -- --include-ignored
```

## Transfer Syntax

DICOM uses `1.2.840.10008.1.2.4.90` for lossless and `1.2.840.10008.1.2.4.91` for general JPEG 2000.

## Usage

Add the package under the plain import name:

```toml
[dependencies]
jpeg2k = { package = "pure_jpeg2k", version = "3.1" }
```

### Encoding

```rust
use jpeg2k::{encode, Jpeg2kOptions};

let pixels: Vec<u16> = (0..64).map(|i| i * 1000).collect();
let opts = Jpeg2kOptions::default();
let mut compressed = Vec::new();
encode(&pixels, 8, 8, &opts, &mut compressed).unwrap();
```

### Reduced resolution

Set `DecodeOptions::reduce` to skip the finest wavelet resolutions. For
example, `2` gives a quarter of the original width and height when both
dimensions and the origin are multiples of four. The decoder rounds each
grid endpoint up independently. Use `decode_planar` for the resulting
origin and component dimensions. Expected dimensions and sample limits
apply to the original stream. Every tile component must provide the
requested levels. This works with `max_layers` and requires a complete
standard codestream.

### Progressive quality layers

Set `preview_layers` to the number of low magnitude bit planes to withhold
from each preview, in strictly decreasing order. The minimum is 1. The
maximum is 30 for up to 16 bits of precision, 36 for wider samples and 73
with Maxshift. For example, `vec![8, 4]` emits three layers. The first omits eight planes, the
second omits four, and the last carries all remaining coding passes.
A block with no significant bits above the cutoff contributes nothing yet.
The cutoffs apply to wavelet coefficients after any quantization. They do
not specify a byte budget or a bound on pixel error.

```rust
use jpeg2k::{decode_with_options, encode, DecodeOptions, Jpeg2kOptions};
use std::num::NonZeroU16;

let pixels: Vec<u16> = (0..4096).map(|v| v * 13).collect();
let mut opts = Jpeg2kOptions::default();
opts.preview_layers = vec![8, 4];
let mut stream = Vec::new();
encode(&pixels, 64, 64, &opts, &mut stream).unwrap();

let mut decode = DecodeOptions::default();
decode.max_layers = NonZeroU16::new(2);
let (preview, _, _) = decode_with_options(&stream, 64, 64, decode).unwrap();
decode.max_layers = None;
let (full, _, _) = decode_with_options(&stream, 64, 64, decode).unwrap();
assert_eq!(full, pixels);
```

The decoder requires a complete codestream. It reads all packet headers
and checks body lengths, skipping entropy decoding for later layers.
A limit above the available layer count returns the full reconstruction.
The same option applies to `decode_rgb` and `decode_planar`.

### Regions of interest

Use `regions_of_interest` with quality layers to transmit selected pixels
earlier. Rectangles use half-open ranges relative to the upper left of the
image, even with a nonzero grid origin. The encoder takes their union per
component, maps the selection to each sampled tile and includes the
neighbouring coefficients required by inverse wavelet lifting. The
codestream signals a Maxshift value per selected component. It does not
store the original rectangle coordinates.

```rust
use jpeg2k::{encode, Jpeg2kOptions, RegionOfInterest};

let pixels: Vec<u16> = (0..4096).collect();
let mut opts = Jpeg2kOptions::default();
opts.precision = 12;
opts.regions_of_interest.push(RegionOfInterest {
    x: 16..48, y: 24..40, component: None,
});
opts.preview_layers = vec![15];
let mut stream = Vec::new();
encode(&pixels, 64, 64, &opts, &mut stream).unwrap();
```

For independent reversible components, the shift is the precision plus
three with decomposition or plus one without it, capped at 37.
The reversible color transform adds one guard bit when space permits. For scalar coding it is the largest subband exponent plus one.
A preview that omits exactly that many low planes includes all selected
coefficients. Neighbouring pixels may also gain detail. The final reversible
layer retains all source pixels. With 9/7, reconstruction rounding in
selected coefficients can differ from a stream encoded without Maxshift.

Maxshift allows preview cutoffs up to 73. If a single packet contribution
would exceed 164 passes, add an intermediate preview to split it.
For [OpenJPEG 2.5.4 interoperability](https://github.com/uclouvain/openjpeg/blob/8314119b067c0fc77834731168daaebd379fdb12/src/lib/openjp2/t1.c#L2026-L2035),
keep the shifted magnitude width below 31 bits and leave selective bypass
off. Testing found different preview pixels with Maxshift and bypass
together. The Rust codec uses the pass ordering in
[T.800 Table D.9](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.800-201906-S%21%21PDF-E&lang=f&type=items#page=114).

### Target byte size

`rate::encode` and `rate::encode_rgb` first try the supplied settings.
If the complete stream exceeds the budget, they search scalar quantization
steps and return the finest tested fit with its actual quantizer. The
fallback is lossy. Encoded sizes can vary nonmonotonically, so this is
a ceiling on successful output, without an optimality guarantee. Use
`rate::select` with an encoding closure for larger sample types.

### Lossy encoding

Select a scalar quantizer explicitly. The step controls precision and does
not target a particular file size or guarantee a maximum pixel error.

```rust
use jpeg2k::{encode, Jpeg2kOptions, Quantization, QuantizationStep};

let pixels: Vec<u16> = (0..4096).collect();
let mut opts = Jpeg2kOptions::default();
opts.precision = 12;
let step = QuantizationStep { exponent: 11, mantissa: 512 };
opts.quantization = Quantization::ScalarExpounded(vec![step]);
let mut compressed = Vec::new();
encode(&pixels, 64, 64, &opts, &mut compressed).unwrap();
```

The example uses a step of 2.5 in normalized coefficient units. For a
component with precision P the interval is
`2^(P - exponent) × (1 + mantissa/2048)`. Exponents range from 0 to 30
for up to 16 bits of precision and 0 to 31 for wider samples. Mantissas
range from 0 to 2047. A single expounded step applies to all
bands. A full table has `1 + 3 × levels` entries for the largest configured
depth, starting with LL and continuing with HL, LH, HH at each resolution
from coarsest to finest. Shallower components use a prefix of the table.
`Quantization::ScalarDerived(step)` writes only the LL step and derives
all detail steps from it according to T.800 Annex E.

### Wide grayscale, RGB and native planes

Use `encode_gray32` and `decode_gray32` for `u32` samples. Set
`options.precision` explicitly because it defaults to 16. Signed samples
use sign-extended `i32` values cast to `u32`. For independent planes,
`encode_planar32` and `decode_planar32` take and return `PlanarImage<u32>`.
The wide path uses 64-bit integer intermediates for reversible transforms
and limits the sum of native samples to 2²⁷. The irreversible path uses
single-precision floating point and can lose low bits before quantization.

For 33–38 significant bits use `encode_gray64`, `encode_rgb64` or
`encode_planar64` with `u64` words. The corresponding decoders are
`decode_gray64`, `decode_rgb64` and `decode_planar64`. The sum of native
sample counts is capped at 2²⁶ for these APIs.

The reversible encoder uses the guard bits when a nominal subband
exponent exceeds the five-bit QCD field. [T.800 Table A.11 and Equation
E-2](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.800-201906-S%21%21PDF-E&lang=f&type=items)
limit the available coding combinations. The largest representable
coefficient magnitude is 2³⁷−1. Encoding fails before writing any bytes
if the transform exceeds a band's bit budget. For example, with zero
decomposition levels, a signed 38-bit sample of −2³⁷ exceeds that limit.
The encoder never switches to lossy coding automatically.

The tests compare 17-, 20- and 24-bit PGX samples with OpenJPEG. The
signed reference input uses the unsigned packets with the SIZ sign bit
set. Tests through 32 bits include signed extrema, tiles, offset grids
and reversible color transforms. Full-range interoperability above
24 bits remains unverified.

### Signed 16-bit encoding

Unsigned encoding is the default. For signed images, pass the two’s-complement
words unchanged and set `signed`. The encoder marks the component signed in SIZ
and skips the unsigned DC level shift.

```rust
use jpeg2k::{decode, encode, Jpeg2kOptions};

let samples = [i16::MIN, -1, 0, i16::MAX].repeat(1024);
let words: Vec<u16> = samples.iter().map(|&v| v as u16).collect();
let mut opts = Jpeg2kOptions::default();
opts.signed = true;
let mut compressed = Vec::new();
encode(&words, 64, 64, &opts, &mut compressed).unwrap();
let (decoded, _, _) = decode(&compressed, 64, 64).unwrap();
assert_eq!(decoded, words);
```

### Decoding

```rust
use jpeg2k::decode;

let (decoded, width, height) = decode(&compressed, 8, 8).unwrap();
assert_eq!(decoded, pixels);
```

## Supported Image Types

| Pixel Type | Precision | Components | Description |
|------------|-----------|------------|-------------|
| `[u64; 4]` | 1–38 bit unsigned | 4 | `encode_jp2_rgba64` and `decode_rgba64` |
| `[u64; 3]` | 1–38 bit unsigned | 3 | `encode_rgb64` and `decode_rgb64` |
| `u64` | 1–38 bit signed or unsigned | 1 | `encode_gray64` and `decode_gray64` |
| `[u32; 4]` | 1–32 bit unsigned | 4 | `encode_jp2_rgba32` and `decode_rgba32` |
| `[u32; 3]` | 1–32 bit unsigned | 3 | `encode_rgb32` and `decode_rgb32` |
| `u32` | 1–32 bit signed or unsigned | 1 | `encode_gray32` and `decode_gray32` |
| `[u16; 4]` | 1–16 bit unsigned | 4 | `encode_jp2_rgba` and `decode_rgba` |
| `[u16; 3]` | 1–16 bit unsigned | 3 | `encode_rgb` and `decode_rgb` |
| `u16` | 1–16 bit unsigned | 1 | Encode and decode |
| `u16` | 1–16 bit signed | 1 | Set `signed = true` to encode. Cast decoded words to `i16` for signed values. |

## Architecture

```
jpeg2k/src/
  lib.rs          # Public API (encode, decode, Jpeg2kOptions, TRANSFER_SYNTAX_UID)
  codestream.rs   # Codestream reader/writer, top-level encode/decode
  markers.rs      # JPEG 2000 marker constants and segment structures
  bitstream.rs    # Bit-level I/O utilities
  dwt.rs          # 5/3 and 9/7 wavelet transforms
  tile.rs         # Tile-level encoding and decoding
  rct.rs          # Reversible Color Transform (identity for grayscale)
  mq.rs           # MQ binary adaptive arithmetic coder
  ebcot.rs        # EBCOT block coding (Tier-1 and Tier-2)
  error.rs        # Error types
```

### Processing Pipeline

The encoder processes an image through these stages:

1. **Tiling** -- Partition the image into tiles (default: single tile)
2. **RCT** -- Reversible Color Transform (identity for single-component)
3. **DWT** -- 5/3 reversible wavelet transform via lifting, producing LL/LH/HL/HH subbands at each decomposition level
4. **Quantization** -- Identity (no quantization) for lossless mode
5. **EBCOT Tier-1** -- Code each code-block independently using three coding passes (significance, refinement, cleanup) with the MQ coder
6. **EBCOT Tier-2** -- Organize coded data into packets and layers
7. **Codestream** -- Write markers and tile-part data

## JPEG 2000 Codestream Format

```
SOC  - Start of Codestream (0xFF4F)
SIZ  - Image and Tile Size (0xFF51)
       Image dimensions, tile dimensions, component count, precisions
COD  - Coding Style Default (0xFF52)
       Progression order, decomposition levels, code-block size, transform
QCD  - Quantization Default (0xFF5C)
       Quantization style, step sizes per subband
SOT  - Start of Tile-part (0xFF90)
       Tile index, tile-part length
SOD  - Start of Data (0xFF93)
[tile-part coded data: packets containing EBCOT code-block bitstreams]
EOC  - End of Codestream (0xFFD9)
```

Set `tile_width` and `tile_height` on `Jpeg2kOptions` to write one
tile-part per tile. Each zero dimension spans the image. Decoding accepts
multiple parts per tile. Set `image_origin` and `tile_origin` in reference-grid
coordinates. The first tile must contain the top-left image sample.
`precinct_exponents` lists log2 width and height from the coarsest resolution
to the finest. An empty list uses 15 for both axes. Set `progression` to
`Lrcp` (default), `Rlcp`, `Rpcl`, `Pcrl` or `Cprl`. The `sop` and `eph`
flags enable packet markers.

Set `progression_changes` to emit a main-header POC. Each `ProgressionChange`
selects a range of resolutions and components, with exclusive upper bounds.
Set `layer_end` to the exclusive layer bound, at most `preview_layers.len() + 1`. Volumes may overlap, and
each packet is emitted on its first visit. The encoder rejects incomplete
coverage before writing to the caller.

`packet_headers` defaults to `PacketHeaders::Inline`. Use `PacketHeaders::Main`
to store headers in the main header (PPM) or `PacketHeaders::TilePart` for
each tile-part (PPT). SOP stays with the packet body. EPH follows the header
in all three modes. Packed segments are limited to 256 per header, with up
to 65,532 payload bytes each. Encoding fails if a packet header cannot fit
in a segment.

Use `component_coding` to set different wavelet depths, code-block sizes or
precinct grids per channel. The encoder emits matching quantization tables
when the wavelet depth changes. For example, to change only the green channel
of an RGB image with default precincts, use the following settings.

```rust
let mut options = jpeg2k::Jpeg2kOptions::default();
let mut green = options.default_coding();
green.num_decomp_levels = 3;
green.cb_width_exp = 5;
options.component_coding[1] = Some(green);
```

### JPX codestreams and layers

`JpxFile::parse` indexes [T.801 Annex M](https://www.itu.int/rec/T-REC-T.801)
contiguous codestreams and fragment tables in file order. Use zero-based
codestream indices for native planes and layer indices for rendered pixels.

Multiple Codestream boxes (`j2cx`) may nest. The reader visits their contents
in file order and checks each `j2ci` stream count and nonzero size hint.
The final child can differ in length and stream count. The index stores
borrowed slices, so selecting one stream does not reconstruct its neighbors.

```rust
use jpeg2k::{decode_planar, JpxFile};

fn inspect(data: &[u8]) -> Result<(), jpeg2k::error::CodecError> {
    let file = JpxFile::parse(data)?;
    for index in 0..file.codestream_count() {
        let stream = file.codestream(index, 64 << 20)?;
        let image = decode_planar(&stream, Default::default())?;
        println!("{} x {}", image.width, image.height);
    }
    Ok(())
}
```

The byte limit applies to each requested stream, counting repeated fragment
ranges each time. Contiguous streams borrow the input. Use
`DecodeOptions::max_samples` to limit decoded samples.

For fragments in other files, `data_references()` lists the URLs from the
JPX Data Reference box in table order. Treat them as untrusted strings.
Use `resolve_references` to supply complete byte slices from known resources.
The decoder performs no filesystem or network access.

```rust
use jpeg2k::JpxFile;

fn read_first(index: &[u8], pixels: &[u8]) -> Result<Vec<[u16; 4]>, jpeg2k::error::CodecError> {
    let mut file = JpxFile::parse(index)?;
    file.resolve_references(|url| (url == "pixels.bin").then_some(pixels));
    file.decode_layer_rgba(0, 64 << 20, Default::default())
}
```

Each call replaces all bindings. Unresolved entries only cause errors when
a requested fragment uses them. Fragment offsets start at the beginning of
the selected resource. Reference zero selects the JPX file itself.

- `decode_layer_rgba(index, max_bytes, options)` renders a single independently
  mapped layer, including cross-references to image, color and channel
  definitions. The byte limit includes all selected streams and referenced
  header payloads.
- `decode_layer_float32(index, max_bytes, options)` returns binary16 or
  binary32 planes specified by the Pixel Format box. Direct channels retain
  native sampling. Mapped or registered layers use the common grid after
  component selection and palette lookup. All planes retain the original
  precision field. For a single layer use `decode_float32(max_bytes, options)`.
- `decode_layer_rgba_f32(index, max_bytes, options)` returns straight RGBA.
  Floating-point gray and sRGB may extend outside 0–1. Alpha must be finite
  and within 0–1. Chroma keys compare the original sample words. ICC
  conversion uses the same supported profiles as JP2 rendering. Integer
  layers are normalized to 0–1, including wide integer samples.

Use `layer_count()` to enumerate layers. `layer_dimensions(index, max_bytes)`
reads the full-resolution dimensions from headers without assembling the
codestreams. Only indirectly referenced header bytes count toward this limit.

An Opacity box (`opct`) in a layer replaces the shared channel definitions
according to [T.801 §M.11.7](https://www.itu.int/rec/T-REC-T.801).
`decode_layer_rgba` accepts straight or premultiplied alpha in the final
channel, including alpha from a separate codestream. For chroma keys it
compares all unsigned color samples after palette lookup at their original
depths, before scaling or color conversion. Matching pixels retain their
color with zero alpha. The output always uses straight alpha.

With explicit registration (`creg`), channels follow the order of the selected
codestreams in the registration table. The layer covers their overlapping area,
rounded outward to whole grid points. Rendering replicates the preceding
sample and extends the first sample over any fractional leading edge.
`max_samples` bounds the sum of native samples across streams and separately
the registered output. Without registration each layer uses the corresponding
codestream.

Compositing Layer Extensions (`jclx`) repeat header templates. The reader
calculates the selected repetition on demand, including when the last
extension infers its repetition count from the remaining codestreams.
For registered layers it follows the Cmap equation in
[T.801 Amendment 3 §M.11.21](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.801-201303-S%21Amd3%21PDF-E&lang=e&type=items#page=27).
Indices below the number of top-level codestream headers remain global.
Local indices begin immediately after that range in each template.
The preceding index-range condition uses a different lower bound for later
extensions. Interoperability with those files needs independent confirmation.

### JPX composition and animation

Use `encode_jpx` to package independent raw JPEG 2000 codestreams in display
order. Each layer uses one codestream with gray, gray-alpha, RGB or RGBA
channels. The writer copies compressed bytes unchanged. It validates the
headers and composition before writing and leaves entropy validation to the
decoder. HT block coding is unsupported by this writer.

```rust
use jpeg2k::{encode_jpx, JpxLayer};
use std::time::Duration;

fn overlay(background: &[u8], foreground: &[u8]) -> Result<Vec<u8>, jpeg2k::error::CodecError> {
    let mut base = JpxLayer::new(background);
    base.duration = Some(Duration::from_millis(500));
    let mut overlay = JpxLayer::new(foreground);
    overlay.offset = (16, 8);
    overlay.size = Some((160, 90));
    overlay.duration = Some(Duration::from_millis(500));
    let mut bytes = Vec::new();
    encode_jpx(&[base, overlay], 640, 480, Some(0), &mut bytes)?;
    Ok(bytes)
}
```

By default all layers draw a single still. Set a positive duration on the
last layer of each frame or use `None` for an indefinite pause. The frame
persists by default. Set `persist = false` on its closing layer to restore the
previous background. A layer's optional crop uses source coordinates before
scaling. Set `floating_point = true` for binary16 or binary32 sample words.
Use `animation_f32` or `presentation_f32` to composite mixed integer and
floating-point layers without clipping floating-point colors.

`file.animation(max_bytes, max_instructions, options)?` returns `None` when
there is no primary Composition box. Otherwise the iterator executes one
pass over the top-level instructions in [T.801 §M.5.3](https://www.itu.int/rec/T-REC-T.801).
Use `dimensions()` for the canvas size and `repetitions()` for the number of
additional plays (`None` means loop indefinitely). Start a fresh iterator
for each play. Each `JpxFrame` contains straight RGBA pixels scaled to
0–65535 and a duration. A missing duration requests a pause for user input.

The canvas starts transparent. Instructions crop, rotate, mirror, resize
with nearest-neighbor sampling and blend layers over it. Zero-life draws
accumulate until a frame closes. The closing instruction controls whether
the entire frame persists. Layer reuse always starts from the original layer.
The instruction limit includes skipped layers and repeated instructions,
even inside a single frame. The byte budget applies per layer decode and
`max_samples` also bounds the four-channel canvas.

For files with supplementary presentations, enumerate
`0..file.presentation_count()` and call
`file.presentation(index, max_bytes, max_instructions, options)?`.
Each pass starts with the primary frames and follows the selected thread
through the Compositing Layer Extensions boxes (`jclx`). An extension with
fewer threads uses its last one. Extensions without threads contribute no
frames. Each thread inherits the persistent primary canvas. Overlays and
layer reuse from earlier extensions do not carry over.

`JpxFrame::start` gives the time relative to the start of the pass.
It can be unknown after an indefinite pause. An extension's explicit
start time truncates earlier frame durations, including pauses.
The iterator checks declared frame counts as it runs. Consume it through
the end to detect missing frames. The instruction budget covers the full
pass, including the primary prefix. See
[T.801 Amendment 3 §§M.11.21–22](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.801-201303-S%21Amd3%21PDF-E&lang=e&type=items#page=27).

For reduced playback, set `DecodeOptions::reduce` as for a single layer.
The decoder skips wavelet levels before blending. It rounds both crop edges
on the source grid and both destination edges on the canvas grid up
independently. A destination that disappears at this scale still advances
playback. A magnified crop between samples extends an edge sample.
`dimensions()` reports the reduced canvas. Sample limits still apply at
full resolution. Every decoded layer must provide the requested levels.

DICOM JPEG 2000 frames still use raw codestreams.

### JP2 and JPH grid resolution

`Jp2Resolution::read(&bytes)?` reads capture and default display resolution
without decoding samples. Each optional pair is ordered vertically then
horizontally. `GridDensity` preserves the exact fraction and signed decimal
exponent from [T.800 §I.5.3.7](https://www.itu.int/rec/T-REC-T.800).
Use `points_per_meter()` for the corresponding floating-point value.

```rust
use jpeg2k::{GridDensity, Jpeg2kOptions};

let mut options = Jpeg2kOptions::default();
let vertical = GridDensity::new(25, 2, 3).unwrap();
let horizontal = GridDensity::new(1, 1, 4).unwrap();
options.jp2_resolution.capture = Some([vertical, horizontal]);
assert_eq!(vertical.points_per_meter(), 12_500.0);
```

The planar and RGBA file encoders write only the supplied pairs. Raw
codestreams have no resolution boxes. Changing these values does not
resample pixels or affect wavelet resolution levels.

### JP2 color rendering

For JP2 input, `decode_rgb`, `decode_rgb32` and `decode_rgb64` render enumerated
sRGB, grayscale and sYCC on the reference grid. They honor channel definitions,
combine direct channels with signed or unsigned palette columns, and replicate subsampled
planes. Each channel uses its own full range. RGB output uses the widest color
channel's precision, independent of opacity and palette index depth.
Grayscale values are repeated across RGB without rescaling. The decode
sample limit applies separately to the native planes and the expanded triplets.
Restricted ICC v2/v4 input and display profiles with an XYZ connection space render to sRGB
at the source precision. Grayscale and RGB matrix profiles support identity,
gamma, sampled and parametric tone curves. Enable `icc` (Rust 1.87 or newer)
for lookup transforms and unrestricted method 3 profiles in a single color
header. The optional renderer accepts RGB or grayscale ICC v2/v4 profiles
with XYZ or Lab connection spaces and requests perceptual rendering to sRGB.

`decode_rgba`, `decode_rgba32` and `decode_rgba64` return straight RGBA on the
reference grid. JP2 channel definitions select straight or premultiplied
whole-image opacity. The decoder removes premultiplication before color
conversion and scales opacity to the color precision. Without channel
definitions, two planes imply gray and alpha, four imply RGBA, and images
without opacity become opaque. The RGB functions reject extra alpha channels.
The sample limit includes all four output channels.

`encode_jp2_rgba`, `encode_jp2_rgba32` and `encode_jp2_rgba64` write a JP2
file with explicit sRGB and straight opacity definitions. All four channels
share the same precision and quantization. Reversible coding preserves opacity
within the coefficient limits above. At 38 bits with zero decomposition,
a zero sample exceeds the reversible magnitude limit.

`encode_jp2_planar(&image, color, &options, writer)` writes signed or unsigned native
planes. Choose `Jp2ColorSpace::Gray`, `Srgb`, `Sycc` or
`RestrictedIcc(profile_bytes)` to describe the supplied samples. The writer
preserves each plane's sampling grid and precision, records mixed depths in
the Bits Per Component box, and treats an extra final plane as straight
opacity. It does not convert between color spaces or undo premultiplication.
For `RestrictedIcc`, supply a valid grayscale or matrix RGB profile with
XYZ connection space. The writer checks the transform and presence of the
description, copyright and media white point tags. It embeds the original
bytes without validating every ICC field.
Use `encode_jp2_planar32` or `encode_jp2_planar64` for wider sample words.
For indexed images, mixed direct and palette channels, explicit channel
associations or premultiplied opacity, use `encode_jp2_with_layout` and
its 32- and 64-bit variants. Each `Jp2Layout` describes the color space,
palette columns and channel mappings. Supply premultiplied samples when
selecting `Jp2Association::PremultipliedOpacity`.

Use `decode_planar` or its wide variants to read the native planes, including
palette indices, without interpreting JP2 color metadata.

## References

- ITU-T Rec. T.800 | ISO/IEC 15444-1 (JPEG 2000 Part-1 Core Coding)
- ITU-T Rec. T.800 Annex C (MQ Arithmetic Coder)
- D. Taubman and M. Marcellin, "JPEG2000: Image Compression Fundamentals,
  Standards and Practice", Kluwer Academic Publishers, 2002
- DICOM Transfer Syntax: `1.2.840.10008.1.2.4.90` (JPEG 2000 Lossless)
