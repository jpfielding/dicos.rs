# JPEG 2000 Codec

[![pure_jpeg2k total downloads](https://img.shields.io/crates/d/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k)
[![pure_jpeg2k recent downloads](https://img.shields.io/crates/dr/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k)
[![pure_jpeg2k dependent crates](https://img.shields.io/crates/dependents/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k/reverse_dependencies)
[GitHub dependents](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTAx)

Pure Rust implementation of JPEG 2000 Part-1 (ITU-T T.800 / ISO/IEC 15444-1) encoder and decoder.

The default features are `encode` and `legacy-decode`. A decoder that only
needs standard streams can use the following dependency.

```toml
jpeg2k = { package = "pure_jpeg2k", path = "crates/jpeg2k", default-features = false }
```

Add `features = ["encode"]` if you previously disabled defaults to exclude
only the legacy decoder. The `icc` and `htj2k` features work independently.
Without `encode`, the public encoding functions, strided input, JPX
externalization, rate control and profile presets are unavailable. The
decoder retains shared coding parameters, transforms, packet and container
helpers. Cargo combines features across users of the same dependency, so
another dependency enabling `encode` restores those APIs.

Use `Jpeg2kOptions::comments` to write ordered binary and Latin-1 main-header
COM segments. Read them with `jpeg2k::comments(bytes)?` on raw codestreams,
JP2 or JPH. Use `jpeg2k::tile_part_comments(bytes)?` separately for tile-part
headers. Each `TilePartComment` includes the tile number, part number and
comment in wire order. Set `Jpeg2kOptions::tile_part_comments` to write
these entries. The writer preserves order within each part and rejects
addresses absent from the encoded tile grid or part schedule. Each reader accepts at most 65,536 entries and
32 MiB of encoded payload.

## Cinema and IMF frame presets

`profile::Profile::encode` accepts three full-resolution unsigned 12-bit
components. Supply the intended color space yourself. The presets use
a single tile, five decompositions and 32 × 32 code blocks. Cinema 2K
supports 24 or 48 fps and Cinema 4K supports 24 fps. Both the complete
frame and each component’s packet payload must fit the rate limits.
Use `profile.encode_cinema(&pixels, width, height, target_bytes)?` to
try the preset first and then search for a scalar quantization that
fits all three constraints. The byte ceiling includes the raw codestream
headers. Search can miss a better fit because size is not monotonic.

For reversible or irreversible IMF 2K, 4K or 8K, use `encode_imf` to set
the main level, sublevel and integer frame rate. Zero levels leave their
corresponding rate limits unrestricted. Oversized frames return an error.
For fractional rates, pass a positive `(frames, seconds)` pair such as
`(30000, 1001)` to `encode_imf_rational` or `encode_imf_planar_rational`
in place of the integer frame rate. Both rate checks use exact arithmetic.
Use `encode_imf_planar` for one to three unsigned components with independent
8–16-bit precision and origin (0, 0). The first component must be full size.
The others can both use half horizontal resolution, rounded up for odd
widths. This API preserves component grids without color conversion and
counts actual samples for the main-level limit. Irreversible coding uses
one quantization table based on the widest component.

These presets do not perform sequence rate control or certify conformance.

With `htj2k`, use `profile::HtProfile::Broadcast` or `profile::HtProfile::Imf`
for OpenJPH-style raw frames. Call `profile.options(levels)?` then
`profile.encode(&image, &options)?` with a `PlanarImage`. Both presets use CPRL,
TLM and component tile-parts. They emit the ordinary HT capability value
(`Rsiz = 0x4000`).

For timed HT frames, create `let mut sequence = profile.sequence(bits_per_second, 30000)?;`
and call `sequence.encode(&image, &options, 1001)?` for each frame at
30000/1001 fps. `sequence.budget(1001)?` reports the available bytes before
encoding. Unused capacity carries forward without a burst limit. Failed
attempts consume no time or bytes. Tight budgets can trigger lossy coding
where permitted. The budget covers raw codestream bytes only and does
not enforce profile levels.

- Broadcast supports 1–4 unsigned 8–12-bit components, 1–5 decomposition levels
  and one or four tiles.
- IMF supports 1–3 unsigned 8–16-bit components up to 8192 × 6224 and 1–7 levels.
  Reversible encoding also accepts square tiles of 1024, 2048 or 4096 samples
  with at most 4, 5 or 6 levels respectively.

## Expanding subsampled components

Call `image.upsample(max_samples)?` to replicate samples over their
reference-grid intervals without color conversion. The limit counts
all output samples across all components, including full-size planes.
The method checks every layout and the total budget before modifying
the image. It preserves the origin, precision and signedness.

With a nonaligned origin, positions before the first native sample are
zero. This also applies to a cropped plane containing no native samples.
Use `ComponentPlane::sample_at` to look up individual values without
expanding the image.

For a gray plane with optional extra channels, call
`image.expand_gray_to_rgb(max_samples)?` to duplicate the first plane
into the red, green and blue positions. The caller identifies the first
plane as gray. This preserves native sampling, signedness and precision,
and keeps any extra channels after blue. The limit counts all output samples.

## Converting sample precision

Use `PlanarImage::convert_precision` after decoding or before encoding
native planes. For example, `image.convert_precision(&[Precision::Scale(12),
Precision::Clip(8)])?` scales the first plane to 12 bits and clips all
remaining planes to 8 bits. The last mode repeats. `Precision::Keep` or
a zero target preserves the original precision.

Clipping saturates values without changing their scale. Scaling discards
low bits when narrowing. When widening, it shifts signed values left and
maps unsigned values to the full target range, rounding down. The method
updates each plane's precision in place and preserves signedness and
sampling. Targets must fit the storage word and cannot exceed 38 bits.
Invalid samples or precisions leave all planes unchanged.

## Inspecting headers

`read_header(data)` reports the image extent, tile grid, coded component
precision, signedness and sampling, plus the main coding defaults. For
raw input, the prefix through the first SOT marker (`FF 90`) is enough.
JP2 and JPH input requires complete box framing. A successful read does
not validate tile data or predict the channel layout after transforms.

With a complete stream, `TileDecoder64::component_coding(tile, component)`
resolves the effective decomposition depth and block and precinct size
exponents after tile and component overrides. Both indices start at zero.

## Reading individual tiles

`decode_tile64(data, options, index)` reconstructs one tile in native
planes. For repeated reads, `TileDecoder64::new(data, options)` parses
the complete stream once. Call `tile_count()`, inspect `tile_bounds(index)`
and use `decode(index)` in any order. Tile indices start at zero and run
left to right, then top to bottom, even if tile parts arrive out of order.

Bounds are absolute, half-open ranges clipped to the reduced image.
Reduction preserves tile numbering. A tile with no remaining grid points
has empty bounds and cannot be decoded. Layout and sample limits apply
to the whole source. Reading one tile checks the other tile headers but
does not verify their packet payloads.

Set `Jpeg2kOptions::threads` or `DecodeOptions::threads` to
`std::num::NonZeroUsize::new(4)` to use up to four threads including
the caller. The default `None` uses one thread. The setting applies to
grayscale, RGB and native planes, including rate control, cropped windows
and selected components. Each worker needs scratch space for one tile.
Results and errors are assembled in raster order. Available CPUs and
tile count cap the number of workers. WebAssembly runs serially.

For native 64-bit planes, `decode_planar64_parallel(data, options, threads)`
and the other `_parallel` functions override the options with an explicit
nonzero thread count.

Use `encode_planar64_parallel(image, options, threads, writer)` to encode
tiles with the same thread limits. Workers compress independent tiles.
The caller assembles tile parts, packed packet headers and length tables
in raster order so the output matches `encode_planar64` byte for byte.
For Maxshift, workers measure each tile independently. The encoder uses
the smallest safe shift limit per component across all tiles before coding
the image. WebAssembly uses serial encoding.

## Previewing damaged code-blocks

Strict decoding is the default. For a best-effort preview, set
`DecodeOptions::conceal_block_errors` to replace a failed HT entropy
decode or an invalid MQ segmentation symbol with zero coefficients
for that block. A damaged block can affect neighboring pixels during
inverse wavelet synthesis. To identify previews containing replacements,
use the report from the same decode operation.

```rust
# fn preview(data: &[u8]) -> Result<(), jpeg2k::error::CodecError> {
let mut options = jpeg2k::DecodeOptions::default();
options.conceal_block_errors = true;
options.conceal_packet_errors = true;
let (image, report) = jpeg2k::decode_planar64_with_report(data, options)?;
if report.incomplete_tiles > 0 {
    eprintln!("Preview contains {} incomplete tiles", report.incomplete_tiles);
}
if report.concealed_blocks > 0 {
    eprintln!("Preview contains {} replaced blocks", report.concealed_blocks);
}
# Ok(())
# }
```

For HTJ2K set `options.high_throughput = true` as well. The count includes
all tile workers. It only measures detected failures in decoded blocks.
MQ streams without segmentation symbols lack this check.

The separate `conceal_packet_errors` option enables preview recovery when
a packet header cannot be decoded, an SOP or EPH marker fails validation,
or a code-block body is shorter than declared. Completed precincts survive.
Unfinished precincts contribute zero coefficients. With PLM or PLT lengths
that match the packet count and each tile-part size, the decoder skips
the damaged precinct's remaining layers and resumes at independent packets.
Packed PPM and PPT headers also require one intact EPH boundary per packet.
Without usable boundaries the decoder resumes at the next tile.
Packet lengths are framing hints, not integrity checks. A length that disagrees
with a successfully parsed packet causes an error.
`incomplete_tiles` counts affected tiles once each. The decoder still
requires valid tile boundaries and complete codestream framing.

Packet indexing, partial codestream and JPIP APIs keep packet recovery
disabled. Enabling only packet recovery leaves entropy failures fatal.
Keep both options disabled when exact samples are required.

## Reading partial codestreams

`decode_partial_planar64(data, options)` accepts a missing final EOC.
When requesting fewer layers or a reduced resolution, it can also
stop within later unrequested packet data. Supply every tile and
complete packed headers. Missing requested packets remain errors.
For JP2 and JPH, the prefix must end inside the first contiguous
codestream box (`jp2c`). Standard, extended and to-EOF box lengths
are supported. Supply the complete box header and all preceding boxes.
A closed box whose declared bytes are present still needs a valid EOC.
The decoder checks image dimensions and component depths against SIZ.
Use `decode_planar64` for strict input checks.

Use `decode_partial_tile64(data, options, index)` to read a single tile
by its zero-based raster index on the original grid. The result retains
the tile's absolute origin at the requested resolution. A reduced tile
with no samples is an error. To read selected coded planes without inverse
component transforms, use `decode_partial_tile_components64(data, options,
index, &[1, 0])`. The prefix must contain all packets needed for those
planes in that tile. Later tiles can be absent. After the requested
packets arrive, a prefix may end inside the next tile-part's comment,
packet-length table or packed header (COM, PLT or PPT).

For a crop, use `decode_partial_window64(data, options, x, y)`. The
half-open ranges are relative to the reduced image origin. A prefix may
omit later tiles outside the window or stop after the last required
precinct within a tile. A wavelet reconstruction can need samples beyond
the requested rectangle. All intervening packets in wire order must be
present. Inline, PPM and PPT packet headers are supported.

Use `decode_partial_components64(data, options, &[2, 0])` to request
coded components or `decode_partial_window_components64(data, options,
&[2, 0], x, y)` to combine selection and cropping. These skip inverse
component transforms as described below. Full-source sample limits apply
even for small windows. An explicit EOC retains normal completeness checks.

## Selecting coded components

`decode_components64(data, options, &[2, 0])` returns coded planes 2 and 0
in that order, with native sampling, level shifts and clipping. Like
OpenJPEG's `-c`, it skips inverse component transforms even when selecting
every plane. It also skips inverse point transforms and palette expansion.
Use `decode_planar64` for reconstructed channels. To select a region too,
pass half-open ranges relative to the reduced image origin to
`decode_window_components64(data, options, &[2, 0], 0..64, 0..32)`.

For a single tile, use `decode_tile_components64(data, options, index, &[2, 0])`
or call `decoder.decode_components(index, &[2, 0])` on a `TileDecoder64`.
The returned origin is absolute on the reduced image grid.

Indices must be distinct and in range. The decoder checks the full source
against sample limits and reads packet headers, but skips entropy decoding
and spatial reconstruction for unselected planes.

## Padded rows

Use `jpeg2k::strided` for grayscale, RGB or RGBA buffers with padding
between rows. Stride counts pixels, so a row of 640 RGB triplets and
eight unused triplets has stride 648. The final row needs no padding.
The functions follow the packed APIs’ precision and signedness rules,
including signed grayscale words and straight unsigned JP2 or JPH opacity.

```rust
use jpeg2k::{strided, DecodeOptions, Jpeg2kOptions};

let mut options = Jpeg2kOptions::default();
options.num_decomp_levels = 0;
let mut bytes = Vec::new();
strided::encode(&[1, 2, 99, 3, 4], 2, 2, 3, &options, &mut bytes)?;
let mut output = [42; 6];
let size = strided::decode(&bytes, 2, 2, DecodeOptions::default(), &mut output, 4)?;
assert_eq!(size, (2, 2));
assert_eq!(output, [1, 2, 42, 42, 3, 4]);
# Ok::<(), jpeg2k::error::CodecError>(())
```

The encoder skips padding without repacking the input. The decoder
reconstructs a packed image before copying active rows, so errors leave
the output untouched. Pass the original dimensions or zero for automatic
detection. Returned dimensions account for resolution reduction and
the image origin. Set `DecodeOptions::max_samples` to bound reconstruction.

## JPIP tile and precinct responses

Use `index_jp2(data, opts)` to add a root file index and a codestream index
to a single-codestream JP2. The output preserves compressed image bytes.
The indexes include main and tile headers, tile-parts, precinct packets and
packet headers. Inline, PPM and PPT headers are supported. The input must have at least one
tile-part per tile and no existing top-level file or codestream index.
The CIDX size limit is 64 MiB, including padding for unequal tile sizes.

`read_jp2_index(data)?` opens the index in a single-codestream JP2.
`codestream()` borrows the compressed bytes starting at SOC.
`main_header()` ends immediately before the first SOT. `tile_part(tile, part)`
borrows a complete tile-part and `tile_part_header(tile, part)` returns
only its header, including SOT and SOD. Pass
`tile_index()` to `tpix_tile_order` for the tile-part order.
`packet(component, tile, ordinal)?` and `packet_header(component, tile, ordinal)?`
borrow slices from that same codestream. All indices start at zero.
Within a component and tile, ordinals run by resolution, raster precinct,
then layer, independent of transmission order. For packed headers, the
packet slice contains the body alone. For inline headers it includes
the header. A zero-length body is distinct from an absent entry.
For an untrusted index, call `index.verify_packets(opts)?` before lookup.
It walks the codestream once and compares every packet range and available
header range, including empty bodies, against the stored offsets and lengths.
This checks boundaries only. It does not establish pixel integrity.

`packet_index(data, opts)` reports absolute packet ranges and the end of
each inline header for raw and boxed streams. It walks all layers and
resolutions without reconstructing pixels. The limit is 524,288 packets.
For PPM and PPT, `packed_header` locates the header including any EPH.
The packet range includes any SOP. The PPIX entry starts after SOP at
`header_end`, and PHIX points to the relocated header. Empty bodies keep
their packet order even when they share an offset. Packed records may
span marker segments at packet boundaries. A header split across markers
is rejected. OpenJPEG 2.5.4 rejects some multipart PPT streams when the
PPT sequence number restarts at zero in each tile-part.

Use `tile_part_index(data, opts)` to locate tile-parts in a raw codestream,
JP2 or JPH. Each range starts at SOT in the supplied buffer and ends just
past the payload. `header_end` points immediately after SOD. This validates
headers without decoding packets.

`encode_tpix(data, opts)` builds a standalone TPIX box with a tile-by-part
fragment array. Offsets in that box start at SOC, so the container prefix
does not affect them. The writer limits the padded index to 32 MiB and
requires at least one part per tile. Use `index_jp2` for the full file index. `tpix_tile_order(&tpix)` checks fragment
continuity and returns the wire order for `reassemble_jpt_with_order`
and `decode_jpp_planar64_with_order`. Use only a trusted complete index
from the same target. The box alone cannot prove target identity.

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

A JPT preview can end inside the next tile-part's SOT, COM, PLT or PPT
once the requested packets have arrived. The decoder checks available
tile indices, part numbers and lengths before ignoring an unfinished
header. Keep the original response bytes for subsequent requests.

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
precincts. With `skip_read_resolutions`, the same precincts can be omitted
while reconstructing a larger output grid. When `max_layers` is less than the tile's layer count, a
contiguous prefix of each required precinct covering the requested layers
is sufficient. A prefix may include bytes from later layers. The decoder
still needs the packed headers for the requested tiles.

Use `decode_jpp_components64(csn, &responses, options, &[2, 0])` or
`decode_jpt_components64` to request distinct coded planes in caller order.
These skip inverse component and point transforms. JPP can omit precinct
bins for other planes. Preserve the original bin IDs and supply packed
headers in full. JPT needs contiguous tile prefixes through the last
required packet, including intervening data for other planes.

For a crop, pass the component list followed by the reduced ranges to
`decode_jpp_window_components64` or `decode_jpt_window_components64`.
For multi-tile PPM without TLM, `JpipStream::decode_components_with_order`
accepts a trusted tile-part order from the same target.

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

## Lossy quality controls

For a normalized 9/7 step size, use
`Quantization::from_step_size(0.01, options.num_decomp_levels)?`.
The supported range is 0.00001 through 0.5. Smaller steps preserve more
detail. For grayscale use `Quantization::from_quality_factor` with
`VisualComponent::Luma` and sampling `(1, 1)`. For RGB, set the input
precision and component coding depths first.

```rust
use jpeg2k::{encode_rgb, Jpeg2kOptions};

let mut options = Jpeg2kOptions::default();
options.precision = 8;
options.num_decomp_levels = 3;
options.set_rgb_quality_factor(85.0)?;
let mut bytes = Vec::new();
encode_rgb(&[[50, 90, 172]; 1024], 32, 32, &options, &mut bytes)?;
# Ok::<(), jpeg2k::error::CodecError>(())
```

Quality ranges from 1 to 100. Even 100 uses irreversible coding.
The RGB helper enables ICT and sets separate Y, Cb and Cr step tables.
For native Y, Cb and Cr planes, call
`options.set_ycbcr_quality_factor(85.0, &image)?` before `encode_planar`.
This reads the precision of each plane, selects the chroma weights from
the sampling intervals and disables RGB conversion. It expects full-size
luma and matching chroma grids. The encoder checks sample data and
dimensions when writing the image.

For custom tables, `component_quantization` accepts optional
scalar-expounded overrides in coded component order. Each override has
one step or one per subband. Chroma weights support 4:4:4, 4:2:2 and
4:2:0. A step requiring more than five exponent bits returns an error.
Rate searches scale the component tables together.

The spatial gains and visual tables follow OpenJPH 0.33.0
([BSD notice](LICENSE-OpenJPH)). With `ojph_compress` on PATH, run
`DICOS_OPENJPH_INTEROP=1 cargo test -p pure_jpeg2k --features htj2k --test quantization_openjph --test quality_ycbcr`
to compare encoded quantization fields and decoded native planes in both directions.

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
different wavelet transforms. The decoder uses optional PLM and PLT indexes for preview recovery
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
Each coded plane can override the default coding style with
`options.set_component_coding(index, Some(style))`. Indices are zero-based
and range from 0 through 16,383. The first three share storage with
`options.component_coding`. Use `options.component_style(index)` to inspect
an override or pass `None` to the setter to restore the frame defaults.
Encoding rejects overrides for missing planes before writing any bytes.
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

Enable `htj2k-simd` (Rust 1.87+) for runtime AVX2 dispatch on x86-64.
With `default-features = false`, this enables HT decoding alone. Add
`encode` for writing. Cleanup passes with at most 30 magnitude planes
can use 32-bit sign-magnitude words. The decoder keeps refinement with
29 missing MSBs on the 64-bit path. Larger budgets and blocks that exceed
the smaller encoder buffer also use 64-bit routines.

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

For multilayer output readable by OpenJPEG 2.5.4, set
`ht_whole_block_layers = true` with HT-only coding. Each block arrives
in full in its first qualifying layer. With `preview_layers = vec![4, 1]`,
the first layer sends blocks with peak absolute quantized coefficient
at least 16 after Maxshift. The second adds blocks with peaks from 2 to
15 and the final layer adds the rest. This preserves weak coefficients
inside included blocks. A preview can be empty or identical to the final
image if all blocks fall on the same side of a threshold. Enable
`ht_single_layer_refinement` to combine cleanup and refinement inside each
included block's packet. The default still refines individual blocks across layers.

For a low-resolution preview that includes every component's lowest band,
call `options.set_ht_resolution_layers(&[2, 1])?` after configuring at least
two decompositions. This enables HT and whole-block delivery. The first layer
omits the two finest detail levels, the second adds one and the last completes
the image. Read the first layer with `max_layers = NonZeroU16::new(1)` and
`reduce = 2` for quarter-size output, or leave `reduce = 0` for a full-size
preview. OpenJPEG 2.5.4 reads all three layers with HT-only coding. This
changes how blocks are grouped and does not repair existing split streams.

For readers supporting mixed coding, the same thresholds apply to both HT
and Part 1 blocks with `HtBlockCoding::Mixed` or `Part1Components`. A whole
Part 1 block must fit the 164-pass packet limit (55 magnitude planes).
Mixed selection uses HT when the Part 1 candidate exceeds this limit.

For single-layer output, enable `ht_single_layer_refinement` with an empty
`preview_layers` to put cleanup and refinement in one packet. Its
[segment parser](https://github.com/uclouvain/openjpeg/blob/v2.5.4/src/lib/openjp2/t2.c#L1687)
rejects refinement resumed in a later packet. Limiting the first HT segment
to one pass in a local OpenJPEG build restored exact preview and final pixels.
Set both `DICOS_INTEROP=1` and `DICOS_HT_SPLIT_INTEROP=1` to test the split
with the `opj_decompress` on your path.
The isolated Rust verifier checks both packet layouts without changes
against `jpeg2000-decoder` 0.3.2. To check the preview alone it replaces
the second packet with an empty packet and adjusts the tile-part length.

The encoder supports reversible, scalar derived and scalar expounded quantization,
vertical causal coding, tiles, precincts, reduced resolution and all five
progression orders. RPCL without progression changes emits a tile-part length
table for all tiles. By default, inline packet headers split each tile by
resolution and packed headers use one tile-part per tile.

The decoder handles placeholder passes, multiple HT sets and refinement
segments split across layers ([T.814 Annex B](https://www.itu.int/rec/T-REC-T.814/en)).
Maxshift accepts up to 74 nominal magnitude planes when actual coefficient
magnitudes fit in 56 bits after shifting. Unused leading planes still count
toward the packet header budget.
The independent decoder `jpeg2000-decoder` 0.3.2 skips an extended UVLC
field in a 30-bit HT Maxshift test. It rejects the block even though
the native decoder reconstructs it exactly. Run the ignored
`parallel_measured_ht_maxshift` test in `tests/interop_wide` to check
a replacement decoder. The corresponding MQ test runs by default.
Mixed coding can use the MQ coder for wider magnitudes when the preview
schedule leaves enough passes in each packet.
If the cleanup buffer fills, single-layer and whole-block encodes first
retry with the low bit in a refinement segment. Split previews keep their
original schedule. For high-precision Maxshift, the encoder retries default 64 × 64 HT blocks
at 32 × 32 if the block coder runs out of buffer space. This can require
a copy of the source planes for single-tile images. Explicit rectangular
blocks retain their dimensions. The encoder can retry these blocks using
the smallest positive Maxshift that separates the background across all
tiles of the component and covers every magnitude preview cutoff.
Resolution previews impose no additional shift floor. Only rectangular components
that exhaust the buffer change shift. Large background magnitudes
can prevent a sufficient reduction. When a planar rate search permits lossy output, it can
try coarser quantization after an HT buffer fills. Exact targets still
propagate the capacity error. To avoid the retry and cap both dimensions
at 32 samples, call `options.limit_ht_block_sizes()` after configuring overrides.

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
Previous-frame prediction uses a sequence of pairwise additions above 256 frames,
with up to 27 stages for 16,384 planes. Explicit arrays can use wide component
indices within a 31 MiB coefficient budget and the transform work limit.

Both component encoders accept 1–38 bit samples. Reversible coding uses
integer coefficients. Scalar quantization uses floating-point spatial
coefficients and can lose low bits before quantization. Raw component
collections also accept custom wavelets and point transforms above 32 bits.
At 38 bits reversible coefficients must fit 37 magnitude planes.
On `CodecError::CoefficientOverflow`, a caller can retry smaller collections
when no coefficient array fixes the group size.

At 38 bits the reversible encoder can adjust synthesis offsets by one
sample independently for each tile and channel. This covers single frames,
the first frame of previous-frame prediction and the lowest band of
standard 5/3 component wavelets without spatial decomposition. The shift
leaves prediction differences and wavelet detail coefficients unchanged.
With both endpoints in one channel, spatial lifting can still produce
representable subbands. If the resulting coefficients overflow, try tiles
that separate the endpoints or reduce the number of decomposition levels.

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
coded precision as needed up to 38 bits, even for 16-bit and 32-bit output.
Reversible subband coefficients must fit 37 magnitude bits.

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
The `jp2_reference` test compares all nine JP2 RGB renders to independent
8-bit TIFFs using a pure Rust test decoder. It also checks three ICC
profiles and four XML boxes byte for byte. It compares the high eight bits
of files 6 and 7. Files 1, 4, 6 and 9 match exactly. The YCC and ICC cases
allow one code value of rounding error and check mean squared error.
The profile tests check per-plane peak and mean squared error against
[ITU-T T.803](https://www.itu.int/rec/T-REC-T.803-202402-I/en) Tables C.1, C.4 and C.6–C.8.
Class 0 checks include the prescribed resolution reductions, color
transforms, bit-depth shifts and upper-left crops. The same reference
checks run on the highest supplied bit budget for each of 23 HT and two
mixed coding sets when `htj2k` is enabled.
The 25 lower-budget HT, mixed and JPH streams also have empirical
peak and mean squared difference limits against the highest-budget decode
in each set. These regression checks do not establish ISO conformance.
For ten lower-budget streams, `ht_budget_stats` also checks 24
planes against the peak errors and mean squared errors recorded in the
insert's `stats.txt` files. Five raw HT streams at budget 11 still differ
from the recorded statistics (profile 0 files 4, 5 and 6, profile 1 files
2 and 3). For example, profile 0 file 6 component 0 has peak error 2228
versus 2198 in the insert. The `ht_rounding` test checks all 18 planes
against the original Part 1 streams at full budget and records empirical
error bounds at budget 11. Eleven irreversible planes differ from the
published statistics. The cause remains unresolved.
For those five streams, `ht_budget_reference` checks all 18 planes
against the class 1 PGX images using two-sided peak and RMS bounds
derived from full-budget limits and published budget-11 statistics.
These indirect checks cannot establish exact agreement with Kakadu.
With OpenJPEG 2.5.4 on PATH, add
`--test ht_budget_peer` to the first command below for exact comparisons
on nine full streams and two component or layer selections. OpenJPEG
rejected full decoding of all 15 lower-budget raw streams. It decoded
component 1 of `p0_05` at budget 11 for reductions 2 and 3 with layer
limits 1 through 4. All eight previews were constant gray (128), so
these comparisons exercise selection and level shifting only. The separate `interop_wide`
verifier can retry all JPH budgets with `DICOS_JPH_ALL_BUDGETS=1` when
updating its decoder. Version 0.3.2 rejects ten lower-budget JPH files
and the highest budgets of files 6 and 7.
The Part 2 tests compare each reconstructed component with its PGX reference.
The JPX tests compare both images in `multi_img.jpx`, the first layer of
`reboxing.jpx` and all three planes of `float.jpx` against the supplied TIFFs.
The second reboxed layer has no separate reference TIFF. Its rendered gray
values are compared to its native samples. With OpenJPEG installed,
the additional command below checks all ten lower-budget JPH files
against independently decoded native samples and verifies the second
reboxed layer using the eight fragment ranges in the ISO description.
The dataset test wraps the ISO grayscale and RGB streams in synthetic DICOM
files and reads the last frame after fragmentation.

```sh
JPEG2000_CONFORMANCE="$PWD/target/fixtures/iso15444-4/files" \
  cargo test --locked --release -p pure_jpeg2k --all-features --test profiles --test jph --test jp2_reference --test jpip --test packed_index_iso --test ht_budget_stats --test ht_budget_reference --test ht_rounding --test partial_jph --test jpx --test nlt --test mct -- --ignored --skip lower_budget_jph_native_planes
JPEG2000_CONFORMANCE="$PWD/target/fixtures/iso15444-4/files" \
  cargo test --locked --release -p pure_jpeg2k --all-features --test jph --test jpx_openjpeg -- --ignored lower_budget_jph_native_planes iso_reboxed_gray
JPEG2000_CONFORMANCE="$PWD/target/fixtures/iso15444-4/files" \
  cargo test --locked --release -p dicos --features jpeg2k,htj2k,icc --test jpeg2k_mc --test htj2k --test file_meta --test jpip -- --ignored
```

## Transfer Syntax

DICOM uses `1.2.840.10008.1.2.4.90` for lossless and `1.2.840.10008.1.2.4.91` for general JPEG 2000.

## Usage

Add the package under the plain import name:

```toml
[dependencies]
jpeg2k = { package = "pure_jpeg2k", version = "4.0" }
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

To skip more detail packets than the output reduction requires, set
`skip_read_resolutions` separately. For example, these settings match
OpenJPH's `-skip_res 3,1` and reconstruct a half-size preview from the
one-eighth-resolution data.

```rust
let mut options = jpeg2k::DecodeOptions::default();
options.skip_read_resolutions = Some(3);
options.reduce = 1;
```

Skipped detail coefficients are zero during inverse wavelet synthesis.
The read skip defaults to `reduce` and must be at least that large.
Both values must fit every tile component's decomposition depth.
Complete-stream APIs still validate packet framing. Partial, JPP and JPT
decoders can omit unneeded data under their usual ordering rules.
`decode_indices` requires all detail bands to preserve discrete palette labels.

### Progressive quality layers

For resolution previews in Part 1 or HTJ2K, call
`options.set_resolution_layers(&[2, 1])?` after setting at least two
decompositions. This leaves the coding mode unchanged. The first layer
omits the finest two levels of detail, the second omits one and the last
includes every level. Each component contributes its lowest band from
the first layer, even when its decomposition depth is smaller than the
requested reduction. Each block arrives in one packet. Use an empty slice
to clear the resolution schedule before setting magnitude thresholds.

For magnitude previews, set `preview_layers` to the number of low magnitude bit planes to withhold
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

For independent reversible components, the nominal shift is the precision plus
three with decomposition or plus one without it, capped at 37.
The reversible color transform adds one guard bit when space permits. For scalar coding it is the largest subband exponent plus one.
A preview that omits exactly that many low planes includes all selected
coefficients. Neighbouring pixels may also gain detail. The final reversible
layer retains all source pixels. With 9/7, reconstruction rounding in
selected coefficients can differ from a stream encoded without Maxshift.

Maxshift allows preview cutoffs up to 73. A packet contribution can carry
at most 164 passes. For MQ coding this permits 55 magnitude planes in the
first populated layer and 54 in each subsequent layer. If the nominal shift
could exceed a packet or block coding limit, the encoder measures selected
coefficients across all tiles in an extra transform and quantization pass.
It retains the input planes for this pass and reduces the shift only as
needed. If the background reaches the reduced threshold, encoding fails.
Adding an intermediate preview can split the passes across packets and
permit a larger shift. The RGN marker records the actual shift.
For [OpenJPEG 2.5.4 interoperability](https://github.com/uclouvain/openjpeg/blob/8314119b067c0fc77834731168daaebd379fdb12/src/lib/openjp2/t1.c#L2026-L2035),
keep the shifted magnitude width below 31 bits and leave selective bypass
off. OpenJPEG 2.5.4 omits the ROI shift from its
[bypass threshold](https://github.com/uclouvain/openjpeg/blob/v2.5.4/src/lib/openjp2/t1.c#L2103).
Including the shift in a local build restored exact agreement on all three
test layers. Set `DICOS_MAXSHIFT_BYPASS_DECODER` to the corrected executable
to repeat the comparison. The Rust codec uses the pass ordering in
[T.800 Table D.9](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.800-201906-S%21%21PDF-E&lang=f&type=items#page=114).

### Target byte size

`rate::encode` and `rate::encode_rgb` first try the supplied settings.
If the complete stream exceeds the budget, they search scalar quantization
steps and return the finest tested fit with its actual quantizer. The
fallback is lossy. Encoded sizes can vary nonmonotonically, so this is
a ceiling on successful output, without an optimality guarantee.

When component overrides are present, byte, ratio and PSNR searches
multiply every original step by the same factor, with rounding and
clipping to the JPEG 2000 step range. To reproduce an encoding, restore
both `result.quantization` and `result.component_quantization` on the
original options, plus `result.preview_layers` for layered searches.
An exact final layer clears the lossy overrides and uses reversible coding.

For `PlanarImage<u64>`, use `rate::encode_planar`, `encode_planar_ratio`,
`encode_planar_ratios`, `encode_planar_layer_bytes` or `encode_planar_psnr` in the same module.
Append `_parallel` to any of those names and pass a nonzero thread count
as the last argument to process tiles concurrently. For example,
`rate::encode_planar_ratios_parallel(&image, &options, &[8.0, 1.0], 4)`
uses up to four threads for each candidate. The search still evaluates
candidates in order. PSNR measurement also decodes tiles concurrently.
These use the native component grids and signedness of `encode_planar64`.
Ratio budgets sum the sample count times precision for each component,
excluding storage padding. PSNR weights each stored sample equally after
normalizing its error by its own component's range. The widest component
sets the search precision. If the initial reversible encoding exceeds
37 magnitude planes, byte budgets, lossy ratio schedules and positive
final PSNR targets can continue with scalar quantization. A final ratio
of one in a layer list or a final PSNR target of zero requires exact
reconstruction and propagates `CoefficientOverflow`. The generic
`rate::select` callback still propagates every encoding error.

For a compression ratio, `rate::encode_ratio` and `rate::encode_rgb_ratio`
use the nominal sample precision to calculate a byte ceiling for the
whole codestream, including headers. A ratio of 4.0 requests at most
one quarter of the uncompressed size.

For automatic layer selection, leave `preview_layers` empty. To fix the
resolution of each preview, use `set_resolution_layers` and supply
one target per preview plus one for the final layer. For example,
`set_resolution_layers(&[3, 1])` with byte ceilings `&[900, 3100, 5000]`
keeps the first preview at one eighth of each dimension and the second at
half resolution. The search adjusts quantization while keeping these
reductions fixed. PSNR targets apply to full-size reconstructions of each
layer. A target can be unreachable with the selected reductions.

For multiple layers, pass strictly decreasing ratios to
`rate::encode_ratios` or `rate::encode_rgb_ratios`. As with OpenJPEG's `-r`, a final 1 in this
list requests lossless encoding without a size limit. For example,
`&[8.0, 4.0, 1.0]` caps the first preview at one eighth of the source
size and both previews together at one quarter, then restores every sample.
The singular `encode_ratio` API always applies its byte ceiling, even at 1.

For explicit cumulative byte ceilings, use `rate::encode_layer_bytes`,
`rate::encode_rgb_layer_bytes` or `rate::encode_planar_layer_bytes`.
Pass increasing positive limits. An optional
final zero requests an uncapped lossless layer. For example, `&[1500, 3000, 0]`
budgets 1500 bytes for the first layer and 3000 for the first two together.
A positive final ceiling applies even if it exceeds the raw sample size.

`LayerResult::layer_bytes` includes all structural overhead up front,
including packed packet headers, plus the packet bytes through each layer.
These are cumulative costs. They need not correspond to contiguous prefixes
of the file. The final count equals the size of the complete codestream.
The search checks all ceilings after every adjustment. Whole bit-plane
truncation can leave unused space or produce identical previews.

For quality targets, pass increasing PSNR values in dB to
`rate::encode_psnr` or `rate::encode_rgb_psnr`.
For example, `&[24.0, 36.0, 0.0]` requests two previews and an exact final
layer. A positive last target allows lossy encoding. The search measures
the decoded samples against the input, using the full declared range
as the peak and averaging squared error across all channels. The returned
`QualityResult` includes measured PSNR for every layer, the quantization
and the preview settings. Exact layers report positive infinity.

Above 31 bits with shared quantization, if no tested quantizer meets a positive final target, the
search tries seven additional mantissas at the maximum exponent. This can
recover exact samples when a coarser quantizer aligns with the input.

The search performs repeated encodes and decodes. It tests a global
scale and whole bit-plane truncations, so it can overshoot a target
or fail to find a suitable schedule. Other decoders can round irreversible
transforms differently.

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
`2^(P - exponent) × (1 + mantissa/2048)`. Exponents range from 0 to 31
at all sample precisions. Mantissas
range from 0 to 2047. A single expounded step applies to all
bands. A full table has `1 + 3 × levels` entries for the largest configured
depth, starting with LL and continuing with HL, LH, HH at each resolution
from coarsest to finest. Shallower components use a prefix of the table.
`Quantization::ScalarDerived(step)` writes only the LL step and derives
all detail steps from it according to T.800 Annex E.

`Jpeg2kOptions::guard_bits` defaults to automatic headroom for high
precision and reversible color transforms. Set it to `Some(0)` through
`Some(7)` to request an exact guard count in QCD and QCC. A band with
exponent E and G guard bits can hold up to E + G − 1 magnitude planes.
Encoding fails if the actual coefficients exceed that budget.
`read_header` reports the main default. Use
`TileDecoder64::guard_bits(tile, component)` for the effective count.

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
and reversible color transforms. The separate [wide verifier](tests/interop_wide/wide.rs)
decodes the encoder's output with `jpeg2000-decoder` 0.3.2 and compares it
with the input samples. It covers tiled signed and unsigned grayscale and
unsigned reversible RGB at 32–38 bits without spatial decomposition. At
38 bits the grayscale tests start one code above the minimum. With one
5/3 level, signed and unsigned grayscale endpoint tests cover 32–36 bits.
The reference decoder rejects the higher HH subband ranges at 37–38 bits.
For these depths the verifier changes only the SIZ component description
to signed 36-bit and compares the reconstructed coefficients after inverse
5/3, before clipping and level shift. The compressed packets remain intact.
The ignored `native_high_precision_endpoints` test retains the original
headers. It passed locally with a copy of 0.3.2 whose
`inverse_quantize_plane` allowed reversible dynamic ranges through 40 bits.
The published decoder still rejects those streams.

The same verifier exercises HT refinement, custom spatial 5/3 and 9/7
kernels, sign-magnitude point transforms, Maxshift and JPX composition.
The published verifier rejects Annex J COD selectors 2 and 4. The
`annex_j` tests remove component metadata from a copy to compare decoded
HT coefficients against independent wavelet, prediction and Haar calculations.
A second check clears the selector while retaining the transform graph for
reversible wavelet, dependency and matrix synthesis. For unsigned wavelets
the verifier rejects offset references, so the test checks the encoded array
and applies the offset after synthesis. These checks preserve packet bytes
but do not establish interoperability with unmodified headers.

With `JPEG2000_CONFORMANCE` set to the ISO files directory, run the
`budgets` and `iso` tests with `-- --ignored` for the fixture comparisons.
Thirteen supported HT inputs match exactly. For JPH files 9 and 10 the
comparison uses native codestreams to avoid palette expansion and a
five-channel header the independent decoder rejects.

Run with Rust 1.88 or newer from the repository root.

```sh
cargo test --locked --manifest-path crates/jpeg2k/tests/interop_wide/Cargo.toml
```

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

Set `progression_changes` to specify the default packet sequence. Each `ProgressionChange`
selects a range of resolutions and components, with exclusive upper bounds.
Set `layer_end` to the exclusive layer bound, at most `preview_layers.len() + 1`. Volumes may overlap, and
each packet is emitted on its first visit. The encoder rejects incomplete
coverage before writing to the caller.

Use `tile_progression_changes.insert(tile, volumes)` to replace that sequence
for one zero-based raster tile. The list must be nonempty and cover every
packet of that tile. Tiles without an override use `progression_changes`
or, when that list is empty, the order in `progression`. Without overrides
the writer emits one main-header POC for the default list. With overrides
it writes each nonempty list in the first tile-part of the corresponding
tile. This avoids combining main and tile POC markers, which caused
OpenJPEG to misread the overridden tile in the interoperability test.

`packet_headers` defaults to `PacketHeaders::Inline`. Use `PacketHeaders::Main`
to store headers in the main header (PPM) or `PacketHeaders::TilePart` for
each tile-part (PPT). SOP stays with the packet body. EPH follows the header
in all three modes. Packed segments are limited to 256 per header, with up
to 65,532 payload bytes each. Encoding fails if a packet header cannot fit
in a segment.

Set `Jpeg2kOptions::tile_parts` to `TileParts::Layer`, `Resolution`,
`Component` or `Position` to group packets as in OpenJPEG's `-TP L`,
`-TP R`, `-TP C` or `-TP P`.
Each change in the progression prefix through that dimension starts a
new part. For example, splitting LRCP by resolution creates one part per
layer and resolution pair. Splitting PCRL by position groups all components,
resolutions and layers at each reference-grid position. RPCL groups positions
within each resolution and CPRL within each component. In LRCP and RLCP,
position comes last, so each packet occupies its own part. Explicit splits also start a new part for each
nonempty progression volume. The encoder rejects more than 255 parts per
tile. `Single` keeps a tile together and `Auto` retains the defaults.
Each part gets its own PPM record or independently numbered PPT segments
when using packed headers.

Set `Jpeg2kOptions::plt` to include a packet length table in each tile-part.
Lengths count the bytes after SOD, so a packet with a packed header and
no body or SOP has length zero. Each tile-part starts a fresh sequence of
PLT segments. The encoder rejects tables requiring more than 256 segments.

Set `Jpeg2kOptions::plm` instead of `plt` to put packet lengths in the
main header. PLM stores one byte count per tile-part in codestream order.
With `TileParts::Auto`, the writer starts a new tile-part before the next
packet would exceed 255 bytes of encoded lengths. Inline HT RPCL retains
its resolution boundaries. Explicit grouping modes reject oversized records.
Use PLT to keep a larger table in one tile-part. Both options default to false. Preview recovery ignores conflicting
tables and incomplete PLM records.

Set `Jpeg2kOptions::tlm` to record tile indices and tile-part lengths in
the main header, including the bytes occupied by PLT and PPT. This lets a
reader recover the tile-part order for multi-tile PPM. HT RPCL streams
without progression changes already include TLM by default.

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

When only individual ranges are available, use
`codestream_with_ranges(index, max_bytes, read)`. The callback receives
the untrusted URL, a 64-bit offset and a buffer to fill exactly. It runs
only for unbound external ranges after the reader checks the full table,
known bounds and byte budget.

Use the same callback with `layer_info_with_ranges` for header-only
inspection and with `decode_layer_rgba_with_ranges`,
`decode_layer_rgba_f32_with_ranges` or `decode_layer_float32_with_ranges`
for individual layers. Each layer call shares one byte budget across
referenced headers and all sources, including separate opacity streams.
Each fragment table is checked before reading its ranges. Earlier reads
can succeed before a later table exceeds the remaining budget.
For playback, call `with_ranges(read)` on the animation returned by
`animation`, `animation_f32`, `presentation` or `presentation_f32`.
The iterator retains the current background and uses a fresh byte budget
for each layer. It stops after returning the first read or rendering error.

For example, supply a caller-approved seekable resource:

```rust
use jpeg2k::JpxFile;
use std::io::{self, Read, Seek, SeekFrom};

fn read_stream(index: &[u8], pixels: &mut (impl Read + Seek))
    -> Result<Vec<u8>, jpeg2k::error::CodecError>
{
    let file = JpxFile::parse(index)?;
    let stream = file.codestream_with_ranges(0, 64 << 20, |url, offset, dst| {
        if url != "pixels.bin" {
            return Err(io::ErrorKind::NotFound.into());
        }
        pixels.seek(SeekFrom::Start(offset))?;
        pixels.read_exact(dst)
    })?;
    Ok(stream.into_owned())
}
```

- `decode_layer_rgba(index, max_bytes, options)` renders a single independently
  mapped layer, including cross-references to image, color and channel
  definitions. The byte limit includes all selected streams and referenced
  header payloads.
- `decode_layer_float32(index, max_bytes, options)` returns fixed-point, binary
  floating-point or shared-exponent planes as f32 values. Mantissas use the exponent
  associated with their color or the entire image. These layers use the common
  grid and omit exponent planes from the output. Other direct channels retain
  native sampling. Mapped or registered layers use the common grid after
  component selection and palette lookup. All planes retain the original
  precision field. For a single layer use `decode_float32(max_bytes, options)`.
- `decode_layer_rgba_f32(index, max_bytes, options)` returns straight RGBA.
  Fixed- and floating-point gray and sRGB may extend outside 0–1. Alpha must be finite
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
order. Layers default to gray, gray-alpha, RGB or RGBA. Set `alpha_codestream`
to supply opacity in a separate stream on the same grid.
For transparency without an alpha channel, set `chroma_key` to one native
value per color channel. Use signed integers for signed planes and raw
bit patterns for floating-point planes. Only exact matches become transparent.
Use lossless coding for keyed samples.

For color layers, set one of the following fields on `JpxLayer`.
The writer preserves the compressed samples and labels their color space.

| Field | Plane order | T.801 color enumeration |
| --- | --- | --- |
| `sycc` | Y, Cb, Cr | 18 |
| `eycc` | Extended Y, Cb, Cr | 24 |
| `cmyk` | Cyan, magenta, yellow, black | 12 |
| `cielab` | L*, a*, b* | 14 |

All four accept an optional final opacity channel. For CMYK, the fourth
channel always carries black ink. A CMYK transparency key includes all four
ink values. The writer signals reader requirements 55 for CMYK and 71 for
e-sYCC. For CIELab, use `layer.cielab = Some(JpxLab::Default)`
for implicit D50 or `Some(JpxLab::Custom { ranges, offsets, illuminant })`
for explicit parameters. The corresponding reader requirements are 56
and 57. These extended color spaces require JPX output.

CIELab accepts integer, fixed-point, binary floating-point and separate
exponent layouts. For the latter three, the nominal maximum is 1.0.
With default parameters the neutral a* and b* samples are 0.5 and 0.375
for unsigned channels and zero for signed channels. For example, the
unsigned triple `[0.5, 0.625, 0.25]` represents L* = 50, a* = 21.25,
b* = −25. Explicit offsets are scaled by the stored precision according
to [T.801 equation M-18](https://www.itu.int/rec/T-REC-T.801).
Use `decode_layer_rgba_f32` for sRGB output in 0–1. It removes
premultiplication before color conversion. Use `decode_layer_float32`
to retain native channel values, including nonfinite samples that cannot
be rendered as CIELab.


Set `JpxLayer::orientation` to rotate or reflect a cropped layer before scaling.
For example, `JpxOrientation::Rotate90` turns a 3 × 2 crop clockwise into
a 2 × 3 draw unless you specify a destination size.
Use `JpxLayer::reuse(index)` to draw the original layer from an earlier
zero-based draw with a new crop, position or duration. To draw it again,
reference the latest draw in the chain. The writer copies compressed bytes
unchanged. It validates the
headers and composition before writing and leaves entropy validation to the
decoder. HT streams are signaled with JPX reader requirement 86.
For layers or animations mixing classic and HT streams, enable `htj2k`
and use `JpxFile::parse(bytes)?.with_automatic_block_coding()`. Otherwise
each stream must match `DecodeOptions::high_throughput`.

The writer supplies a default JP2 header before the individual streams'
and layers' headers, followed by the Composition box. It uses T.801
(2023) Tables M.38 and M.40 for timing, crop and rotation. For readers
such as `jpeg2000-decoder` 0.3.2 that expect the older LIFE flag,
`encode_jpx_legacy_timing` accepts the same arguments and rejects rotation
and reflection. Both modes omit unused timing and crop fields. The parser
also accepts earlier crate layouts when identifiable by the instruction
flags and record lengths. Ambiguous records use the current layout.

The independent composition tests verify the emitted LIFE and ROT fields
and compare all eight orientations with explicitly reordered RGB and alpha
crops rendered by the other decoder. The timing test verifies that only
the LIFE flag differs between the two files before comparing frame times
and pixels. The peer cannot directly render the current LIFE or ROT flags.

Use `JpxLayer::registered((2, 2), &sources)` for half-pixel placement.
Each `JpxSource` supplies a codestream, step and offset in grid units.
The layer uses the overlap of the sources and concatenates channels in order.
To move codestreams out of an encoded file, pass the result of `encode_jpx`
to `externalize_jpx` with a list of fragment ranges for each stream.
Use `externalize_jpx_selected` with `None` to leave a stream unchanged.
Repeated calls preserve existing fragment tables and URL indices, including
streams in nested groups. File-relative ranges must lie inside Media Data
boxes. The writer adjusts their offsets when those boxes move.
Header and metadata cross-references can point into retained box contents.
The writer updates local offsets and keeps external resource indices intact.
References into discarded regions or other cross-references are rejected.
A referenced color group can span fragments, including split child headers.
The caller stores the corresponding bytes. The writer checks ranges and
lengths without opening the referenced resources.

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
For other binary layouts, set `binary_fraction_bits` to the stored fraction
widths in channel order, including alpha. For example, use `Some(&[7])`
for a 16-bit grayscale bfloat16 plane. Each channel needs one sign bit,
at least two exponent bits and at least one fraction bit, up to 38 bits total.
Set `shared_exponent = true` for grayscale, RGB or CIELab mantissas followed by
one common exponent plane. Set `per_color_exponents = true` instead for
one exponent per color. Supply gray then its exponent, or three colors then
their three exponents in the same order. Channels can come from a single
codestream or up to six registered streams. Both layouts reconstruct
`mantissa * 2^(exponent - 136)` and exclude opacity and chroma keys.
The sample budget includes the exponent planes, even though
`decode_layer_float32` returns only the reconstructed color planes.
For fixed-point layers, supply one fractional bit count per channel,
including alpha. For example, `layer.fixed_point = Some(&[13, 15])` divides
the stored grayscale words by 8192 and opacity words by 32768. Signed
and unsigned channels through 38 bits are supported within the codestream
coefficient limits. Keys use stored integers. The renderer tests keys and
alpha bounds before conversion to f32, which can round wide samples.
Use `animation_f32` or `presentation_f32` to composite integer, fixed-point
and floating-point layers without clipping extended-range colors.

`file.animation(max_bytes, max_instructions, options)?` returns `None` when
there is no primary Composition box. Otherwise the iterator executes one
pass over the top-level instructions in [T.801 §M.5.3](https://www.itu.int/rec/T-REC-T.801).
Use `dimensions()` for the canvas size and `repetitions()` for the number of
additional plays (`None` means loop indefinitely). Start a fresh iterator
for each play. Each `JpxFrame` contains straight RGBA pixels scaled to
0–65535 and a duration. A missing duration requests a pause for user input.

For header-only inspection, `file.layer_info(index, max_bytes)?` gives
the full layer dimensions and each source's codestream index, image
dimensions, grid, step and offset. The source images may be external.
Call `animation.into_timeline()` to inspect the remaining display updates
without reading compressed samples. Each update reports its start,
duration, persistence and ordered draws, including resolved layer reuse,
crop, orientation and destination geometry. Coordinates remain at full
resolution. The instruction limit still applies. Inspecting a timeline
does not validate sample data or check crop bounds against layer images.

To render a particular frame, use `animation.nth_frame(n)?`. The index
is zero-based relative to the next frame. Earlier frames are rendered
to reconstruct the background, and any errors in them are returned.
The iterator resumes after the selected frame. Both methods also work
on floating-point animations and supplementary presentations.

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

### JP2 and JPH metadata

Set `Jpeg2kOptions::jp2_metadata` to write ordered top-level XML and UUID
boxes before the codestream. For a UUID box, pass the 16-byte identifier
separately from the payload. The encoder preserves repeated boxes and
ignores this option for raw codestreams.

```rust
use jpeg2k::{Jp2Metadata, Jpeg2kOptions};

let mut options = Jpeg2kOptions::default();
options.jp2_metadata.push(Jp2Metadata::Xml(b"<image/>".to_vec()));
options.jp2_metadata.push(Jp2Metadata::Uuid([7; 16], vec![1, 2, 3]));
```

Use `visit_jp2_metadata(&bytes, |item| { /* inspect item */ })?` to borrow
the payloads in file order without decoding pixels. The reader checks box
framing and UUID lengths. XML, XMP and other application payloads are
opaque. Nested boxes are outside this API.

Use `jp2_icc_profile(&bytes)?` to borrow the raw profile from the first
color specification without decoding samples or validating the profile.
An absent or non-ICC specification yields `None`. Raw codestreams are
rejected because they have no container header.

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
The reader also accepts OpenJPEG's extended enumerated color spaces CMYK
(12) and e-YCC (24). Subsampled components use the same reference-grid
replication as RGB. Mixed-depth e-YCC scales unsigned luma to the full
output range and shifts centered components to preserve neutral chroma.
OpenJPEG comparisons cover equal-depth, equal-grid inputs. Mixed depths
and unequal grids have separate internal tests. CMYK converts to 8-bit RGB, including
when the output words are wider. A fifth channel supplies optional opacity.
JPX chroma keys compare all four ink samples before conversion. Use
`decode_planar` to preserve ink values. To write these extended enumerations
use [JPX layers](#jpx-composition-and-animation).

Integer CIELab (14) renders to sRGB at the widest color precision. Omitted
parameters use D50, ranges of 100, 170 and 200, and offsets based on each
channel's precision and signedness. Explicit parameters accept D50, D65,
D75, standard illuminants A and C, F2, F7 and F11, or a `CT` daylight
temperature from 4000 to 25000 K. For example, `*b"\0D65"` selects D65.
The renderer adapts the source white to D50 using the Bradford transform.
OpenJPEG with Little CMS verifies the default and explicit D50 examples
after rounding its 16-bit output to the original 8-bit precision.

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
definitions, two planes imply gray and alpha, four imply RGBA except for CMYK, and images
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

### OpenJPEG quantization compatibility

For files with mismatched Part 1 transform and quantization markers,
`DecodeOptions::openjpeg_quantization = true` selects OpenJPEG's decoding
behavior. The built-in integer 5/3 path ignores scalar mantissas and
the floating 9/7 path treats exponent-only steps as having zero mantissa.
This compatibility option defaults to false and never relaxes checks for
custom kernels or when `require_reversible` is set. It does not change the
encoder or imply that such files conform to a particular profile.
