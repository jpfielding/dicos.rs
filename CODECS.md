# Image codec limits in 3.0

[Roxel in the browser](https://jpfielding.github.io/dicos.rs/) loads grayscale
volumes into a 16-bit sample buffer. Its volume loader uses the codec registry
for compressed frames. Color, wide samples, standalone images and animations
have separate Rust APIs. The viewer cannot display every image the library reads.

The [transfer syntax table](crates/dicos/README.md#transfer-syntaxes) lists
the feature flags. The limits below distinguish gaps in the implementation
from cases that still need independent validation.

| Family | Remaining limits and verification gaps |
| --- | --- |
| Native and encapsulated uncompressed | Frame readers depend on pixel metadata. The viewer's raw byte path assumes little-endian 16-bit words. Use the dataset readers for other layouts. |
| Deflated dataset and deflated image frame | These are separate compression boundaries. The dataset syntax inflates the dataset before parsing. Independent vendor testing of frame deflation remains outstanding. |
| [RLE](crates/jpegrle/README.md) | DICOM permits at most 15 byte segments. The 32-bit channel extensions need independent vendor interoperability tests. |
| JPEG Baseline | Process 1 is 8-bit. Two-plane and CMYK/YCCK paths are standalone APIs. Color conversion and chroma subsampling can change pixels. |
| JPEG Extended | SOF1 supports 8 and 12 bits. The registry encoder uses 12 bits and quality 90. Use explicit dataset options for 8 bits. Color inputs outside the DICOM profile need producer-specific validation. |
| Spectral selection, progressive and arithmetic JPEG | Retired processes have reference-tool tests. Independent scanner files for each process, scan schedule and precision remain unverified. |
| [JPEG Lossless](crates/jpegli/README.md) | Process 14 restart intervals are row aligned. Abbreviated streams require matching DC definitions. The exported snapshot retains only the latest definition in each slot. Arithmetic lossless uses the separate legacy JPEG API. |
| Hierarchical JPEG | At most 32 levels per plane. JPEG XT 1.70 cannot independently verify schedules that use only a subset of components in a frame. Its reverse checks cover 8 and 12 bits. |
| [JPEG-LS](crates/jpegls/README.md) | Part 2 arithmetic, lifting and mid-scan changes are standalone extensions. No separate DICOM syntax is registered for them. Independent coverage beyond the published T.870 examples is limited. |
| [JPEG 2000 Part 1](crates/jpeg2k/README.md#wide-grayscale-rgb-and-native-planes) | Coefficient bounds can exclude valid input values at high precision. OpenJPEG cross-checks reach 24 bits. Independent checks above 24 bits remain incomplete. |
| [JPEG 2000 Part 2](crates/jpeg2k/README.md#jpeg-2000-part-2) | DICOM multi-component transforms and standalone JPX composition have different scopes. Independent coverage of custom transform chains combined with HT blocks is incomplete. |
| [HTJ2K](crates/jpeg2k/README.md#ht-block-coding) | The writer uses cleanup passes for previews. It does not generate all refinement patterns the reader accepts. High-precision blocks can exhaust the block buffer. Reduce block dimensions if that happens. |
| [JPIP and JPIP Deflate](crates/dicos/README.md#jpip-referenced-images) | The caller supplies HTTP transport and response bytes. A referenced dataset alone is insufficient for offline rendering. Live server coverage remains incomplete. |
| JPEG XL Modular and animation | The Rust renderer can silently misinterpolate subsampled extra planes one sample wide or tall. Keep at least two samples per subsampled axis. Mixed replacement and other blend operations on full-canvas layers can also return wrong pixels. The writer works around this only when a reference slot is available. |
| JPEG XL recompression and lossy encoding | Exact JPEG restoration depends on reconstruction data. A restored progressive image cannot be rewritten as DICOM Baseline without transcoding. Additional encoders require the separate `jpeg-xl-encode` feature and Rust 1.94. |

No Analogic sample was available for validation. Public DICOM files, generated
round trips and standard reference streams do not establish compatibility with
a specific scanner. DICOM video transfer syntaxes are outside this still-image
inventory. Edition-specific NEMA IIC 1 object conformance remains unverified.
