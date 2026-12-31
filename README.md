# dicos.rs

> **[▶ Try Roxel in your browser](https://jpfielding.github.io/dicos.rs/)**: the
> GPU volume viewer compiled to WebAssembly. It opens a sample CT scan with a
> threat report, or you can load your own `.dcs` files. Needs WebGPU (a recent
> desktop Chrome, Edge, or Safari).

[![Roxel inspection workspace](docs/images/roxel-workspace.png)](https://jpfielding.github.io/dicos.rs/)

A pure-Rust library and toolkit for working with **DICOS** (Digital Imaging and
Communication in Security) files. DICOS is the NEMA IIC 1 standard used by
security screening equipment (CT scanners, X-ray systems) to encode volumetric
and projection image data. It is closely related to DICOM but tailored for
aviation and checkpoint security workflows.

The library targets NEMA IIC 1 v04-2023 compatibility and v05-2026 support.
The public [DICOM PS3.6 dictionary](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html)
and [UID registry](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_A.html)
list 88 DICOS elements and seven DICOS storage classes.
`Dataset::validate_dicos_attributes()` checks the representations and value
counts of the 86 group 4010 elements and both DICOS group 0008 extensions,
including nested sequence items. See [coded entries](crates/dicos/README.md#coded-entries)
for the shared DICOM code sequence API.
`Dataset::validate_standard_attributes()` extends those checks to all
registered public fields. Checked DICOS file reads and writes include it.
`Dataset::validate_dicos_identity()` checks storage and instance identifiers.
Use [checked file I/O](crates/dicos/README.md#checked-file-io) to verify Part 10
metadata and frame layout alongside these checks. The existing `parse` and
`write` APIs remain permissive for older files.
Edition-specific requirements for individual objects remain unverified. See the
[migration guide](MIGRATION.md#group-4010-dictionary-corrections) for changes
to historical tag addresses.

The workspace includes

- A core parsing library for reading DICOS datasets and pixel data.
- Four standalone lossless compression codecs (no DICOS dependency).
- A CLI tool (`dicosctl`) for inspecting files from the terminal.
- A GPU-accelerated volume viewer (`roxel`) with 3D ray-casting and 2D slice
  display.

Ported from [dicos.go](../dicos.go). Pure Rust -- no C dependencies.

## Adoption

These badges read current crates.io data, subject to badge caching.

| Package | Total downloads | Last 90 days | Dependent crates | On GitHub |
|---------|-----------------|--------------|------------------|-----------|
| **pure_jpeg2k** | [![pure_jpeg2k total downloads](https://img.shields.io/crates/d/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k) | [![pure_jpeg2k recent downloads](https://img.shields.io/crates/dr/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k) | [![pure_jpeg2k dependent crates](https://img.shields.io/crates/dependents/pure_jpeg2k)](https://crates.io/crates/pure_jpeg2k/reverse_dependencies) | [repositories](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTAx) |
| **pure_jpegli** | [![pure_jpegli total downloads](https://img.shields.io/crates/d/pure_jpegli)](https://crates.io/crates/pure_jpegli) | [![pure_jpegli recent downloads](https://img.shields.io/crates/dr/pure_jpegli)](https://crates.io/crates/pure_jpegli) | [![pure_jpegli dependent crates](https://img.shields.io/crates/dependents/pure_jpegli)](https://crates.io/crates/pure_jpegli/reverse_dependencies) | [repositories](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTAw) |
| **pure_jpegls** | [![pure_jpegls total downloads](https://img.shields.io/crates/d/pure_jpegls)](https://crates.io/crates/pure_jpegls) | [![pure_jpegls recent downloads](https://img.shields.io/crates/dr/pure_jpegls)](https://crates.io/crates/pure_jpegls) | [![pure_jpegls dependent crates](https://img.shields.io/crates/dependents/pure_jpegls)](https://crates.io/crates/pure_jpegls/reverse_dependencies) | [repositories](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4ODk2) |
| **pure_jpegrle** | [![pure_jpegrle total downloads](https://img.shields.io/crates/d/pure_jpegrle)](https://crates.io/crates/pure_jpegrle) | [![pure_jpegrle recent downloads](https://img.shields.io/crates/dr/pure_jpegrle)](https://crates.io/crates/pure_jpegrle) | [![pure_jpegrle dependent crates](https://img.shields.io/crates/dependents/pure_jpegrle)](https://crates.io/crates/pure_jpegrle/reverse_dependencies) | [repositories](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4ODky) |
| **dicos** | [![dicos total downloads](https://img.shields.io/crates/d/dicos)](https://crates.io/crates/dicos) | [![dicos recent downloads](https://img.shields.io/crates/dr/dicos)](https://crates.io/crates/dicos) | [![dicos dependent crates](https://img.shields.io/crates/dependents/dicos)](https://crates.io/crates/dicos/reverse_dependencies) | [repositories](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTA1) |

Downloads include CI runs and mirrors, so they do not count users.
Dependent crates for each codec include `dicos` itself. GitHub lists only the
public repositories that its dependency graph detects.

## Project Components

### dicos -- Core Library

The `dicos` crate parses DICOS/DICOM binary files into an in-memory `Dataset`
of typed elements. It handles explicit and implicit VR transfer syntaxes,
encapsulated pixel data, and multi-frame volumes. Use `write_implicit_vr` for
native Implicit VR Little Endian files. The default `write` API continues to
normalize implicit input to explicit VR. Use `write_fragmented` to bound
the size of JPEG-family fragments without recompressing the image.
For raw datasets without Part 10 headers, [parse and write with a known
transfer syntax](crates/dicos/README.md#raw-datasets).
Use [image geometry](crates/dicos/README.md#image-geometry) to read and
write classic image planes and enhanced frame geometry, or map pixel
indices to patient or volume coordinates in millimeters.
Codec crates are wired in through optional feature flags so downstream consumers only pay for what they
use.

### Compression Codecs

Pure Rust implementations of the lossless image compression formats used by
DICOS and DICOM. Each codec is a standalone crate with **zero dependency on
`dicos`**, so they can be used independently in any imaging pipeline.

The table below lists the supported profiles and reference implementations.
Each codec README describes its limits. The optional `color-jpeg` feature
also supplies 8-bit JPEG Baseline through the same `oxiarc-jpeg` backend as JPEG Extended,
with grayscale, full-resolution RGB and YBR_FULL_422 output.
The optional [`jpeg-xl` feature](crates/dicos/README.md#jpeg-xl)
adds JPEG XL decoding, lossless and bounded-error encoding, and JPEG bitstream recovery.
`JpegXlModularOptions::encode_resampled` accepts pre-downsampled stills.
For a 49 × 35 canvas at 4×, supply 13 × 9 color planes. The decoder restores the canvas size.
The optional [`htj2k` feature](crates/dicos/README.md#high-throughput-jpeg-2000)
adds JPEG 2000 Part 15 through the pure Rust `htj2k` crate and the
workspace JPEG 2000 packet decoder.
Roxel selects `all-decoders` (Rust 1.88+) for all eight image readers and ICC.
It omits optional pixel encoders and legacy JPEG-LS and JPEG 2000 readers.
Select individual readers such as `color-jpeg-decode` or `jpeg-extended-decode`
for smaller builds. Cargo combines features across dependencies.
For x86-64 builds, `htj2k-decode-simd` (Rust 1.87+) enables runtime AVX2
dispatch for eligible HTJ2K cleanup passes. Use `htj2k-simd` for encoding
and decoding. Both features retain scalar fallbacks for other CPUs and
wide coefficients.
The `jpeg-extended` feature uses `oxiarc-jpeg` for 8- and 12-bit JPEG Extended
with monochrome and standalone color encoding and decoding. DICOM Extended
output is monochrome. The same feature supports fourteen retired JPEG syntaxes
for [legacy interchange](crates/dicos/README.md#retired-jpeg-processes),
including arithmetic lossless, progressive, hierarchical DCT and hierarchical predictive
coding. The workspace minimum is Rust 1.85.
Use `jpeg-xl-decode` for JPEG XL reading and JPEG reconstruction without the Modular image writer.
The `jpeg-xl-decode`, `jpeg-xl`, `all-codecs` and `cli` features require Rust 1.88 or later.
On native targets, add `threads` to opt into Rayon in enabled JPEG and
JPEG XL backends. Leave it off in browser builds. Neither `threads` nor
`htj2k-simd` is selected by `all-codecs`.
Add `jpeg-xl-reference-decode` for independent RGBA decoding via the JPEG XL
project's pure Rust `jxl` crate (Rust 1.89 or later). The existing
`jpeg-xl-reference` feature also enables the Modular writer.
Add `jpeg-xl-encode` explicitly for perceptual VarDCT encoding and reversible
JPEG Baseline transcoding. This extension uses pure Rust `jixel` and
requires Rust 1.94 or later.

| Package | Imported as | Standard | Algorithm |
|---------|-------------|----------|-----------|
| **pure_jpeg2k** | `jpeg2k` | ITU-T T.800 | Wavelet (5/3 and 9/7 DWT + EBCOT + MQ) |
| **pure_jpegli** | `jpegli` | ITU-T T.81 Annex H | DPCM (Process 14, predictors 1–7) |
| **pure_jpegls** | `jpegls` | ITU-T T.87 and T.870 | LOCO-I and arithmetic coding, lossless and near-lossless |
| **pure_jpegrle** | `jpegrle` | DICOM Part 5 Annex G | PackBits RLE |

Each standalone package enables `encode` by default. Set `default-features = false`
for a decoder-only build. This also disables optional legacy readers and JPEG-LS
Part 2 where applicable. See the [migration guide](MIGRATION.md) for combinations.

#### Codec coverage

See [remaining gaps by codec](CODECS.md) for encoder and decoder limits,
interoperability gaps and the scope of the WebAssembly viewer.

| Codec | Implemented profile | Verified against |
|-------|--------------------|------------------|
| **pure_jpeg2k** | T.800 grayscale, RGB and independently sampled signed or unsigned planes, [1–38 bits with coefficient limits](crates/jpeg2k/README.md#wide-grayscale-rgb-and-native-planes). Offset grids, multiple tiles, per-component coding and quantization, precincts, all progression orders and changes, SOP/EPH and packed headers (PPM/PPT). Multilayer 5/3 and 9/7 encoding and decoding, reversible and irreversible color transforms, [Maxshift regions](crates/jpeg2k/README.md#regions-of-interest), all six Part 1 code-block flags. [Part 2 component collections](crates/jpeg2k/README.md#jpeg-2000-part-2) support reversible and irreversible wavelets across frames. Raw HT streams can combine Part 2 transforms and Part 15 block coding. | **OpenJPEG** for Part 1 in both directions through 24 bits, ISO reference planes for Part 2 and OpenJPH for HT sign-magnitude words |
| **pure_jpegls** | T.87 with 1–255 components, including subsampled planes. Mixed planar, line and sample scans with per-scan error bounds, point transforms, LSE presets and restart intervals, mapping tables, extended dimensions, DNL, lossless and near-lossless coding. Standalone [T.870 extensions](crates/jpegls/README.md#jpeg-ls-part-2-scan-extensions) include arithmetic coding, lifting transforms and mid-scan changes. | **CharLS** and [T.87 Annex E and T.870 Annex I](crates/jpegls/README.md#interoperability) reference streams |
| **pure_jpegli** | T.81 Process 14 grayscale, RGB and sampled planes in interleaved, separate and mixed scans, predictors 1–7, point transforms, optional Huffman optimization, DNL and row-aligned restarts. | **libjpeg-turbo ≥ 3.0** in both directions |
| **pure_jpegrle** | DICOM PackBits RLE, binary and 8/16-bit grayscale, 8/16-bit RGB, 32-bit channel extensions and 1–15 raw byte planes. | Round trips and public DICOM files |

### Monochrome frames

Use `dataset.gray_frame(index)?` or `dataset.gray32_frame(index)?` for integer
samples. Use [`dataset.modality_frame(index)?`](crates/dicos/README.md#modality-values)
to apply a rescale or modality lookup table to a decoded frame.
Use [`dataset.voi_transforms(index)?`](crates/dicos/README.md#grayscale-windows-and-voi-tables)
to choose a window or VOI table and `dataset.voi_frame(index, &choice)?`
to get normalized values before display inversion.
For [normalized P-Values](crates/dicos/README.md#grayscale-presentation)
including polarity, use `dataset.presentation_frame(index, Some(&choice))?`.
The `rle` feature adds lossless `compress_rle` and `decompress_rle`
conversion for native monochrome, palette and color datasets.
See [monochrome examples](crates/dicos/README.md#integer-monochrome-frames).

### Color frames

Use `dataset.rgb_frame(index)?` for row-major RGB triplets. The existing
`decode_frame` API returns grayscale samples. Native RGB, YBR and palette
conversion need no optional dependencies. Enable `all-codecs` to decode
color RLE, JPEG-LS, JPEG 2000, JPEG Baseline, JPEG Extended and JPEG Lossless.
Use `dataset.rgb32_frame(index)?` for native and deflated RGB with 24 or 32
bits per channel, or for the 32-bit RLE extension.
With `icc`, `dataset.srgb_frame(index)?` renders 16-bit sRGB. Use
`set_rgb_color_space` to tag sRGB, Adobe RGB, ROMM RGB or Display P3 samples
with a matching ICC input profile.
See the [color API and format limits](crates/dicos/README.md#color-frames).

### dicosctl -- CLI Inspector

A command-line tool for quick inspection of DICOS files. Built as a binary
inside the `dicos` crate behind the `cli` feature flag.

### roxel -- GPU Volume Viewer

A three-panel desktop application for visualizing 3D CT volumes and 2D slices
from DICOS files. Uses `wgpu` for GPU ray-casting and `egui` for the UI.

![Roxel inspection workspace with a linked 3D volume and 2D slice](docs/images/roxel-workspace.png)

[Inspection views and council review](docs/reviews/roxel-ui-review.md)

```text
+------------+------------------------+------------------------+
| Sidebar    |   3D Volume View       |   2D Slice View        |
|            |   (GPU ray-caster)     |   (CPU rendered)       |
| Metadata   |                        |                        |
| Layers     +------------------------+------------------------+
| Threats    | Quality | Opacity      | Volume: [dropdown]     |
|            | Preset  | Bands        | View:   [dropdown]     |
|            | Lighting | WC/WW       | Composite [x]          |
|            |                        | W/L: __ W/W: __        |
|            |                        | Slice: [slider]        |
+------------+------------------------+------------------------+
```

- **Left sidebar** -- file open, metadata display, volume layer toggles,
  rendering quality, transfer function presets (Bands / Threat / Monochrome),
  material band sliders, and Phong lighting controls.
- **Center panel** -- GPU ray-cast 3D volume rendering with arcball camera
  (left-drag to rotate, scroll to zoom, axial/coronal/sagittal preset views).
- **Right panel** -- CPU-rendered 2D slice viewer with orientation selector,
  window/level controls, slice index slider, and MIP composite toggle.

Requires a GPU with Vulkan, Metal, or DX12 support. A browser build (WebGPU)
runs at <https://jpfielding.github.io/dicos.rs/>; see
[crates/roxel/README.md](crates/roxel/README.md#web-demo).

## Workspace Structure

```
dicos.rs/
  Cargo.toml              # Workspace root
  testdata/               # Curated DICOS samples (tracked); synthetic/ is generated
  crates/
    dicos/                # Core DICOS library + dicosctl binary
    jpegrle/              # RLE PackBits codec (standalone)
    jpegls/               # JPEG-LS codec (standalone)
    jpegli/               # JPEG Lossless codec (standalone)
    jpeg2k/               # JPEG 2000 codec (standalone)
    roxel/                # GPU-accelerated volume viewer
```

## Dependency Graph

```
jpegrle ----+
jpegls  ----|  (standalone, zero dicos dependency)
jpegli  ----|
jpeg2k  ----+
                dicos --> optionally uses codec crates via feature flags
                  |       includes dicosctl binary (--features cli)
                  |
           roxel --> dicos + wgpu + egui
```

## Building

```sh
# Build the entire workspace
cargo build --workspace

# Run all tests
cargo test --workspace

# Build dicosctl (the CLI tool)
cargo build -p dicos --features cli

# Build roxel in release mode (recommended for interactive use)
cargo build -p roxel --release
```

## Test data

`testdata/` holds curated, public-safe DICOS samples that the reader and
luggage integration tests depend on (notably `testdata/bag_ct.dcs`); these are
tracked. Only `testdata/synthetic/` — the fixture the example generator
produces — is gitignored. Integration tests that read `testdata/` files still
skip gracefully when a fixture is absent, so a partial checkout stays green.

To produce a synthetic public-safe CT volume via the example generator:

```sh
mkdir -p testdata/synthetic
cargo run -p dicos --example gen-luggage-fishtank -- \
  --size 64,64,48 --out testdata/synthetic/luggage_fishtank_ct.dcs
```

`--size x,y,z` accepts any axis ≥ 32 (x/y ≤ 65535); omit `--out` to write the
default path. CI runs this step before the test suite. See
[MIGRATION.md](MIGRATION.md) for the full 1.x → 2.0 upgrade guide.

### Public DICOM samples

The interop job extracts only DICOM images from checksum-verified archives of
[pydicom](https://github.com/pydicom/pydicom/tree/v2.4.4/pydicom/data) and
[pydicom-data](https://github.com/pydicom/pydicom-data/tree/abc42b90985fb6cf385aa4af766d2c9c94a257a4/data_store/data). It also downloads
[GDCMData](https://github.com/malaterre/GDCMData/tree/9b38ac7a8baee4e943505ab3c56fb7d19d54754f)
into temporary storage. The tests read and rewrite 17 pydicom character-set
fixtures, including nested declarations and ISO 2022 code extensions.
They also repack `SC_ybr_full_uncompressed.dcm` against the public 4:2:2
reference and compare its original components and RGB output after lossless
JPEG-LS and JPEG 2000 encoding.
The `OBXXXX1A` and `gdcm-US-ALOKA-16` ultrasound tests compare palette indices,
RGB lookup entries and displayed colors after RLE, JPEG Lossless, JPEG-LS
and JPEG 2000 round trips.
Signed 14-bit and 16-bit samples from `693_UNCR` and `JPEG2000_UNC` exercise
all seven JPEG Lossless predictors and the JPEG-LS near-lossless error bound.
Five raw dataset fixtures cover both explicit byte orders, implicit sequences,
a CT image and a palette image. The `no_meta.dcm` fixture has one leading
space, which the test skips before parsing the first element.
The fragment writer tests split eight public JPEG-family images into
126-byte items and compare reassembled codestreams and decoded samples.
`SC_rgb_jpeg` exercises the implicit-header recovery warning. Its RGB output
was compared with libjpeg-turbo using APP14 transform 0 in the reference
stream to match the dataset's RGB declaration. Three of 196,608 channel
values differed by one unit. The Rust reader used the unmodified input.
Six files with conflicting precision or sign metadata exercise the dataset
decoder. The tests compare the compressed `693` and `emri_small` series to
uncompressed originals, `bad_sequence` to pylibjpeg-libjpeg output and
`J2K_pixelrep_mismatch` to OpenJPEG samples before and after sign extension.
The direct RGB JPEG Baseline test encodes `SC_rgb`, `SC_rgb_small_odd` and
`SC_rgb_dcmtk_ebcr_dcmd` at quality 100 and checks each channel after writing
and parsing the dataset. The grayscale JPEG Baseline and Extended tests use `vlut_04` and the ten
frames of `emri_small` at qualities 35, 90 and 100.
Two [pydicom-data parametric maps](https://github.com/pydicom/pydicom-data/tree/abc42b90985fb6cf385aa4af766d2c9c94a257a4/data_store/data)
cover 32- and 64-bit floating-point pixels. CT, MR, radiography and ultrasound tests cover native
little and big endian pixels, conversion to Encapsulated Uncompressed, whole-dataset DEFLATE, RLE, fragmented JPEG Lossless, 12-bit JPEG Extended, JPEG-LS lossless
and near-lossless, and JPEG 2000 with 10–16 bit examples and multiple quality
layers. Four [OpenJPEG conformance streams](https://github.com/uclouvain/openjpeg-data/tree/39524bd3a601d90ed8e0177559400d23945f96a9/input/conformance)
check packed headers, including reverse marker order, against the same RGB reference.
Three additional streams check tile-part progression changes and signed
four-bit reconstruction with Maxshift region-of-interest scaling.
Two more streams check selective bypass and combined coding flags against the same grayscale samples.
Native plane tests cover offset subsampling, omitted empty tiles and two- and
four-component streams. The four-plane test compares reversible pixels exactly
and allows one level of rounding difference in fewer than 0.1% of each
irreversible plane against OpenJPEG’s pinned reconstruction. It also checks
peak and mean squared errors against the separate class 1 images using
[OpenJPEG’s Table C.6 limits](https://github.com/uclouvain/openjpeg/blob/8314119b067c0fc77834731168daaebd379fdb12/tests/conformance/CMakeLists.txt#L308-L311).
Pinned CharLS streams cover line and sample interleave at NEAR 0 and 3,
subsampled planes, custom LSE parameters, restart intervals and reversible HP1, HP2 and HP3 color transforms.
Binary segmentation tests check packed one-bit frames in both byte orders.
Six JP2 conformance files check rendered RGB against OpenJPEG 2.5.4, including
indexed color, reversed channel associations, subsampled sYCC and grayscale.
An in-memory 5/6/8-bit variant of `file9.jp2` checks mixed palette depths
against independently decoded planes scaled to eight bits.
Three additional JP2 files exercise ICC rendering against Little CMS. Tests
check full 8-bit image hashes and 16-bit sample values and channel sums.
Six of the JP2 files also exercise lossless planar re-encoding, comparing both
the native component grids and rendered RGB values before and after encoding.
A [Display P3 profile](https://github.com/saucecontrol/Compact-ICC-Profiles/blob/bdd84663061bc4ae95ca70decff54f581e27f702/profiles/DisplayP3-v4.icc)
checks ICC v4 parametric curves against Little CMS.
The eight pydicom palettes supply RGB input profiles. Tests compare sample
colors from those profiles and the ICC v4 preference profile with Little CMS.
All 256 entries in each direct or segmented palette are checked against
pydicom before and after segmented encoding with JPEG-LS index frames.
Three standalone JPEGs from libjpeg-turbo and image-rs test arithmetic
sequential and progressive decoding against libjpeg-turbo RGB hashes.
Pillow JP2 fixtures cover unlabelled RGBA and a malformed gray-alpha file.
The latter must fail before its sampling byte is corrected in memory for
comparison with OpenJPEG.
DICOM color tests include tiled JP2, 32-bit channels, planar and interleaved layouts, palette lookup,
subsampled YBR, ultrasound and a 120-frame JPEG volume. Lossless pairs must match exactly. For grayscale floating-point 9/7, fewer than
1% of samples may differ by one from the supplied reconstruction.
Nine [libjxl conformance streams](https://github.com/libjxl/conformance/tree/b1d0f990b03e57bf6d137c365cd5dc8b470b9191/testcases)
exercise JPEG XL grayscale, color, spot channels, CMYK layers, conversion to sRGB, palette transforms, exact JPEG recovery,
and dataset rejection of animation and alpha channels. The standalone JPEG XL
tests compare all samples of a 9-bit RGBA still and 60 animation frames to
the official floating-point references using each fixture's peak and RMS
error limits. The JPEG XL command-line tool
`cjxl` losslessly recompresses nine [public JPEGs](https://github.com/libjxl/testdata/tree/73695d303670c90e4d506ea89d9901b081385089/jxl/flower).
The tests compare every reconstructed byte, including progressive scans,
separate and partially interleaved scans, and restart markers. A pre-encoded
JPEG XL pair checks preservation of Exif and XMP metadata.
The `jpeg-xl-encode` tests transcode the eight Baseline flower images and
127 JPEG frames from eight DICOM files, then compare the restored JPEG
streams byte for byte. The ultrasound series includes extra stuffed
bytes immediately before the end marker.
HTJ2K tests use the OpenJPEG byte and Bretagne samples. Install OpenJPEG 2.5
command-line tools for the lossy reference conversion. The lossless streams
must match exactly. For the lossy stream, fewer than 0.1% of channel samples
may differ by one level. Run from the workspace root to keep downloads under
the ignored target directory.

```sh
(
  set -e
  mkdir -p "target/fixtures"
  cd "target/fixtures"
  curl -fsSL --retry 3 https://codeload.github.com/pydicom/pydicom/tar.gz/v2.4.4 -o samples.tar.gz
  curl -fsSL --retry 3 https://codeload.github.com/pydicom/pydicom-data/tar.gz/abc42b90985fb6cf385aa4af766d2c9c94a257a4 -o extra.tar.gz
  echo '42c06ed74331174111dd42c89db774a13fc472abe18015f22c5aba80cddb7843  samples.tar.gz' | shasum -a 256 -c -
  echo 'bac83cfb644b777efbf52ed65f6f8171bf259edf1c01eae1c432226af98ac951  extra.tar.gz' | shasum -a 256 -c -
  for archive in samples.tar.gz extra.tar.gz; do
    tar -tzf "$archive" | grep -E '^[^/]+/(pydicom/data/(test_files|charset_files|palettes)|data_store/data)/[^/]+[.]dcm$' > "$archive.list"
    tar -xzf "$archive" --strip-components=1 -T "$archive.list"
    rm "$archive" "$archive.list"
  done
)
mkdir -p "target/fixtures/libjpeg"
curl -fsSL --retry 3 "https://raw.githubusercontent.com/libjpeg-turbo/libjpeg-turbo/3.1.3/testimages/testimgari.jpg" -o "target/fixtures/libjpeg/testimgari.jpg"
for file in mozilla/jpg-progressive.jpg progressive3.jpg; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/image-rs/jpeg-decoder/eb2d7c0f6a2d0298aba7a7f8b9ca1440353e8f8c/tests/reftest/images/$file" -o "target/fixtures/libjpeg/${file##*/}"
done
echo "4672c7f08864cd0a8c73a4fa4b66ca32b635d38464551c1ecf06564ae8c89b38  target/fixtures/libjpeg/testimgari.jpg" | shasum -a 256 -c -
echo "1cbff16cd9651840f660914eb8cd0cb29d248cf113081d75bd4476b4d18a5460  target/fixtures/libjpeg/jpg-progressive.jpg" | shasum -a 256 -c -
echo "d19ebc7245629cc1e55cd0876fe671bde324893e73a75f3c467b8b4991214837  target/fixtures/libjpeg/progressive3.jpg" | shasum -a 256 -c -
mkdir -p "target/fixtures/icc"
curl -fsSL --retry 3 "https://registry.color.org/rgb-registry/profiles/sRGB_v4_ICC_preference.icc" -o "target/fixtures/icc/sRGB_v4_ICC_preference.icc"
echo "83174717332326ddc198d9df188a4daec27b8979ba152cebbfc470c793d0bb11  target/fixtures/icc/sRGB_v4_ICC_preference.icc" | shasum -a 256 -c -
curl -fsSL --retry 3 "https://raw.githubusercontent.com/saucecontrol/Compact-ICC-Profiles/bdd84663061bc4ae95ca70decff54f581e27f702/profiles/DisplayP3-v4.icc" -o "target/fixtures/icc/DisplayP3-v4.icc"
echo "cb51de38e482ee974c0c76b9689e16aad04bad16e226fed2f30c842d15ff3a3d  target/fixtures/icc/DisplayP3-v4.icc" | shasum -a 256 -c -
mkdir -p "target/fixtures/philips"
for file in 201_pCASL_real.dcm 402_SOURCE_-_3D_pCASL_6mm.dcm; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/neurolabusc/dcm_qa_philips_asl_enh/c070b236b0db4fb5a67e7e1bda4c204b92c2a1de/In/Enhanced/$file.gz" | gzip -dc > "target/fixtures/philips/$file"
done
echo "d310060e4680af1353f48afe6fd72ec152acb85a3687444cf997e4d041074c80  target/fixtures/philips/201_pCASL_real.dcm" | shasum -a 256 -c -
echo "1664727fa284709cf18d93ea49e9442f980cc78f10dc8769fa38f594ac9e1ee4  target/fixtures/philips/402_SOURCE_-_3D_pCASL_6mm.dcm" | shasum -a 256 -c -
mkdir -p "target/fixtures/gdcm"
for file in D_CLUNIE_CT1_JLSL D_CLUNIE_CT1_JLSN GE_RHAPSODE-16-MONO2-JPEG-Fragments \
    SIEMENS_GBS_III-16-ACR_NEMA_1-ULis2Bytes PHILIPS_Brilliance_ExtraBytesInOverlay \
    HardcopyColor_YBR_RCT_J2K_PC1 TOSHIBA_J2K_SIZ0_PixRep1 TOSHIBA_J2K_SIZ1_PixRep0 \
    DCMTK_JPEGExt_12Bits KODAK_CompressedIcon FUJI-ffff-MONO1-J2K JPEGDefinedLengthSequenceOfFragments \
    GE_CT_With_Private_compressed-icon MR_GE_with_Private_Compressed_Icon_0009_1110 Bug_Siemens_PrivateIconNoItem; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/malaterre/GDCMData/9b38ac7a8baee4e943505ab3c56fb7d19d54754f/$file.dcm" -o "target/fixtures/gdcm/$file.dcm"
done
mkdir -p "target/fixtures/jxl"
for file in grayscale grayscale_jpeg delta_palette bicycles bike animation_spline alpha_triangles spot cmyk_layers; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/libjxl/conformance/b1d0f990b03e57bf6d137c365cd5dc8b470b9191/testcases/$file/input.jxl" -o "target/fixtures/jxl/$file.jxl"
done
while read -r file sha; do
  curl -fsSL --retry 3 "https://storage.googleapis.com/jxl-conformance/objects/$sha" -o "target/fixtures/jxl/$file.npy"
  echo "$sha  target/fixtures/jxl/$file.npy" | shasum -a 256 -c -
done <<'JXL_REFERENCES'
alpha_triangles 1d8471e3b7f0768f408b5e5bf5fee0de49ad6886d846712b1aaa702379722e2b
animation_spline a571c5cbba58affeeb43c44c13f81e2b1962727eb9d4e017e4f25d95c7388f10
spot 82de72e756db992792b8e3eb5eac5194ef83e9ab4dc03e846492fbedde7b58da
cmyk_layers a01913d4e4b1a89bd96e5de82a5dfb9925c7827ee6380ad60c0b1c4becb53880
JXL_REFERENCES
for ext in jpg jxl; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/libjxl/testdata/73695d303670c90e4d506ea89d9901b081385089/jxl/jpeg_reconstruction/1x1_exif_xmp.$ext" -o "target/fixtures/jxl/1x1_exif_xmp.$ext"
done
for file in flower.png.im_q85_{420_progr,420_R13B,422,440,444,gray,rgb} flower_small.q85_420_{non_interleaved,partially_interleaved}; do
  base="target/fixtures/jxl/$file"
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/libjxl/testdata/73695d303670c90e4d506ea89d9901b081385089/jxl/flower/$file.jpg" -o "$base.jpg"
  cjxl "$base.jpg" "$base.jxl" --lossless_jpeg=1
done
mkdir -p "target/fixtures/openjpeg"
for file in input/conformance/g{1,2,3,4}_colr.j2c input/conformance/e1_colr.j2c \
  input/nonregression/htj2k/{Bretagne1_ht.j2k,Bretagne1_ht_lossy.j2k,byte_causal.jhc} \
  input/conformance/p0_03.j2k input/conformance/p0_15.j2k input/conformance/file{1..9}.jp2 \
  input/conformance/{a1_mono,b2_mono,c1_mono,c2_mono,a4_colr,e2_colr}.j2c \
  input/conformance/{p0_06,p1_07}.j2k baseline/conformance/c1p1_07_{0,1}.pgx \
  baseline/conformance/c1p0_06_{0,1,2,3}.pgx baseline/nonregression/opj_c1p0_06_{0,1,2,3}.pgx \
  baseline/conformance/{g2_colr.ppm,e1_colr.ppm,c1p0_03_0.pgx}; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/uclouvain/openjpeg-data/39524bd3a601d90ed8e0177559400d23945f96a9/$file" -o "target/fixtures/openjpeg/${file##*/}"
done
opj_decompress -i "target/fixtures/openjpeg/Bretagne1_ht_lossy.j2k" -o "target/fixtures/openjpeg/Bretagne1_ht_lossy.ppm"
mkdir -p "target/fixtures/pillow"
for file in 00r1_graya_la.jp2 rgb_trns_ycbc.jp2 icc_profile_big.jpg icc-after-SOF.jpg pil_sample_cmyk.jpg; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/python-pillow/Pillow/97c0da75f1807971ba90b17e032fc0678d202b23/Tests/images/$file" -o "target/fixtures/pillow/$file"
done
mkdir -p "target/fixtures/charls"
for file in conformance/test8.ppm conformance/test16.pgm \
  conformance/test8r.pgm conformance/test8gr4.pgm conformance/test8bs2.pgm \
  conformance/t8sse0.jls conformance/t8sse3.jls \
  conformance/t8nde0.jls conformance/t8nde3.jls \
  conformance/t8c1e0.jls conformance/t8c1e3.jls conformance/t8c2e0.jls conformance/t8c2e3.jls \
  test8_ilv_none_rm_7.jls test8_ilv_line_rm_7.jls test8_ilv_sample_rm_7.jls \
  test8_ilv_sample_rm_300.jls test16_rm_5.jls \
  banny.ppm banny-hp1.jls banny-hp2.jls banny-hp3.jls; do
  curl -fsSL --retry 3 "https://raw.githubusercontent.com/team-charls/charls/71019a64997c74654b2f5f6100a5ebb4ae270c69/test/data/$file" -o "target/fixtures/charls/${file##*/}"
done
PYDICOM_FIXTURES="$PWD/target/fixtures" \
  cargo test --release -p dicos --features all-codecs,jpeg-xl-encode --test pydicom --test jxl --test jxl_encode -- --ignored
```

## Usage

### dicosctl

The `dicos` crate ships `dicosctl` as a binary (behind the `cli` feature); the
fixture generator now lives at `examples/gen-luggage-fishtank.rs` (run with
`--example gen-luggage-fishtank`, see [Test data](#test-data)).

```sh
# Print a human-readable summary of a DICOS file
cargo run --bin dicosctl -p dicos --features cli -- info scan.dcs

# Example output:
#   File: scan.dcs
#   Elements: 42
#   Modality: CT
#   Dimensions: 512x512
#   Frames: 256
#   Bits Allocated: 16
#   Transfer Syntax: JPEG-LS Lossless (1.2.840.10008.1.2.4.80)
#   SOP Class: 1.2.840.10008.5.1.4.1.1.501.2.1
#   Manufacturer: L3 Technologies
#   Model: CX100

# Dump all metadata as JSON (pretty-printed by default)
cargo run --bin dicosctl -p dicos --features cli -- dump scan.dcs

# Pipe JSON output to jq for querying
cargo run --bin dicosctl -p dicos --features cli -- dump scan.dcs | jq '.Modality'

# Compact (single-line) JSON
cargo run --bin dicosctl -p dicos --features cli -- dump --compact scan.dcs
```

### roxel

```sh
# Launch with an empty viewport, then use Open file or Open folder
cargo run -p roxel --release

# Load a single DICOS file directly
cargo run -p roxel --release -- scan.dcs

# Load .dcs/.dcm files from a directory as separate volume layers
cargo run -p roxel --release -- /path/to/slices/
```

The dark inspection workspace provides automatic framing, linked slice-plane
location, focused 3D inspection, an expanded slice inspector, and optional
cutaway clipping. Advanced lighting and material controls open on demand.

**Mouse controls:**

| Action | Effect |
|--------|--------|
| Left-drag in 3D view | Rotate volume (arcball) |
| Scroll wheel | Zoom in/out |
| Shift + left-drag | Pan the 3D volume |
| Escape | Return from focused or expanded inspection |

**Transfer function presets:**

| Preset | Description |
|--------|-------------|
| Materials | Five-band material: Air (transparent), Organic (orange), Inorganic (green), Metal (blue), Dense (dark blue) |
| Threat | Red monochrome for threat highlighting |
| Grayscale (startup) | Monotonic grayscale with lifted midtones |

See [crates/roxel/README.md](crates/roxel/README.md) for full documentation
including architecture, rendering pipeline, and GPU requirements.

## Tests

Run `cargo test --workspace --all-features` for the workspace suite.
The [CI workflow](.github/workflows/ci.yml) sets up independent reference
decoders and external fixtures for additional interoperability checks.

## References

- [NEMA IIC 1 -- DICOS Standard](https://www.nema.org/standards/view/Digital-Imaging-and-Communications-in-Security)
- [DICOM Standard](https://www.dicomstandard.org/)
- [suyashkumar/dicom (Go reference)](https://github.com/suyashkumar/dicom)
- [Stratovan DICOS/DICOM format](https://www.stratovan.com/products/dicos)
- [JPEG-LS Part 1](https://www.itu.int/rec/T-REC-T.87-199806-I/en) and [Part 2](https://www.itu.int/rec/T-REC-T.870-200203-I/en) with [reference tests](crates/jpegls/README.md#interoperability)
- [JPEG 2000 (ITU-T T.800)](https://en.wikipedia.org/wiki/JPEG_2000)
- [JPEG Lossless (ITU-T T.81 Annex H)](https://en.wikipedia.org/wiki/Lossless_JPEG)
- [DICOM RLE (Part 5 Section 8.1.1)](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)

## Acknowledgements

Built with [Claude Code](https://claude.ai/claude-code) by Anthropic and Codex.
