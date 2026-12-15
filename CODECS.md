# Image codec limits in 3.1

For the published 3.0.0 behavior, see the [release inventory](https://github.com/jpfielding/dicos.rs/blob/v3.0.0/CODECS.md).

[Roxel in the browser](https://jpfielding.github.io/dicos.rs/) loads grayscale
volumes into a 16-bit sample buffer. Its volume loader uses the codec registry
for compressed frames. Color, wide samples, standalone images and animations
have separate Rust APIs. The viewer cannot display every image the library reads.

Use `codec_registry::decode_typed_frame` and `encode_typed_frames` for
dataset-aware integer dispatch. Raw `Codec` adapters still carry grayscale
words. Rendering YBR and palette data as RGB does not preserve its original
channel representation.

The [transfer syntax table](crates/dicos/README.md#transfer-syntaxes) lists
the feature flags. The limits below distinguish gaps in the implementation
from cases that still need independent validation.

| Family | Remaining limits and verification gaps |
| --- | --- |
| Native and encapsulated uncompressed | Frame readers depend on pixel metadata. The viewer's raw byte path assumes little-endian 16-bit words. Use the dataset readers for other layouts. |
| Deflated dataset and deflated image frame | These are separate compression boundaries. The dataset syntax inflates the dataset before parsing. Independent vendor testing of frame deflation remains outstanding. |
| [RLE](crates/jpegrle/README.md) | DICOM permits at most 15 byte segments. Use `decode_byte_planes_strict` for even segment boundaries. The default accepts files with only frame-level padding. Vendor testing of 32-bit channels remains outstanding. |
| JPEG Baseline | Process 1 is 8-bit. Two-plane and CMYK/YCCK paths are standalone APIs. The writer selects 4:4:4, 4:2:2, 4:2:0, 4:4:0 or 4:1:1 for YCbCr. Direct RGB stays full resolution. |
| JPEG Extended | SOF1 supports 8 and 12 bits. The registry encoder uses 12 bits and quality 90. Use explicit dataset options for 8 bits. Color inputs outside the DICOM profile need producer-specific validation. |
| Spectral selection, progressive and arithmetic JPEG | Retired processes have reference-tool tests. Independent scanner files for each process, scan schedule and precision remain unverified. |
| [JPEG Lossless](crates/jpegli/README.md) | Process 14 restart intervals are row aligned. Abbreviated streams require matching DC definitions. Use `decode_image_with_history` to retain earlier DC definitions across scans. Arithmetic lossless uses the separate legacy JPEG API. |
| Hierarchical JPEG | At most 32 levels per plane. Final predictive correction is relative to this decoder’s DCT rounding. JPEG XT 1.70 cannot independently verify schedules that use only a subset of components in a frame. Its reverse checks cover 8 and 12 bits. |
| [JPEG-LS](crates/jpegls/README.md) | Part 2 arithmetic, lifting and mid-scan changes are standalone extensions. No separate DICOM syntax is registered for them. Independent coverage beyond the published T.870 examples is limited. |
| [JPEG 2000 Part 1](crates/jpeg2k/README.md#wide-grayscale-rgb-and-native-planes) | Coefficient bounds can exclude valid input values at high precision. Automated bidirectional OpenJPEG comparisons reach 24 bits. OpenJPEG also verifies Rust output through 30 bits without decomposition and 29 bits with two levels. Higher full-range checks and Maxshift previews combined with selective bypass remain incomplete. Byte-budget selection may use lossy quantization. |
| [JPEG 2000 Part 2](crates/jpeg2k/README.md#jpeg-2000-part-2) | Component wavelets accept up to 16,384 planes. Prediction and explicit arrays retain frame limits. JPX writing packages one non-HT codestream per layer. Multi-stream registration, external fragments and layer reuse remain reader-only. Independent coverage of custom transform chains combined with HT blocks is incomplete. |
| [HTJ2K](crates/jpeg2k/README.md#ht-block-coding) | When the final preview omits one bit, the writer can restore it with significance propagation and magnitude refinement. Isolated low bits require a cleanup pass. Independent multilayer verification remains incomplete. High-precision blocks can exhaust the block buffer. Reduce block dimensions if that happens. |
| [JPIP and JPIP Deflate](crates/dicos/README.md#jpip-referenced-images) | The caller supplies HTTP transport and response bytes. A referenced dataset alone is insufficient for offline rendering. Multi-tile packed headers without a tile-part length table require a trusted source index. Live server coverage remains incomplete. |
| JPEG XL Modular and animation | Use `JpegXlDecoder::new_checked` to reject known risky layouts. The default Rust renderer can silently misinterpolate subsampled extra planes one sample wide or tall. Keep at least two samples per subsampled axis. Mixed replacement and other blend operations on full-canvas layers can also return wrong pixels. The writer works around this only when a reference slot is available. |
| JPEG XL recompression and lossy encoding | Exact JPEG restoration depends on reconstruction data. A restored progressive image cannot be rewritten as DICOM Baseline without transcoding. The standalone perceptual float encoder accepts normalized samples in 0–1. Additional encoders require the separate `jpeg-xl-encode` feature and Rust 1.94. |

No Analogic sample was available for validation. Public DICOM files, generated
round trips and standard reference streams do not establish compatibility with
a specific scanner. DICOM video transfer syntaxes are outside this still-image
inventory. Edition-specific NEMA IIC 1 object conformance remains unverified.
