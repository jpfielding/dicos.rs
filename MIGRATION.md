# Migration guide

## Codec features in 4.1.0

Default builds retain all existing capabilities. If you set
`default-features = false`, review these changes before upgrading.

* For `pure_jpegli`, `pure_jpegrle`, `pure_jpegls` and `pure_jpeg2k`, enable
  `encode` to keep writers. In `pure_jpeg2k` this also enables profiles and
  rate control. Select `legacy-decode` separately for old raw-DWT streams.
* For `pure_jpegls`, enable `part2` for T.870 extensions and
  `legacy-decode` to read the original Go-compatible streams. Select
  both alongside `encode` to retain the previous behavior.

Cargo combines features requested by dependencies. The full `dicos` features
`jpeg2k` and `htj2k` still enable writers and legacy decoding. For standard
streams, readers can select `all-decoders` or enable `color-jpeg-decode`,
`jpeg-extended-decode`, `jpeg2k-decode`, `htj2k-decode`, `jpegli-decode`,
`jpegls-decode`, `jpeg-xl-decode` and `rle-decode` independently. Use `jpegls` to retain
legacy JPEG-LS decoding. Select `jpegls-part2` for standalone T.870 reads
or `jpegls-decode` for T.87 alone. The `all-decoders` bundle includes both.
For independent JPEG XL decoding without the Modular writer, select
`jpeg-xl-reference-decode` (Rust 1.89+).
Registry encoding returns `CodecError::Unsupported` without the corresponding
full feature.

## Upgrading from 3.x to 4.0

Update the workspace crates you use together to version 4. Exhaustive matches
on `JpegBaselineSampling` must now handle `S441`, `S410` and `S24`. The default
remains `S422`. Review JPEG Extended color matches for the additional YCbCr
and YCCK variants. JPEG 2000 callers destructuring `RateResult` should include
`component_quantization` or use `..` to ignore it. Retain those component
tables when reproducing a rate-controlled encoding.

See the [codec inventory](CODECS.md) for supported profiles and limitations.

## Upgrading from 2.x to 3.0

Update all five workspace dependencies together if you depend on the codecs
directly. The base library requires Rust 1.85. Use Rust 1.88 for `jpeg-xl`,
`all-codecs` or `cli`, and Rust 1.94 for `jpeg-xl-encode`. Check any code
that matches public enums exhaustively or initializes options by field.
Review [group 4010 corrections](#group-4010-dictionary-corrections) before
reading historical archives. See [codec limits](CODECS.md) for the
difference between standalone codecs, dataset APIs and the viewer.

## Upgrading from 1.x to 2.0


This document tracks the breaking API changes across the 2.0 release. All five
workspace crates move to **2.0.0** together (single coordinated publish).

The headline of 2.0 is **honest standards conformance**: the 1.0.0 codecs
overstated what they emitted. 2.0 makes the codec output conformant within an
explicit, documented scope and rejects everything legal-but-unsupported loudly.
Files written by 1.0.0 remain decodable (see the jpeg2k / jpegls rows below).

## Group 4010 dictionary corrections

The public constants below now use the
[PS3.6 data dictionary](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html).
For archives written with the old layout, qualify the old constant with
`dicos::tag::legacy`. Some historical addresses coincide with other registered
fields. Determine the layout from the producer before converting an archive.
The reader and writer preserve the numeric tags in existing files.

Use `Dataset::validate_dicos_attributes()` to find incompatible value
representations and counts, including inside sequence items. For example,
the historical `ALARM_DECISION` string at `(4010,100A)` conflicts with the
registered `ROUTE_SEGMENT_SEQUENCE`. The check cannot distinguish two meanings
that share the same address, representation and multiplicity. It never rewrites
a dataset.

| Constant | Historical address | Registered address | VR |
|---|---|---|---|
| `OOI_TYPE` | (4010,1012) | (4010,1042) | CS |
| `OOI_SIZE` | (4010,1024) | (4010,1043) | FL |
| `PTO_REPRESENTATION_SEQUENCE` | (4010,1011) | (4010,1037) | SQ |
| `POTENTIAL_THREAT_OBJECT_ID` | (4010,1006) | (4010,1010) | US |
| `THREAT_CATEGORY_DESCRIPTION` | (4010,1028) | (4010,1013) | LT |
| `ATD_ASSESSMENT_PROBABILITY` | (4010,1017) | (4010,1016) | FL |
| `ATD_ASSESSMENT_SEQUENCE` | (4010,1015) | (4010,1038) | SQ |
| `ALARM_DECISION` | (4010,100A) | (4010,1031) | CS |
| `NUMBER_OF_ALARM_OBJECTS` | (4010,1014) | (4010,1034) | US |
| `OOI_OWNER_TYPE` | (4010,1018) | (4010,1009) | CS |
| `ROUTE_SEGMENT_SEQUENCE` | (4010,1007) | (4010,100A) | SQ |

## X-ray measurement units

Two deprecated aliases retain their historical numeric addresses. Replace
them according to the units and representation actually stored in the file.
The [PS3.6 dictionary](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html)
assigns distinct addresses to the classic and enhanced measurements.

| Deprecated alias | Same address | Classic milli-units (IS) | Enhanced milli-units (FD) |
|---|---|---|---|
| `XRAY_TUBE_CURRENT_IN_MA` | `XRAY_TUBE_CURRENT_IN_UA` (0018,8151) | `XRAY_TUBE_CURRENT` (0018,1151) | `CT_XRAY_TUBE_CURRENT_IN_MA` (0018,9330) |
| `EXPOSURE_IN_MAS` | `EXPOSURE_IN_UAS` (0018,1153) | `EXPOSURE` (0018,1152) | `CT_EXPOSURE_IN_MAS` (0018,9332) |

Changing a tag alone does not convert a stored value. The reader and writer
preserve existing addresses.

## Floating-point pixel values

The reader represents Float Pixel Data (7FE0,0008) and Double Float Pixel
Data (7FE0,0009) as `Value::F32s` and `Value::F64s`. Code that matched
`Value::Bytes` for those tags can borrow a frame with `ds.float_frame(i)?`
or `ds.double_float_frame(i)?`. Both return a slice in host byte order.
Other OF and OD elements retain their byte representation. The reader and
writer reject conflicting pixel sources and inconsistent float layouts.

## Multi-frame metadata values

The reader now returns `Value::Tags` for nonempty AT values and
`Value::U32s` for multi-valued UL attributes previously returned as raw
bytes. Use `Dataset::get_tag` for a single attribute pointer,
`Value::as_tags` for a list and `Dataset::get_u32s` for both single and
multiple UL values. Empty and incomplete values retain their raw bytes.

## `dicos` core (Workstream 3)

### PR A3 — Types API

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| `GrayImage` fields | `img.width`, `img.height`, `img.data` were public | fields are private; use accessors | `img.width()`, `img.height()`, `img.data()` (`&[T]`), `img.data_mut()` (`&mut [T]`), or `img.into_data()` (owned `Vec<T>`). Construct with `GrayImage::new` / `GrayImage::from_data` as before. |
| `Dataset::iter()` | `impl Iterator<Item = (&Tag, &Element)>` | `impl Iterator<Item = &Element>` | Replace `for (tag, elem) in ds.iter()` with `for elem in ds.iter()` and read the tag from `elem.tag`. For tags only, use the new `ds.tags() -> impl Iterator<Item = Tag>`. |
| `Dataset::rows()` | `u16`, defaulted to `0` when absent | `Option<u16>` (no invented default) | `ds.rows().unwrap_or(0)` to preserve old behavior, or map `None` to a `DicosError::MissingAttribute`. |
| `Dataset::columns()` | `u16`, defaulted to `0` | `Option<u16>` | `ds.columns().unwrap_or(0)`, or raise `MissingAttribute`. |
| `Dataset::bits_allocated()` | `u16`, defaulted to `16` | `Option<u16>` | `ds.bits_allocated().unwrap_or(16)` to keep the old fallback. |
| `Dataset::pixel_representation()` | `u16`, defaulted to `0` | `Option<u16>` | `ds.pixel_representation().unwrap_or(0)` to keep the old fallback. |
| `Dataset::number_of_frames()` | `u32`, default `1` | **unchanged** — `u32`, default `1` | No change; the `1` default is DICOM-defined (absent = single frame). |
| `Element` fields | public | **unchanged** — still public | No change. `vr`/`value` coherence is now documented as the caller's responsibility. |
| `Value` / `PixelData` enums | exhaustive | `#[non_exhaustive]` | Add a wildcard `_ => …` arm to any `match` on these outside the `dicos` crate so future variants don't break compilation. |
| Root re-exports | `Codec`, `CodecError`, `GrayImage` | adds `Dataset`, `Element`, `Value`, `PixelData`, `Tag`, `Vr`, `parse`, `parse_with_limit`, `parse_with_warnings`, `parse_with_warnings_and_limit`, `ParseWarning`, `DicosError`, `write` | Prefer `dicos::Dataset` etc. over the fully-qualified module paths. |

### PR A4 — Codec registry

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| `decode_frame(data, w, h, ts_uid)` | fell back to sniffing when the transfer syntax was unknown | unknown/unsupported transfer syntax **always** returns `DicosError::UnsupportedTransferSyntax`; no sniff fallback | If you relied on content detection, call the new `decode_frame_sniffed(data, w, h)` explicitly. |
| `sniff_codec(data)` | guessed RLE from a leading segment-count; matched the JP2 box magic; scanned up to 4 KB for JPEG SOF markers | RLE guess removed (RLE has no signature — select via transfer syntax); JP2-box magic removed (decoder is codestream-only, keeps only `FF 4F` SOC); JPEG detection is now a bounded, structured marker walk to the first SOF (`FF F7` → JPEG-LS, `FF C3` → JPEG Lossless) | For RLE, pass the transfer syntax UID to `decode_frame`/`codec_for_transfer_syntax`. JP2-boxed streams are no longer sniffed. |
| Codec error mapping | backend errors flattened to `CodecError::InvalidData(e.to_string())` | backend errors map to `CodecError::Backend { codec, source }`, preserving the original via `std::error::Error::source` | Match on `CodecError::Backend { codec, source }` (or `#[non_exhaustive]` fallthrough) instead of parsing strings. |

### PR A1/A2 — Typed errors, `#[non_exhaustive]`, ParseWarning

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| Error enums | string-ish variants; exhaustive | `DicosError` and every codec `CodecError`/error enum are `#[non_exhaustive]`, with typed variants (`Backend { codec, source }`, `BadPreamble`, `NestingTooDeep`, `UnexpectedTag`, `LengthExceedsLimit`, `LengthExceedsBuffer`, `UndefinedLengthInFixedSq`, `Truncated { offset, context }`, `InvalidParameter { name, value, allowed }`; `InvalidFile` is the documented last resort) | Add a wildcard `_ => …` arm to every `match` on these enums or it will not compile. Prefer matching the specific typed variants above instead of parsing message strings. |
| Truncation semantics | partial element headers were silently tolerated | clean EOF at an element boundary is `Ok`; a partial header (1–3 bytes) is `Truncated { offset, context }`; `skip_bytes` verifies the copied count | If you fed deliberately-truncated data and relied on a lenient parse, handle `Truncated` explicitly. |
| Parse warnings | none | `ParseWarning { OddPixelDataLength, PixelCountMismatch }`; `parse` logs them, `parse_with_warnings` / `parse_with_warnings_and_limit` return them alongside the `Dataset`. Warnings are **not** stored on `Dataset`. | Use `parse_with_warnings` if you need to inspect non-fatal anomalies; otherwise no change (`parse` still returns the `Dataset`). |

## Codec crates (Workstreams 1 & 2)

### `pure_jpegls` (T.87)

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| Bitstream conformance | non-conformant (T.81-style `0xFF00` stuffing, no run mode, uncapped Golomb, non-spec statistics) | default output is **ITU-T T.87 conformant** single-component (`Nf = 1`, `ILV = 0`): single-bit stuffing, length-limited Golomb, run mode, LSE ID=1 presets honored, near-lossless | Files written by 1.0.0 are **not** byte-compatible with the new default. To read/write the old bytes, select `Profile::LegacyGo` via `encode_with_options` / `decode_with_options`. |
| Profiles / options | `encode(pixels, w, h)` only | `EncodeOptions { near, profile, precision }`, `DecodeOptions { profile }`; `encode`/`decode` unchanged (delegate to `Profile::T87` defaults) | For near-lossless set `EncodeOptions { near, .. }` and call `encode_with_options`. `LegacyGo` requires `near = 0`. |
| Scope guards | silently mis-decoded unsupported inputs | `DRI`/restart markers, `Nf ≠ 1`, and `ILV ≠ 0` return `CodecError::Unsupported` | Multi-component or interleaved sources must be handled outside this crate. |

### `pure_jpeg2k` (T.800)

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| Codestream conformance | emitted **raw DWT coefficients**, not JPEG 2000 (no entropy coding, unreadable by any conformant decoder) | emits **real ITU-T T.800** lossless codestreams (EBCOT + MQ), single tile, single unsigned-16-bit component, LRCP, 1 layer; verified against OpenJPEG both directions | New output is a genuine `.j2c`. Downstream tools that only accepted the old raw format must be updated (they never accepted anything standard before). |
| Reading 1.0.0 / Go files | that was the only format | `decode()` uses `DecodeOptions { legacy: LegacyPolicy::Auto }`. `Auto` fingerprints the QCD first: a conformant reversible 16-bit stream can never carry all-zero quantization exponents, so that signature unambiguously identifies a legacy raw-DWT payload and only then is the legacy decoder used; everything else decodes as standard T.800. `LegacyOnly` / `StandardOnly` also available. | No change for `decode()`. To refuse any legacy payload, pass `LegacyPolicy::StandardOnly`. |
| Registry adapter | n/a | the `dicos` registry adapter decodes with `LegacyPolicy::StandardOnly` (a legacy stream under the standard transfer-syntax UID is a collision risk) | For legacy archives, decode via the codec crate directly with `LegacyPolicy::Auto`/`LegacyOnly`. |
| Support matrix | silent on unsupported features | multiple tiles/components, non-16-bit or signed precision, MCT ≠ 0, progression ≠ LRCP, layers ≠ 1, `cb_style ≠ 0`, transform ≠ 5/3, non-zero origins, and `POC/COC/QCC/PPM/PPT/PLM/PLT`, `SOP/EPH` all return `CodecError::Unsupported` | Handle these categories out of band; they were never decoded correctly before. |

### `pure_jpegli` (T.81 Process 14 SV1)

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| Restart intervals | streams using restart intervals were **silently corrupted** | restart intervals supported, **row-aligned** per H.1.1 (DRI value = `rows × width`); mid-row restarts are illegal and rejected | Set `EncodeOptions { restart_interval_rows, .. }` (in rows, not samples). Decoding validates `Ri % width == 0`. |
| Options | `encode(pixels, w, h)` only | `EncodeOptions { predictor (1..=7, default 1), point_transform, restart_interval_rows, precision }` via `encode_with_options`; `encode` keeps predictor 1, no point transform, no restarts | Use `encode_with_options` for predictors 2–7, point transform, or restarts. |
| Point transform | wrong (`diff << pt` branch) | reduced-domain `P' = P − Pt`; property `decoded == (orig >> pt) << pt` | If you set a non-zero point transform, expect the low `pt` bits to be discarded (that is the definition of point transform). |
| UID truthfulness | n/a | the `.70` transfer syntax means predictor 1 specifically; registry encodes pin defaults so the emitted UID stays truthful | Non-default predictors/options are for direct codec-crate users, not the transfer-syntax-tagged registry path. |

## Workspace-wide

| Area | 1.x | 2.0 | How to migrate |
| --- | --- | --- | --- |
| Versions | all crates `1.0.0` | all crates `2.0.0` (`dicos`, `pure_jpegrle`, `pure_jpegls`, `pure_jpegli`, `pure_jpeg2k`) | Bump your dependency pins to `2.0`. |
| Fixture generator | shipped as a binary (`dicos-gen-luggage-fishtank`, run with `--bin`) | moved to an **example**: `crates/dicos/examples/gen-luggage-fishtank.rs` | Run with `cargo run -p dicos --example gen-luggage-fishtank -- --size 64,64,48 --out <path>` instead of `--bin dicos-gen-luggage-fishtank`. |
| Test data | `testdata/` was checked in (~48 MB) | curated samples under `testdata/` remain tracked (tests depend on `bag_ct.dcs`); only the generated `testdata/synthetic/` is gitignored | No action. Regenerate the synthetic fixture with the example above if desired; CI generates it before the test job. |
