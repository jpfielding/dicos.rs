# dicos

[![dicos total downloads](https://img.shields.io/crates/d/dicos)](https://crates.io/crates/dicos)
[![dicos recent downloads](https://img.shields.io/crates/dr/dicos)](https://crates.io/crates/dicos)
[![dicos dependent crates](https://img.shields.io/crates/dependents/dicos)](https://crates.io/crates/dicos/reverse_dependencies)
[GitHub dependents](https://github.com/jpfielding/dicos.rs/network/dependents?package_id=UGFja2FnZS02Nzc5NzQ4OTA1)

A Rust library and CLI toolkit for working with **DICOS** (Digital Imaging and Communications in Security) files. Provides reading, writing, codec support, and inspection of DICOS/DICOM files used in baggage scanning, cargo inspection, and personnel screening equipment.

Targets **NEMA IIC 1 v04-2023** compatibility and **v05-2026** support.
The public registry defines shared identifiers. Edition-specific required
attributes, conditional modules and value sets have not been fully verified.

## What is DICOS?

DICOS (Digital Imaging and Communications in Security) is a file format and communication standard for security screening equipment. It is based on the medical imaging standard DICOM (Digital Imaging and Communications in Medicine) but extended with security-specific modules for threat detection, automated decision-making, and object-of-interest classification.

DICOS is maintained by NEMA (National Electrical Manufacturers Association) and is used by TSA, customs agencies, and security screening vendors worldwide. Equipment such as X-ray baggage scanners, CT scanners, and personnel screening portals produce DICOS files.

Key differences from DICOM:

- **Group 4010** tags for Automated Threat Detection (ATD), threat ROIs, alarm decisions, and object-of-interest classification
- Security-specific SOP Classes (CT, DX, TDR, AIT)
- Screening workflow modules (itinerary, OOI owner, transport classification)

## File Structure

A DICOS file follows the DICOM Part 10 binary layout:

```
+--------------------------------------------+
|  128-byte preamble (zeros when unused)      |
+--------------------------------------------+
|  4 bytes: "DICM" magic number              |
+--------------------------------------------+
|  File Meta Information (Group 0002)         |
|    Always Explicit VR Little Endian         |
|    Contains: Transfer Syntax UID,           |
|              SOP Class UID, etc.            |
+--------------------------------------------+
|  Dataset Elements (Groups 0008-7FDF)        |
|    Encoded per the Transfer Syntax          |
|    Patient, Study, Series, Equipment,       |
|    Image Pixel, CT/DX params, ATD data...   |
+--------------------------------------------+
|  Pixel Data (7FE0,0010)                     |
|    Native: raw u16 pixel values             |
|    Encapsulated: compressed frame fragments  |
+--------------------------------------------+
```

Each data element is encoded as:

```
+---------+---------+--------+---------+
|  Group  | Element |   VR   |  Value  |
| (2 bytes)| (2 bytes)| (2 bytes)| (variable)|
+---------+---------+--------+---------+
```

## Checked file I/O

Use `parse_dicos(reader)?` to check the original
[Part 10 file metadata](https://dicom.nema.org/medical/dicom/current/output/chtml/part10/chapter_7.html)
before normalization. It checks the group length and boundary, tag order,
explicit VR headers, UID padding and presence of a supported transfer syntax.
In the body and each sequence item, the reader rejects duplicate or
out-of-order tags before insertion. It checks even value lengths, reserved
header bytes and delimiter placement and lengths. It rejects parse warnings.
Use `parse_dicos_with_limit(reader, bytes)?` to set the per-element
allocation limit.

Both readers support [PS3.5 sequence items](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_7.5.html)
with explicit or undefined lengths, independently of the enclosing
sequence length. A delimited item inside a fixed-length sequence must end
within that sequence.

Both `parse_dicos` and `write_dicos(&mut writer, &ds)?` call
`ds.validate_dicos_file()?`, which returns the registered storage class.
It checks identity, optional metadata including the private information
and creator UID pair, all registered public attributes, time zone offsets,
sequence value types, reserved groups, pixel storage, frame counts and
native frame sizes.

For attributes whose US or SS representation depends on pixel values,
checked file I/O uses the enclosing image's Pixel Representation when
present. A nested image has its own representation and frame numbering.
The [VOI LUT descriptor](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.2.html)
uses the range after modality transformation. Presentation LUT descriptors
use US, and integer mapping bounds for floating-point pixels use SS.

For inline images the checks cover [Image Pixel attributes](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.3.3.html),
including sample count, color plane layout, pixel representation and
High Bit equal to Bits Stored minus one. Checked reads validate Pixel
Data VR before normalization. Use `parse` for legacy high-bit alignment.
Encapsulated transfer syntaxes require top-level Pixel Data. A nested image
can be native or use the enclosing codec. Encapsulated Uncompressed frames
must have the exact unpadded length in memory.

Checked file I/O also applies the [PS3.5 §8.2 pixel attribute tables](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
for JPEG Baseline, Extended and Process 14, RLE, JPEG-LS, JPEG 2000 Part 1,
HTJ2K and JPEG XL. These checks cover precision, allocation, signedness,
photometric interpretation and planar configuration even without codec
features.

For RLE, checked I/O verifies the [Annex G](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_G.html)
segment count, offsets, per-segment padding, row boundaries and one-bit
sample padding without expanding the image. Use `parse` and the RLE decoder
for legacy files that pad only the entire frame.

For JPEG Baseline, Extended, Process 14 and JPEG-LS, checked I/O walks
each frame's markers and checks precision, dimensions, component IDs and
scan parameters. This includes deferred heights, JPEG-LS extended dimensions,
first-order prediction in every SV1 scan, and zero NEAR and point transform
for lossless JPEG-LS. Checked files require SOF1 for Extended. Use permissive
reads for older Extended files containing Baseline SOF0 frames.

For JPEG XL, checked I/O compares oriented dimensions, integer precision
and channel count with the dataset. It accepts raw codestreams and containers,
including ordered partial codestream boxes. It rejects animation, extra channels
and XYB encoding under the lossless UID. JPEG recompression requires a JPEG
reconstruction box. Only decoding can verify the reconstructed bytes.

For JPEG 2000 Part 1 and HTJ2K, each raw SIZ header must agree
with the transfer syntax, image dimensions, component count, precision and
signedness. Checked I/O walks tile-part headers and verifies the effective
color transform against Photometric Interpretation. Lossless-only syntaxes
require reversible wavelets and no quantization. These checks cannot detect
discarded coding passes. For Part 2, each collection’s grid must match the image dimensions.
The CBD marker supplies the reconstructed component count, precision and
signedness, which can differ from those of the coded inputs in SIZ.
Checked I/O resolves the Annex J transform order and tile overrides.
It rejects irreversible component transforms under the lossless-only UID
and custom wavelet kernels under either Part 2 UID. The base checks do
not verify transform array coefficients or reconstruct the samples.
Use permissive reads for Part 1 images wrapped in a JP2 file.
Validation does not decode compressed frames or
check edition-specific required modules. The writer recomputes the group
length and uses the same transfer syntax normalization as `write`.

For recovery, `parse_with_warnings` and `parse` accept older files such as
the five repository DCS samples that omit the leading `(0002,0000)` group
length. Validating an already parsed dataset cannot detect all original
file defects because the compatibility reader can infer missing metadata.

## Standard data dictionary

The built-in [PS3.6 2026e registry](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html)
covers 5,219 exact addresses and 88 repeating patterns from Tables 6-1
through 9-1. Four retired addresses with no assigned VR are omitted.
The static Rust table needs no runtime files. Use `Tag::new` for addresses
without a named Rust constant.

Use `ds.validate_standard_attributes()?` to check the public fields of a
DICOM or DICOS dataset without requiring a Part 10 file or a DICOS storage
class. It checks the declared VR, Rust value type, multiplicity and text
syntax recursively, including public fields inside private sequences.
It accepts empty values, skips unknown and private tags, and reports the
first error with its zero-based item path. It does not enforce IOD-specific
required fields or choose between alternative VRs based on image context.

For example, Pixel Spacing must contain two decimal strings when populated.
Person Name allows up to three component groups of at most five components
each. URI checks cover the character repertoire and percent escapes.
Checked file reads also examine padding before trimming text. To inspect
older files with invalid metadata, use `parse` and call the validator
separately so you can retain the dataset when validation fails.

```rust
use dicos::{Tag, Vr};

let sequence = Tag::new(0x0048, 0x021A);
assert_eq!(sequence.name(), "PlanePositionSlideSequence");
assert_eq!(sequence.implicit_vr(false), Some(Vr::SQ));
let files = Tag::new(0x0004, 0x1500);
let count = files.value_multiplicity(Vr::CS).unwrap();
assert!(count.allows(8));
assert!(!count.allows(9));
```

`implicit_vr` takes the enclosing image's pixel signedness. The reader
resolves ambiguous words after reading the enclosing dataset, including
attributes that precede Pixel Representation. Exact tags take priority
over retired patterns, and odd groups keep their private semantics.

Populated OF, OD, OL and OV arrays decode to `Value::F32s`, `F64s`,
`U32s` and `U64s`, even for a single word. Use `Dataset::get_f32s`,
`get_f64s`, `get_u32s` and `get_u64s` to borrow the samples. Code that
used `get_bytes` for OF, OD or OL should switch to these accessors.
Each array counts as one value. SV and UV count individual integers,
and `get_i64` and `get_u64` return `None` for multiple values.

`value_multiplicity` returns `None` for an unknown tag or an unregistered
VR. The count applies to a populated element. A sequence counts as one
value regardless of its item count. The registry does not determine which
attributes an individual storage class requires.

## Private vendor attributes

Address a vendor value by odd group, creator name and byte offset.
The block number may differ across files and even between items of the
same sequence. Call the methods on the dataset or item that owns the value.

```rust
use dicos::{Dataset, Value, Vr};

let mut ds = Dataset::new();
let key = ds.put_private(0x0029, "EXAMPLE", 0x12, Vr::US, Value::U16(42))?;
let value = ds.get_private(0x0029, "EXAMPLE", 0x12)?.unwrap();
assert_eq!(value.tag, key);
assert_eq!(value.value.as_u16(), Some(42));
# Ok::<(), dicos::DicosError>(())
```

`put_private` reuses the creator's block or reserves a free one. It skips
blocks containing orphaned values. `get_private` returns `Ok(None)` for a
missing creator or value. Both reject ambiguous matches. Checked file I/O
verifies [private creator reservations](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_7.8.html)
in each dataset independently.

An implicit-VR file can describe its private fields in the
[Private Data Element Characteristics Sequence](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.html)
at `(0008,0300)`. The reader uses the instance's definitions to decode
numbers, text, attribute pointers and fixed-length private sequences.
It resolves the creator in each item before interpreting the value.
Unknown scalars remain opaque bytes. Explicit VRs take precedence on read
except for oversized UN values with a known short VR (see below).

Checked file I/O rejects conflicting definitions, mismatched VRs, invalid
value counts and sequence item counts outside the declared range. A
definition may describe an absent field. Block identification status and
action lists are validated as metadata. Reading or writing a dataset does
not apply the recommended de-identification actions.

## Supported Modalities

`Dataset::dicos_storage()` identifies the seven DICOS classes in the
[PS3.6 UID registry](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_A.html).
The result identifies the declared class without validating the instance.

Use `set_dicos_identity` with your own SOP Instance UID and Implementation
Class UID to set both copies of the class and instance identifiers and
the [File Meta Information version](https://dicom.nema.org/medical/dicom/current/output/chtml/part10/chapter_7.html).
The method preserves the existing transfer syntax and defaults to Explicit
VR Little Endian when absent. Changing the implementation clears its old
version name. The writer computes the group length on output.

```rust
use dicos::{Dataset, DicosError, DicosStorage};

fn prepare_ct(ds: &mut Dataset, instance: &str, implementation: &str) -> Result<(), DicosError> {
    ds.set_dicos_identity(DicosStorage::Ct, instance, implementation)?;
    ds.validate_dicos_identity()?;
    Ok(())
}
```

`validate_dicos_identity` checks the in-memory version, single-valued UIDs,
[UID encoding rules](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_9.html),
agreement between metadata and dataset, and the registered storage class.
Parsing remains permissive. The reader can infer a missing transfer syntax,
so this check cannot prove that the original file contained every required
element. UID ownership, global uniqueness and edition-specific IOD validation
are outside its scope.

Use `ds.put_dicos_attribute(tag, value)?` to infer the registered VR and
check a field before replacing it. A failed update leaves the dataset
unchanged. The check includes nested DICOS fields in the supplied sequence.
Use `tag.dicos_vr()` to look up the VR without inserting a value.

```rust
use dicos::{tag, Dataset, Value};

let mut ds = Dataset::new();
ds.put_dicos_attribute(tag::SOURCE_POSITION, Value::F32s(vec![1., 2., 3.]))?;
ds.put_dicos_attribute(tag::BELT_HEIGHT, Value::F32(0.75))?;
assert_eq!(ds.get_f32s(tag::SOURCE_POSITION), Some([1., 2., 3.].as_slice()));
assert_eq!(ds.get_f32(tag::BELT_HEIGHT), Some(0.75));

let orientation = [1., 0., 0., 0., 1., 0.];
ds.set_prcs_to_rcs_orientation(orientation)?;
ds.set_image_scale_representation(0.5)?;
assert_eq!(ds.prcs_to_rcs_orientation()?, Some(orientation));
assert_eq!(ds.image_scale_representation()?, Some(0.5));
# Ok::<(), dicos::DicosError>(())
```

The orientation and scale setters format finite numbers to fit the 16-byte
decimal string limit. The getters return `Ok(None)` for missing fields and
an error for malformed numeric values. Orientation components stay in
stored order. Use `get_bytes` to borrow raw calibration or bitmap data,
including any padding.

Call `ds.validate_dicos_attributes()?` separately to check the 88 registered
DICOS fields present in a dataset and its nested sequence items. This
uses the value representations and multiplicities in
[PS3.6 Table 6-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html).
It checks the Rust value variant, [string syntax and length](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.2.html)
and [number of values](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.4.html).
For example, `SOURCE_POSITION` takes three floats and `PRCS_TO_RCS_ORIENTATION`
takes six decimal strings. A sequence counts as one value regardless of
its item count. Errors include the offending tag and zero-based item path.

This check accepts empty fields and ignores unknown tags. It does not require
a particular storage class or DICOS version, enforce defined terms, check the
historical leap-second schedule or establish that required modules are present.
Supply decoded text and typed numeric values. Raw undecoded bytes for nonempty
text or numeric fields fail the check. The generic `parse` and `write` functions skip
these checks for compatibility with [historical files](../../MIGRATION.md#group-4010-dictionary-corrections).

| Modality | Description | SOP Class UID |
|----------|-------------|---------------|
| **CT** | Computed Tomography | `1.2.840.10008.5.1.4.1.1.501.1` |
| **DX** | Digital X-Ray for presentation | `1.2.840.10008.5.1.4.1.1.501.2.1` |
| **DX** | Digital X-Ray for processing | `1.2.840.10008.5.1.4.1.1.501.2.2` |
| **TDR** | Threat Detection Report | `1.2.840.10008.5.1.4.1.1.501.3` |
| **AIT** | 2D Advanced Imaging Technology | `1.2.840.10008.5.1.4.1.1.501.4` |
| **AIT** | 3D Advanced Imaging Technology | `1.2.840.10008.5.1.4.1.1.501.5` |
| **QR** | Quadrupole Resonance | `1.2.840.10008.5.1.4.1.1.501.6` |

**CT** -- 3D volume data from baggage/cargo CT scanners. Multi-frame images with slice position and orientation metadata. Typical bit depth is 16-bit unsigned.

```rust
use dicos::{reader, tag};

let ds = reader::parse(std::fs::File::open("ct_volume.dcs")?)?;
assert_eq!(ds.modality(), "CT");
println!("Slices: {}", ds.number_of_frames());
println!("Dimensions: {}x{}", ds.columns(), ds.rows());
```

**DX** -- 2D projection images from X-ray line scanners. May include multi-energy views (low/high energy) for material discrimination.

```rust
let ds = reader::parse(std::fs::File::open("xray_scan.dcs")?)?;
assert_eq!(ds.modality(), "DX");
println!("Image: {}x{} @ {} bits",
    ds.columns(), ds.rows(), ds.bits_allocated());
```

**TDR** -- Threat Detection Reports containing automated threat detection results. No pixel data; instead contains sequences of threat ROIs, alarm decisions, and confidence scores.

```rust
use dicos::{reader, tag, types::Value};

let ds = reader::parse(std::fs::File::open("threat_report.dcs")?)?;
if let Some(decision) = ds.get_string(tag::ALARM_DECISION) {
    println!("Alarm: {decision}");
}
if let Some(items) = ds.get_sequence(tag::THREAT_SEQUENCE) {
    println!("{} entries", items.len());
}
```

**AIT** -- Personnel screening images from full-body scanners (e.g., millimeter wave). Typically single-frame grayscale images.

## References between instances

Use `SopReference` for the [SOP Instance Reference Macro](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_10.8.html)
and its [image selectors](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_10.3.html).
Frame numbers start at **1** on the wire. Pixel accessors start at **0**.

```rust
use dicos::{Dataset, DicosError, SopReference};

fn source_item(source: &Dataset, frame: u32) -> Result<Dataset, DicosError> {
    let mut reference = SopReference::from_target(source)?;
    reference.frame_numbers.push(frame);
    reference.validate_target(source)?;
    let mut item = Dataset::new();
    item.set_sop_reference(&reference)?;
    Ok(item)
}
```

Read an existing sequence item with `item.sop_reference()?`. The reference
borrows both UIDs and preserves frame and segment order. Empty lists omit
the corresponding selectors. Updating an item preserves other attributes,
including purpose codes. `validate_target` checks the dataset UIDs, declared
frame count and segment membership. It does not fetch files, decode pixels
or check which reference sequences a specific storage class requires.

Use `ds.source_image_references()?` for the ordered
[Source Image Sequence](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.4.html).
It checks the reference identifiers and selectors, any purpose code and
the two source orientation values required for `REORIENTED_ONLY`.
An absent sequence returns an empty list. Checked file I/O applies these
checks to the top-level sequence and validates each Derivation Code Sequence
item. Use `parse` to inspect files that place ordinary SOP UIDs where
Referenced SOP UIDs are required.

### Frame derivation history

`ds.frame_derivations(frame)?` borrows the shared or per-frame
[Derivation Image Sequence](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html#sect_C.7.6.16.2.6).
The frame index is zero-based. `None` means the group is absent, while
`Some(&[])` means the sequence is explicitly empty. Inside each item,
`item.source_image_references()?` returns the recorded sources in order.
Referenced frame numbers remain one-based.

```rust
use dicos::{Dataset, DicosError};

fn print_sources(ds: &Dataset, frame: usize) -> Result<(), DicosError> {
    for step in ds.frame_derivations(frame)?.unwrap_or_default() {
        for source in step.source_image_references()? {
            println!("{} {:?}", source.instance_uid, source.frame_numbers);
        }
    }
    Ok(())
}
```

After setting pixels, call `set_frame_derivations` with one list of items
per stored frame. The setter validates all lists before changing the dataset,
shares identical lists and preserves other functional groups. Each item
requires a Source Image Sequence, which may be empty. Derivation codes
and a single purpose code per source are required except for legacy
converted enhanced CT, MR and PET. Checked file I/O applies these rules
when the group is present. The storage class determines whether the
group itself is required.

### References grouped by study and series

For objects that use the [Common Instance Reference Module](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.2.html),
`ds.common_instance_references()?` returns whole-instance references from
the current study first, then from other studies. Each reference borrows
the study, series, SOP class and SOP instance UIDs. Use
`reference.validate_target(&source)?` to compare all four identifiers.

```rust
use dicos::{CommonInstanceReference, Dataset, DicosError};

fn index_sources(output: &mut Dataset, sources: &[Dataset]) -> Result<(), DicosError> {
    let refs = sources.iter()
        .map(CommonInstanceReference::from_target)
        .collect::<Result<Vec<_>, _>>()?;
    output.set_common_instance_references(&refs)
}
```

Set the output Study Instance UID before adding references. The setter
replaces both reference sequences and their item metadata. It groups
studies and series in UID order, keeps the first occurrence of each
instance within its series, and rejects conflicting UID assignments
before changing the dataset. An empty slice removes both sequences.
Frame and segment selectors stay on the original image references.
The caller chooses which instances to include. Other modules can use
Referenced Series Sequence differently, so these checks are opt-in.

## Frame extraction

Use `Dataset::extract_frames` to create an instance from selected inline
frames following [PS3.4 Y.3.3](https://dicom.nema.org/medical/dicom/current/output/chtml/part04/sect_Y.3.3.html).
Supply a fresh SOP Instance UID and the extracting equipment's manufacturer.

```rust
use dicos::{Dataset, DicosError, FrameSelection};

fn clip(source: &Dataset, new_uid: &str, manufacturer: &str) -> Result<Dataset, DicosError> {
    source.extract_frames(FrameSelection::Simple(&[1, 3, 5]), new_uid, manufacturer)
}
```

The result keeps the class, study and series and appends extraction and
equipment history. Complete codestreams are copied byte for byte. With
`jpeg2k`, the extractor decodes each partially selected JPEG 2000 Part 2
collection once and reversibly encodes the selected planes. This preserves
the reconstructed samples, including those from lossy sources. Monochrome,
RGB and YBR_FULL retain their photometric interpretation. For Annex J inputs
labeled YBR_RCT or YBR_ICT, partial extraction writes reconstructed RGB
because the encoder does not apply a Part 1 color transform. Without
`jpeg2k`, select whole collections only.

Per-frame functional groups, separate overlays, extended offsets and cine
timing follow the selection. The extractor renumbers the representative
frame and [frames of interest](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.9.html),
keeping repeated annotations and their types and descriptions in source
order. Start and Stop Trim follow the first and last selected frames
inside the display interval. If none remain, both trims are omitted.

Use `representative_frame_index()?` and `set_representative_frame_index(Some(index))?`
to read and set the representative frame. Pass `None` to clear it.
`frames_of_interest()?` returns an iterator of `FrameOfInterest` values with
a zero-based `index` and optional borrowed `description` and `kind` strings.
`set_frames_of_interest(&entries)?` replaces the list, retaining empty label
positions. An empty slice clears the list. Both APIs use stored frame order,
independent of display trim. The on-disk US fields can address the first
65,535 frames. Checked file I/O rejects out-of-range frame numbers and
mismatched annotation counts.

Extraction subsets all six [Secondary Capture ordering vectors](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.6.4.html)
alongside the pixels, including vectors outside the Frame Increment Pointer.
Multiple pointers retain their order when irregular sampling changes Frame
Time to Frame Time Vector. A missing target or conflicting timing pointers
cause an error.

For an RT Dose grid, extraction moves Image Position (Patient) to the
first selected plane and writes relative offsets. A single extracted plane
omits Number of Frames, Frame Increment Pointer and Grid Frame Offset Vector.

The extractor accepts compressed OW input from recovery reads and writes
OB. Checked input validation still requires OB for compressed frames.

Review IOD-specific frame relationships before use. The extractor drops
private attributes, signatures, the thumbnail and concatenation membership.
Separate embedded overlays first. Unsupported frame increment pointers return errors.

For a subset of a `TILED_FULL` slide or tiled segmentation, extraction
writes `TILED_SPARSE` with explicit matrix positions, slide coordinates,
and applicable optical paths or segment numbers. This includes extracting
a whole concatenation part. The extractor uses the frame offset in the
original grid and requires shared pixel measures. Existing explicit
dimension indices are preserved. Newly inferred indices use a separate
dimension organization derived from the new instance UID. Unknown
dimensions without explicit indices return an error.

`ds.frame_extractions()?` reads the ordered source UIDs and selectors in the
[Frame Extraction Module](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.3.html).
`derived.set_frame_extraction(&source, selection)?` copies the source history
and adds one step. Give the derived dataset a new SOP Instance UID first.
This updates metadata only. The caller handles pixel data, functional groups,
equipment, timing and other references in the derived instance.

`FrameSelection::Simple` and `Calculated` use one-based frame numbers.
`indices` lazily returns zero-based indices for the pixel accessors. The
[PS3.4 Y.3.2](https://dicom.nema.org/medical/dicom/current/output/chtml/part04/sect_Y.3.2.html)
example selects frames 2, 5, 8, 12, 17 and 22.

```rust
use dicos::FrameSelection;

let selection = FrameSelection::Calculated(&[[2, 9, 3], [12, u32::MAX, 5]]);
let indices = selection.indices(25, None)?.collect::<Vec<_>>();
assert_eq!(indices, [1, 4, 7, 11, 16, 21]);
# Ok::<(), dicos::DicosError>(())
```

Use `ds.frame_times_ms()?` to read frame start times relative to Content
Time in storage order. It returns `None` when the Frame Increment Pointer
does not select cine timing. Fixed intervals use constant space.
`ds.display_frame_range()?` converts the optional one-based, inclusive
Start and Stop Trim values to a zero-based Rust range. Use
`ds.set_display_frame_range(1..5)?` to display frames 2 through 5. Trimming affects
display only. It leaves stored pixels and frame numbering unchanged.

After setting the frames, use `set_frame_time_ms(delay, interval)` for
uniform spacing or `set_frame_time_vector_ms(delay, &increments)` for
variable spacing. All arguments are milliseconds. For example, a delay
of 10 with increments `[0, 25, 40]` gives start times of 10, 35 and 75.
Switching timing modes replaces the timing pointer in place, preserving
the order of other secondary capture vectors. Checked file I/O validates
pointer targets, selected timing values and display bounds.

With a history item, `step.source_indices(&source)?` verifies the source
UID and reads its frame count. A `TimeRange` includes both endpoints,
in seconds relative to Content Time. Selection preserves storage order
even when timestamps are out of order.

- A [Cine Module](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.5.html)
  Frame Increment Pointer selects Frame Time or Frame Time Vector. An
  absent Frame Delay defaults to zero.
- If the pointer is absent or points to Per-frame Functional Groups,
  extraction reads Frame Reference DateTime from every Frame Content
  item. It requires Content Date and Content Time, with all timestamps
  specified through seconds. Explicit DT offsets override the instance
  timezone. Without an instance timezone all times must be local. The
  calculation uses integer microseconds and 24-hour days. It rejects
  explicit leap seconds.
- For caller-supplied times, use `selection.indices(count, Some(&times))`
  with one timestamp per source frame.

## Pixel padding

`ds.pixel_padding()?` returns optional [stored padding](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.5.html#sect_C.7.5.1.1.2).
Compare padding against the original signed or unsigned samples before
applying modality, real-world or display transforms. Frame readers keep
the padding samples. Ranges include both endpoints.

```rust
use dicos::{Dataset, GrayImage, PixelPadding, transfer};

let mut ds = Dataset::new();
let image = GrayImage::new(3, 2, -2048i16);
ds.set_signed_gray_frames(&[image], 12, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
let pad = PixelPadding::Integer { value: -2048, limit: Some(-2000) };
ds.set_pixel_padding(Some(pad)).unwrap();
assert_eq!(ds.pixel_padding().unwrap(), Some(pad));
ds.set_pixel_padding(None).unwrap();
```

Integer padding uses US or SS according to Pixel Representation. For
MONOCHROME1 the value is the higher endpoint. MONOCHROME2 and PALETTE
COLOR use the lower endpoint. Use `limit: None` for one integer.
[Float](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.24.html)
and [DoubleFloat](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.25.html)
require both endpoints, including for a single value. NaNs and infinities
are preserved. Use `is_nan()` when comparing NaNs.

## Modality values

`ds.modality_frame(index)?` returns a `GrayImage<f64>` in modality units.
It decodes the stored integer samples, interprets their signedness and
applies the [Modality LUT or linear rescale](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.html).
It handles shared and per-frame [Pixel Value Transformation groups](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html#sect_C.7.6.16.2.9).
Use `ds.modality_transform(index)?` to inspect the mapping and its units.
Missing transforms give identity. Incomplete numeric pairs and conflicting
sources return errors. Padding samples remain in the image. Windowing,
polarity inversion and Real World Value Mapping are separate operations.

```rust
use dicos::{Dataset, GrayImage, ModalityTransform, Rescale, transfer};

let mut ds = Dataset::new();
let frame = GrayImage::from_data(2, 1, vec![0, 1024]).unwrap();
ds.set_gray_frames(&[frame], 12, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
let scale = Rescale { slope: 1.0, intercept: -1024.0, units: Some("HU".into()) };
ds.set_modality_transform(&ModalityTransform::Rescale(scale)).unwrap();
assert_eq!(ds.modality_frame(0).unwrap().data(), &[-1024.0, 0.0]);
assert_eq!(ds.gray_frame(0).unwrap().data(), &[0, 1024]);
```

Set classic transforms with `set_modality_transform`. Use
`ModalityTransform::Identity` to clear a classic transform. The reader
accepts omitted rescale units on historical images. Supply units when
writing. For a `ModalityLut`, the first mapped input follows Pixel
Representation. Output entries are unsigned 8- or 16-bit values.
Inputs outside the table use the nearest endpoint. The writer packs
8-bit entries into OW and encodes 65,536 entries with a zero count.

Use `set_frame_rescales(&scales)` for enhanced images after setting the
frames. Supply one mapping per stored frame. A constant mapping can be
shared. Changing a shared mapping to different per-frame values preserves
other attributes in its sequence item. Decimal values may be rounded to
fit the 16-byte DS limit.

## Real-world values

`ds.real_world_mappings(frame)?` returns the [real-world mappings](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html#sect_C.7.6.16.2.11)
in sequence order. Inspect the label, coded units and inclusive input range
before choosing an alternative. Several mappings can cover the same inputs.
An empty list means the frame has no mapping.

`ds.real_world_frame(frame, index)?` applies the selected mapping directly
to stored monochrome samples. Both indices are zero-based. Integer images
support linear conversions and lookup tables. Float and double float images
support linear conversions. Out-of-range samples yield NaN in the image
and `None` from `RealWorldMapping::apply`.

Use `set_frame_real_world_mappings(&[&first, &second])` for two frames,
each with its own list of alternatives. Identical lists share one functional
group. Use `set_real_world_mappings(&alternatives)` for an IOD that permits
the top-level sequence. Both setters replace entire mapping items, writing
basic unit codes and copying supplied quantity definition items. They do
not validate terminology or quantity templates.

New float mappings use double-precision bounds. Readers also accept signed
integer bounds and legacy unsigned values up to 32767 on float images.
Explicit VR tables above 8191 entries use [UN with little-endian values](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.2.2.html).

## Grayscale windows and VOI tables

`ds.voi_transforms(index)?` lists the frame's [VOI alternatives](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.2.html).
It returns windows first, then lookup tables, preserving order within each
group. An empty list means the image supplies no preset. Choose one
alternative or supply a window directly.

```rust
use dicos::{Dataset, GrayImage, VoiTransform, transfer};

let mut ds = Dataset::new();
let image = GrayImage::from_data(3, 1, vec![0, 128, 255]).unwrap();
ds.set_gray_frames(&[image], 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
ds.set_voi_transforms(&[VoiTransform::window(128.0, 256.0)]).unwrap();
let choices = ds.voi_transforms(0).unwrap();
let output = ds.voi_frame(0, &choices[0]).unwrap();
assert_eq!(output.data(), &[0.0, 128.0 / 255.0, 1.0]);
```

`voi_frame` applies the modality transform to integer samples first.
Native float and double frames supply values directly. The result is a
`GrayImage<f64>` in 0..=1 with NaNs preserved, before MONOCHROME1
inversion or a Presentation LUT. To reuse decoded modality samples,
call `choice.apply(image.data_mut())?` in place.

Set the modality transform before writing tables. The first mapped input
uses the signedness of the modality output. Image tables have unsigned
8- or 16-bit entries. Fractional indices use the lower entry and values
outside the table use the nearest endpoint.

Windows in one list share a `WindowFunction` (Linear, LinearExact or
Sigmoid). Use `set_voi_transforms(&[])` to clear classic presets.
For enhanced images, use `set_frame_voi_transforms` with one nonempty
list per frame. Identical lists can share a [Frame VOI LUT group](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html#sect_C.7.6.16.2.10).

## Grayscale presentation

`ds.presentation_frame(index, choice)?` returns a `GrayImage<f64>` of
normalized P-Values before device calibration. The [softcopy presentation
transform](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.6.html)
maps the full output range of the preceding step. An explicit IDENTITY,
INVERSE or lookup table determines polarity. With no explicit transform,
MONOCHROME1 inverts and MONOCHROME2 preserves the values.

```rust
use dicos::{Dataset, GrayImage, VoiTransform, transfer};

let mut ds = Dataset::new();
let frame = GrayImage::from_data(3, 1, vec![0, 128, 255]).unwrap();
ds.set_gray_frames(&[frame], 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
let window = VoiTransform::window(128.0, 1.0);
let image = ds.presentation_frame(0, Some(&window)).unwrap();
assert_eq!(image.data(), &[0.0, 1.0, 1.0]);
```

Passing `None` skips VOI presets and scales the entire declared integer
modality range, even when a frame uses only part of it. Floating-point
frames require a VOI transform. NaNs remain NaNs.

Read a transform with `presentation_transform()` and apply it directly to
normalized values with `transform.apply(&mut samples)?`. This also allows
a separate presentation state to supply the transform. Tables have 1 to
65,536 unsigned entries of 8 through 16 bits. Fractional indices use the
lower entry. Write a transform with `set_presentation_transform(Some(&transform))`
or remove it with `set_presentation_transform(None)`. These operations
cover the softcopy LUT module only. They do not select referenced images,
apply annotations or implement print optical density.

## Integer monochrome frames

`Dataset::gray_frame(index)` returns a `GrayImage<u16>` for binary, 8-bit
and 16-bit storage. Use `gray32_frame(index)` for a `GrayImage<u32>` with
24- or 32-bit storage and `gray64_frame(index)` for a `GrayImage<u64>` with
40-, 48-, 56- or 64-bit storage. Native grayscale samples respect Bits Stored
and legacy High Bit alignment. Signed values are sign-extended. Cast them to
`i16`, `i32` or `i64` respectively to interpret the sign. No rescaling, windowing or MONOCHROME1
inversion is applied.

For 8- and 16-bit allocations, JPEG Lossless, JPEG-LS and JPEG 2000
use the frame's precision for sample values and YBR chroma centering
when Bits Stored or High Bit disagree. Precision must fit Bits Allocated.
For right-aligned signed JPEG Lossless and lossless JPEG-LS, a frame
that encodes all allocated bits uses Bits Stored for sign extension.
This handles DCMTK true-lossless streams with 12-bit samples in 16-bit
words. Otherwise the sign bit comes from the encoded precision, even
when an older file marks the JPEG 2000 component unsigned. For the reverse
mismatch, only full 16-bit monochrome JPEG 2000 Part 1 words are accepted.
The decoder preserves their bit patterns. Wider JPEG 2000 allocations require
matching precision, sign and High Bit. See [DICOM PS3.5 §8.2](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html).

Two legacy monochrome layouts decode into 16-bit words without changing
the dataset tags. JPEG Extended accepts 12/12/11 for Bits Allocated,
Bits Stored and High Bit with a 12-bit frame. Lossless JPEG 2000 accepts
65535/65535/65534 only for a single unsigned 16-bit component.

```rust
use dicos::{Dataset, GrayImage, transfer};

let mut ds = Dataset::new();
let frame = GrayImage::from_data(2, 1, vec![-2048_i16, 2047]).unwrap();
ds.set_signed_gray_frames(&[frame], 12, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
assert_eq!(ds.gray_frame(0).unwrap().pixel(0, 0) as i16, -2048);
```

`set_gray_frames` and `set_signed_gray_frames` take a stored precision
of 1–16 bits. One bit selects packed binary storage for native, DEFLATE
and RLE. JPEG Lossless and lossless JPEG-LS support 2–16 bits.
For 32-bit samples use
`set_gray32_frames` or `set_signed_gray32_frames`. All four setters
support Explicit VR Little Endian, Encapsulated Uncompressed, whole-dataset and per-frame DEFLATE,
RLE with the `rle` feature and lossless JPEG 2000 with `jpeg2k`.
JPEG 2000 allocates at least 8 bits even for one-bit samples.

For 17–24 stored bits use `set_gray24_frames`, `set_signed_gray24_frames`
or `set_rgb24_frames` with the frames, stored precision and transfer syntax
UID. These setters accept Explicit VR Little Endian, Encapsulated Uncompressed,
both DEFLATE syntaxes, and the lossless JPEG 2000, HTJ2K and JPEG XL syntaxes
with their codec features. Each sample occupies three bytes in native storage.
For any precision from 17 through 32 bits, use
`set_gray32_frames_with_precision`, `set_signed_gray32_frames_with_precision`
or `set_rgb32_frames_with_precision`. These choose a 24- or 32-bit allocation
and retain the declared Bits Stored. The four-plane RLE extension accepts
25–32 stored bits. JPEG XL stops at 24 bits.

For 64-bit integers, use `set_gray64_frames`, `set_signed_gray64_frames` or
`set_rgb64_frames`. Their `_with_precision` variants take 33–64 stored bits
and round the allocation up to whole bytes. These setters accept Explicit VR
Little Endian, Deflated Explicit VR Little Endian, Encapsulated Uncompressed
and Deflated Image Frame without optional codecs. Use the integer readers for
exact values. Conversion to `f64` in `modality_frame` can round magnitudes
above 2^53. Check the target IOD's allowed precisions before writing.

Native frames follow [PS3.5 §8.1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_8.html)
and [Annex D](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_D.html).
Odd-length frames share a word boundary and only the complete value is
padded. In memory, `PixelData::Native` holds each sample in whole `u16`
words, low word first. For 24-, 40- and 56-bit allocations the upper byte
of each sample's last word is zero.

For JPEG Lossless SV1, the reader also accepts a legacy defined-length
OB Pixel Data value containing an offset table, fragments and a final
sequence delimiter. The writer uses standard undefined-length encapsulation.

With `jpegli`, pass `JpegLosslessEncodeOptions` to
`set_jpeg_lossless_gray_frames` or `set_signed_jpeg_lossless_gray_frames`.
Predictor 1 selects the [SV1 transfer syntax](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
(`.70`). Predictors 2–7 select general Process 14 (`.57`). A point transform
is accepted only when every bit it removes is already zero in every frame.
Set `optimize_huffman = true` to build Huffman tables from each scan in
an extra pass. The encoder considers every way to share tables among
the components in a scan. The default uses a fixed table.
The same options control restarts, deferred height and separate color scans
in `set_jpeg_lossless_rgb_frames` and `set_jpeg_lossless_ybr_frames`.
The default `color_marker` writes JFIF for grayscale and omits color markers
for RGB and YBR. Use `JpegLosslessColorMarker::None` to omit both APP0 and
APP14. For direct RGB use `JpegLosslessColorMarker::Adobe(Default::default())`.
YBR accepts JFIF or Adobe transform 1. Frame and native plane setters reject
markers that conflict with the selected color model.
Use `opts.add_marker(0xfe, b"sensor 2")?` for a comment or
`opts.add_icc_profile(&profile)?` for an embedded profile in every frame.
These options leave the dataset ICC Profile attribute unchanged.
Read embedded bytes with `ds.jpeg_icc_profile(frame_index)?`.
Set `scans` to a list of `JpegLosslessScanSpec` entries to mix single-channel
and interleaved scans with independent settings. Each channel must appear
once. Component indices start at zero and increase within each scan.
The writer checks discarded bits per channel and selects SV1 only when
all scans use predictor 1. Grayscale and color decoders enforce that
[SV1 requirement](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_10.2.html)
in each scan. Signature sniffing returns general Process 14
because the SOF3 header does not specify the predictors.

Use `jpeg_lossless_frame(index)?` for native Process 14 planes in frame
order. It checks the frame header against the dataset and preserves component
identifiers, sampling factors, precision and scan settings. Signed samples
remain two’s-complement codes. No palette or color conversion is applied.
For a truncated entropy scan, `ds.jpeg_lossless_preview(index)?` returns
native planes and a validity mask for each plane. Check `incomplete` and
`valid` before using the samples. The decoder leaves missing samples at
zero and never continues into the next frame. A damaged interval can
resume at the next correctly numbered JPEG restart marker. Invalid
headers and out-of-order restart markers still fail.

Use `ds.rgb_frame_dcmtk_planar(index)?` only for multiframe color JPEGs
affected by DCMTK's legacy color-by-plane bug (`dcmdjpeg +wp`). It reads
up to three source frames to reconstruct the requested frame. Applying it
to ordinary images mixes unrelated frames.

For known faulty 16-bit encoders, set `predictor_overflow` or `cornell`
on `JpegLosslessDecodeOptions::default()` and pass it to
`ds.jpeg_lossless_frame_with_options(index, &options)?`. These correspond
to DCMTK `+w6` and `+wc` and can change valid samples. SV1 header checks
still apply. Ordinary frame reads leave both options disabled.

For abbreviated Process 14 data, install the matching standalone table
stream with `JpegLosslessHuffmanTables::install` and call
`ds.jpeg_lossless_frame_with_tables(index, &tables)?`. This recovers one
frame without changing the dataset or retained tables. Checked DICOS
files require each JPEG frame to supply its own referenced tables.

For Baseline, Extended and Process 14 frames, including SV1, use
`ds.embed_jpeg_tables(index, &table_stream)?` to insert matching Huffman
and quantization tables without recompressing pixels. Supply a standalone
SOI–EOI table stream for that frame. Frame-local definitions take precedence.
The operation checks header structure only. Incorrect table values can
change decoded pixels. A failed repair leaves the dataset unchanged.

For sampled color, pass one array of three `JpegLosslessComponent` values
per frame to `set_jpeg_lossless_rgb_planes` or `set_jpeg_lossless_ybr_planes`.
Supply the reference width and height. A 5 × 3 frame with sampling factors
(2, 2), (1, 1), (1, 1) takes planes of 15, 6 and 6 samples respectively.

With `jpegls`, pass `JpegLsEncodeOptions` with an explicit precision to
`set_jpegls_gray_frames` or `set_signed_jpegls_gray_frames`. The effective
scan settings select [lossless or near-lossless JPEG-LS](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.3.html).
To defer height until after the first scan, set either `defer_height`
for a DNL marker or `defer_height_lse` for extended dimensions in an LSE
marker. Checked I/O accepts both forms when the final dimensions match
Rows and Columns.

For signed samples, the encoder reserves a margin of `NEAR << point_transform`
at each end of the signed range to prevent a reconstruction crossing the
sign bit. For example, 8-bit signed samples with NEAR 3 and no shift must
be between −125 and 124 inclusive. The setter returns an error without
changing the dataset if any sample falls outside that range.

For native 32-bit OW data, the reader follows [PS3.5 §8.2](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
and applies byte order within each 16-bit word. A few retired big-endian
files, including pydicom's `rtdose_expb.dcm`, instead reverse each complete
32-bit sample. For a confirmed file of this kind, call
`ds.swap_32bit_pixel_words()?` once after parsing and before reading or
rewriting pixels. Applying it twice restores the original word order.

### RLE conversion

With `rle` enabled, `ds.compress_rle()?` converts existing native frames to
RLE. `ds.decompress_rle()?` restores native Explicit VR Little Endian.
Both preserve palette indices, YBR components, planar configuration and
signed pixel patterns. They leave the dataset unchanged on error.
[PS3.5 Table 8.2.2-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.2.html)
specifies 1-, 8- and 16-bit monochrome and 8- or 16-bit color.
The 32-bit RLE paths are compatibility extensions for files such as
pydicom's RT Dose examples. Use `parse` and `write` for these files.
Checked file I/O enforces the [standard RLE allocations](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.2.html).

## Floating-point frames

Use `float_frame(index)` and `double_float_frame(index)` to borrow native
`&[f32]` and `&[f64]` samples. Frame indexes start at zero. The reader
preserves IEEE 754 bit patterns, including signed zeros and NaN payloads.
These values live in their own tags as `Value::F32s` and `Value::F64s`.
The integer `pixel_data()` accessor remains separate.

```rust
use dicos::{Dataset, GrayImage};

let mut ds = Dataset::new();
let frame = GrayImage::from_data(2, 1, vec![-0.5_f32, 1.25]).unwrap();
ds.set_float_frames(&[frame]).unwrap();
assert_eq!(ds.float_frame(0).unwrap(), &[-0.5, 1.25]);
```

Both `set_float_frames` and `set_double_float_frames` select MONOCHROME2
and Explicit VR Little Endian. They replace incompatible integer image tags.
The reader and writer check storage and geometry against the
[Float](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.24.html)
and [Double Float](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.25.html)
Image Pixel modules. Whole-dataset deflation is supported.

## Color frames

`Dataset::rgb_frame(index)` and `codec_registry::decode_rgb_frame(&ds, index)`
return an `RgbImage` with one `[u16; 3]` per pixel. Frame indexes start at zero.
8-bit RGB stays in the range 0–255. Palette values use the LUT precision.
The original native samples or compressed frames remain available through
`pixel_data()`, so reading RGB does not change a subsequent rewrite.

```rust
use dicos::{Dataset, RgbImage, transfer};
let image = RgbImage::from_data(2, 1, vec![[255, 0, 0], [0, 0, 255]]).unwrap();
let mut ds = Dataset::new();
ds.set_rgb_frames(&[image], 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
assert_eq!(ds.rgb_frame(0).unwrap().pixel(1, 0), [0, 0, 255]);
```

For RGB and YBR_FULL with one stored bit per component, use native storage,
encapsulated uncompressed, DEFLATE, RLE, JPEG 2000 or HTJ2K. Each component
uses an 8-bit allocation with High Bit 0. Supply 0 or 1 for each channel.
JPEG Lossless and JPEG-LS require at least two bits per component.

| Storage | Read | Write |
|---|---|---|
| Native | Planar or interleaved RGB and YBR_FULL, packed YBR_FULL_422 | Same layouts in Explicit VR Little Endian |
| Encapsulated Uncompressed | Same as native | Same layouts as native writing |
| DEFLATE (dataset or frame) | Same as native | Same layouts as native writing |
| RLE | RGB, YBR_FULL, palette | RGB, YBR_FULL, palette |
| JPEG-LS | Planar, line and sample scans (ILV 0–2), lossless and near-lossless RGB and YBR_FULL | Lossless and near-lossless RGB and YBR_FULL |
| JPEG XL | RGB, XYB, YBR_RCT, recompressed JPEG YBR_FULL_422 | Lossless and bounded-error RGB, 8–24 bits. Perceptual RGB at 8, 10, 12 or 16 bits |
| HTJ2K | RGB, YBR_FULL, YBR_RCT, YBR_ICT, palette | RGB, YBR_FULL, YBR_RCT, YBR_ICT, lossless palette |
| JPEG 2000 | RGB, YBR_FULL, YBR_RCT, YBR_ICT | RGB, YBR_FULL, YBR_RCT, YBR_ICT |
| JPEG Lossless | RGB and YBR, including sampled interleaved and separate scans via `jpegli` | Interleaved or separate RGB and YBR_FULL scans with predictors 1–7 |
| JPEG Extended | 8/12-bit RGB and YBR compatibility decoding | Grayscale only per [PS3.5 Table 8.2.1-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html) |
| JPEG Baseline | Color JPEG via `color-jpeg` | Lossy 8-bit RGB or YBR_FULL_422 |

With `icc`, `ds.srgb_frame(index)?` returns full-range 16-bit sRGB after
palette lookup or YBR conversion. It applies the top-level ICC profile's
rendering intent. Without a dataset profile, JPEG XL uses its codestream
color information and JPEG uses an embedded APP2 profile if present.
Otherwise, color conversion can use the
[DICOM Color Space label](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.15.html)
(`SRGB`, `ADOBERGB`, `ROMMRGB` or `DISPLAYP3`). The regular RGB readers
leave dataset profiles unapplied.

Use `ds.set_rgb_color_space(RgbColorSpace::DisplayP3)?` to describe existing
Display P3 samples. The setter writes both the label and a matching ICC v4
input profile without changing pixel values. The other variants are
`Srgb`, `AdobeRgb` and `RommRgb`. ROMM RGB uses the relative D50 encoding
with a linear segment below 1/32, without a simulated print black offset.
Profile conversion uses normalized floating-point samples before rounding
the result to 16 bits.

Use `ds.icc_profile()?` to borrow the dataset bytes, including any OB padding.
Use `jpeg_markers::read_header` for dimensions, precision and component
sampling through the first SOF or DHP marker. Zero height indicates a
deferred line count. The scan data need not be available.
Use `jpeg_markers::read_quantization_tables` to inspect the last definition
of each slot before the first scan. Use `visit_quantization_tables` to
follow each definition through EOI, including its precision, destination
slot and the number of preceding scans. Tables use natural row-major order.
`jpeg_markers::read_huffman_tables` returns the DC and AC slots before
the first scan or in a tables-only stream. Use `visit_huffman_tables`
to follow redefinitions by the number of preceding scans.
`jpeg_markers::read_arithmetic_tables` and `visit_arithmetic_tables`
report explicit DAC definitions. Missing slots remain absent even if
the decoder would supply default values.
`jpeg_markers::visit_scans` exposes each scan's component selectors, spectral
range, successive approximation, active restart interval and borrowed entropy
bytes. These readers work without enabling a pixel codec.

With `jpeg-extended`, set `jpeg_extended::DctDecodeOptions::method` to
`DctMethod::Integer` (default), `Fast` or `Float` for full-size reconstruction.
Fast uses a lower-precision integer transform and can noticeably change
samples. Full-size Fast and Float use the streaming and progressive strip
paths described below, with at most 2²³ padded source blocks.
Other scales use their size-specific inverse transform for all three settings.

`jpeg_extended::DctDecodeOptions` accepts a scale in
eighths from 1 to 16. Supply the original dimensions. Each output dimension
rounds up after scaling. Choose `Upsampling::Box` for sample replication
or keep the default `Fancy` filter. All 16 scales matched `djpeg -dct int` exactly
on the 8- and 12-bit grayscale and color interoperability fixtures.
Scales 3, 5–7 and 9–16 use fixed-point transforms on quantized blocks.
Sequential JPEGs transform each decoded block directly into the output
planes. Progressive JPEGs above 2²¹ padded blocks replay scans in horizontal
strips. Coefficients and significance masks share a 512 MiB budget, separate
from output pixels and other allocations. Above 2²³ padded blocks the
backend’s own limits and floating-point rounding apply.

Set `max_pixels` and `max_blocks` on `DctDecodeOptions` or `DctTransformOptions`
to limit the full source before scaling or cropping. The block count includes
all components and padding to complete MCUs. Zero keeps the existing decoder
limits. Neither option caps total memory usage.

For a progressive Huffman or arithmetic preview, call
`jpeg_extended::progressive_preview(data, scans)` with a positive scan
count. The returned JPEG contains the original bytes through that scan
and a new EOI. The input must include the marker code following the
scan and any required DNL segment. Every component needs its first DC
scan. The extractor checks scan order without decoding entropy data.
Use the regular pixel or coefficient readers to decode the result.

Progressive pixel decoding defaults to 64 scans. Set
`DctDecodeOptions::max_scans` to change this for full images and crops.
The limit counts scans in the source before a crop rewrites its coefficients.
The coefficient and native-plane readers and coefficient transforms default
to 1,024 scans. To override that limit use `read_coefficients_with_scan_limit`,
`decode_native_planes_with_scan_limit` or `DctTransformOptions::apply_with_scan_limit`.
Zero accepts any structurally valid schedule. A four-component frame can
use up to 3,584 scans when each of its 64 coefficients per component is
sent separately with 13 refinement passes. Longer schedules cost additional
decoding work. Sequential and hierarchical limits are unchanged.

Use `decode_luma` for grayscale output from 8-bit or 12-bit frames. It
preserves grayscale samples, takes Y directly from YCbCr and uses full-range
BT.601 weights for RGB. `decode_gray` still requires a single component.

For 12-bit output from an 8-bit frame, use `decode_gray12`, `decode_luma12` or
`decode_rgb12`. Append `_region` to select a scaled rectangle.
These methods scale quantizers by 16 before the inverse DCT to preserve
fractional detail. An 8-bit source with a quantizer above 4095 cannot be
promoted this way. Native 12-bit input needs no conversion.

For an exact crop, pass a `jpeg_extended::DctRegion` to `decode_luma_region`, `decode_gray_region`,
`decode_pair_region`, `decode_rgb_region` or `decode_cmyk_region`. Coordinates
refer to the scaled output. Sequential and progressive JPEGs with Huffman
or arithmetic coding can retain just the requested blocks plus neighbors
for chroma interpolation. Progressive decoding also keeps one 64-bit mask
per coded block, including padding, to track nonzero coefficients for later
refinement scans. The same storage strategy applies to coefficient crops
without rotation, reflection or grayscale conversion.

The decoder still reads all entropy data and rewrites the cropped stream
in memory. Unsupported crops fall back to full reconstruction. The region
API therefore provides no hard limit on memory or decoding time.

Use `decode_gray_skip_rows`, `decode_luma_skip_rows`, `decode_rgb_skip_rows`,
`decode_pair_skip_rows` or `decode_cmyk_skip_rows`
to omit a half-open range of scaled rows. For example, `3..8` removes rows
3 through 7. At least one row must remain. Edge skips use region decoding.
For interior skips the decoder reads the entropy stream once and omits
complete iMCU rows inside the gap before the inverse DCT. It retains a
neighboring iMCU row on each side for chroma interpolation, then removes
the remaining skipped pixels. Short gaps and unsupported coefficient
rewrites use full reconstruction. Progressive input still requires the
per-block significance masks described above.

For native component samples, use `jpeg_extended::decode_native_planes`.
It returns unpadded planes in frame order before chroma interpolation,
color conversion or Adobe inversion. Its floating-point inverse DCT can
round differently from integer implementations. Use
`decode_native_planes_with_method(data, method, max_scans)` for explicit
transform selection and a progressive scan budget.

For scaled planes, call `DctDecodeOptions::decode_native_planes(data)`.
The decoder derives dimensions from the frame header, applies the source
pixel, block and scan limits, and returns up to 2²⁸ samples across all
planes from at most 2²³ padded source blocks. It skips color conversion and
the upsampling filter. Where both sampling axes allow it, a larger IDCT
reconstructs chroma directly. At half scale a 35 × 19 4:2:0 image gives
three 18 × 10 planes. With 4:2:2 the chroma planes are 9 × 10.
The transform preference applies to components reconstructed with 8 × 8
blocks. Other block sizes use fixed-point transforms.

Use `DctOptions::encode_ycbcr_planes` with full-range Y, Cb and Cr samples.
For 4:2:0, a 35 × 19 luma plane needs two 18 × 10 chroma planes. Each
dimension rounds up independently. All eight YCbCr sampling modes accept
8- or 12-bit samples where the process permits them. Disable smoothing.
The encoder transforms borrowed planes at their native resolutions.

`DctOptions::sampling_factors` overrides the sampling preset while retaining
the selected color conversion. Specify one horizontal and vertical pair per
component, each factor from 1 to 4. Packed input requires integer ratios.
Native YCbCr accepts fractional ratios with full-resolution luma. For
example, `Some(vec![(3, 1), (2, 1), (1, 1)])` uses widths 29, 20 and 10
for a 29-pixel row. Custom sampling uses the coefficient writer.

Use `DctOptions::encode_packed_rgb` and `DctDecodeOptions::decode_packed_rgb_into`
with a `PackedRgb` layout for RGB, BGR, RGBA, BGRA, ARGB or ABGR buffers.
Set `stride` in samples (zero for tight rows) and `bottom_up` for reversed
row order. Pass straight color values. The encoder ignores the fourth
channel and the decoder sets it to 255 or 4095. Use `u16` for 12-bit images.
Decoding accepts a scaled crop and leaves row padding untouched. Both
paths use temporary sample storage. Use `decode_packed_rgb12_into` for
12-bit output from either source precision, including opaque alpha at 4095.

For 8-bit grayscale, RGB or YCbCr input, `decode_rgb565` returns packed
16-bit words with red in the high five bits. Choose `Rgb565Dither::None`
or `Rgb565Dither::Ordered`. `decode_rgb565_region` anchors the pattern to
the scaled image origin so tiles join without changing dither phase.

Use `decode_indexed_luma` or `decode_indexed_luma_region` for a grayscale
palette from a color JPEG. Dithering starts at the selected region's origin.

For indexed output, call `DctDecodeOptions::decode_indexed`. The returned
`IndexedRgb` contains a row-major image of zero-based `u16` indices and
an RGB palette at the original precision. The decoder reconstructs the
scaled image before quantization. To quantize just a rectangle, use
`decode_indexed_region`. It selects colors and starts dithering within the
region, so separate crops can have different palettes. Palette limits are 256 entries for
8-bit JPEG and 4096 for 12-bit JPEG.

- `PaletteMode::OnePass(n)` builds a uniform grid of at most `n` colors.
- `PaletteMode::TwoPass(n)` adapts the palette to the image's RGB histogram.
  Both modes use uniform levels for grayscale. Request at least two levels
  for grayscale or eight colors for RGB.
- `PaletteMode::External(&entries)` preserves the supplied RGB order.

Choose `PaletteDither::None` to disable dithering or `FloydSteinberg` for
error diffusion. Like djpeg, `Ordered` uses a 16×16 pattern for uniform
levels and Floyd–Steinberg for adaptive and external palettes.

Use `jpeg_extended::read_coefficients` for quantized blocks and quantization
tables in natural order before color conversion. Pair the planes with the
original `jpeg_markers::Header` to edit blocks and call `write_coefficients`.
By default the writer emits sequential Huffman JPEG with frequency-based tables.
It selects Baseline for 8-bit samples with 8-bit quantizers and Extended
otherwise. A bare coefficient write omits application metadata.

Use `CoefficientCoding::ProgressiveArithmetic.write(&header, &planes)` to
change the coding process without changing quantized samples. The six
choices are sequential, spectral selection and full progression, each
with Huffman or arithmetic coding. Set `DctTransformOptions::coding` to
choose the output process when transforming a complete file. By default the writers choose
their own scan order and disable restarts. Set `scans` and `restart_interval`
on `DctTransformOptions` or use `CoefficientCoding::write_with_options`
to specify both. Restart intervals count MCUs within each scan. A single
component scan counts one block per MCU. A coefficient rewrite requires
all components and all 64 coefficients through the least significant bit.
Sequential scans use bands 0–63. Progressive schedules use separate DC and
AC scans and may split or combine bands during refinement.
`CoefficientCoding::write_with_conditioning` takes an additional
`ArithmeticConditioning` for arithmetic streams. This sets one shared
definition. The default DC exponents are 0 and 1 and the AC threshold is 5.

For Huffman output, set `huffman_tables` on `DctOptions` or
`DctTransformOptions`, or call `CoefficientCoding::write_with_huffman_tables`.
`ComponentHuffman::selectors` specifies a DC and AC slot per output plane.
Baseline permits slots 0 and 1. A sequential coefficient rewrite with
higher slots emits Extended JPEG. Empty selectors use zero for both
classes. By default the writer optimizes
unspecified slots using length-limited codes across all scans. Set
`ComponentHuffman::optimize_per_scan` to rebuild those tables for each
scan. Progressive AC scans combine end-of-block runs across up to 32,767
blocks and flush pending refinement bits before each restart. Fixed
definitions remain in effect throughout the frame. Standard sequential
tables can be reused with single-block end-of-block codes. To reuse a fixed definition,
convert a table from `jpeg_markers::read_huffman_tables` with
`HuffmanDefinition::from`. The writer rejects a selected table that
cannot represent every required symbol.

For independent arithmetic DC and AC statistics, use `CoefficientCoding::write_with_tables`
or set `arithmetic_tables` on `DctOptions` or `DctTransformOptions`.
`ComponentConditioning::selectors` takes a pair of DC and AC slot indices
per output plane, each from 0 through 3. For example, `[(0, 0), (1, 1), (1, 1)]`
shares chroma statistics in a YCbCr frame. An empty list uses slot zero
for every plane. The assignments apply across scans. Custom conditioning
works independently of quantization slots.

For a complete JPEG, call `transform_jpeg(&bytes, DctTransform::Rotate90)`
to rotate clockwise without a pixel round trip. Other choices include
identity, horizontal and vertical flips, 180° and 270° rotations, transpose
and transverse. Like jpegtran, reflections leave partial MCU strips along
the reflected axis in place. Use `transform_coefficients` to operate on
the header and planes directly. When geometry changes, the complete-file API
updates existing inline Exif PixelXDimension and PixelYDimension values.
Callers remain responsible for orientation, thumbnails and other metadata
that depends on the original geometry.

Use `DctTransformOptions::apply` for additional control. Set `edge` to
`DctEdge::Perfect` to reject incomplete edges on reflected axes, or
`DctEdge::Trim` to drop them when a complete MCU remains. Cropping runs
after the transform and edge policy. A `DctCrop` must fit the resulting
image. Its origin rounds down to an MCU boundary while the right and
bottom edges stay fixed. For example, a 4:2:0 crop of 16 × 16 at (17, 17)
returns 17 × 17 at (16, 16).

Use `DctTransformOptions::apply_many(&jpeg, &outputs)?` for several
transforms of the same source. The results follow request order. Multiple
outputs share a full coefficient grid and use at most one additional working
copy at a time. Each output starts from the original coefficients. A failed
transform returns an error for the entire batch.

Set `grayscale` to discard chroma before transforming a YCbCr image with
full-resolution luminance. This also drops color ICC and Adobe markers.
`MarkerCopy` selects all optional metadata, all except ICC, comments, ICC or none. JFIF
and Adobe color markers are retained for color output.

Use `extend_jpeg` to enlarge a JPEG canvas without requantizing the
retained blocks. Choose `DctFill::Zero`, `Flat` or `Reflect` for
neutral, constant-edge or mirrored padding. Set `trim` to discard
partial source iMCUs on enlarged axes. Otherwise the extension retains
the encoded padding blocks that become visible along subsampled edges.
Output uses sequential Huffman coding and copies application markers
and comments without updating embedded dimensions or thumbnails.

For editable planes, `extend_coefficients` uses the same geometry.
`read_coefficients` omits dummy blocks, so this path fills missing
blocks with zeros.

Use `DctTransformOptions::apply_with` to edit blocks after the selected
transform and crop. The callback receives the resulting header and mutable
planes. Its output is validated before writing.

- `roll_coefficients` shifts blocks with wraparound. Negative offsets wrap
  before rounding down to MCU boundaries.
- `DctCrop::with_forced_dimensions` aligns the origin to the preceding
  MCU boundary and preserves the requested width or height on selected axes.
- `wipe_coefficients` expands a rectangle to the surrounding MCU boundaries
  and sets those blocks to neutral gray. Use `DctFill::Flat.wipe` for
  neighboring DC averages or `DctFill::Reflect.wipe` to mirror full-height
  edge strips. Other reflected rectangles use neutral gray.
  Metadata may still contain a
  thumbnail of the original image.
- `insert_coefficients` places the top-left blocks of a second image at the
  next MCU boundary inside the requested region. Supply the source header
  and planes at matching precision and relative sampling. Components match
  by position, so check the color representation before insertion.
  `InsertMode::Exact` uses common quantizers to preserve dequantized values.
  The resulting coefficients can exceed JPEG coding limits. Choose
  `InsertMode::Requantize` to round inserted values to the destination tables.

To share coding tables
between compatible images, `split_jpeg_tables` returns a tables-only stream
and an abbreviated image. Supply both to `join_jpeg_tables` before decoding.
Definitions between scans remain with the image. Joining skips APP and
COM segments in the table stream and preserves the image’s own metadata.

Use `jpeg_markers::read_jfif_density` and `write_jfif_density` on existing
images or `options.metadata.set_density(density)?` when encoding grayscale
or YCbCr. `JfifDensity` stores nonzero horizontal and vertical values and a
`DensityUnit` of `AspectRatio`, `DotsPerInch` or `DotsPerCentimeter`.
Editing an existing JFIF marker preserves the thumbnail and version.
Rotation keeps the density fields in their original order, as in jpegtran.
Exif resolution fields are independent.

To embed metadata while encoding JPEG DCT frames, use
`options.metadata.add_marker(0xfe, b"sensor 2")?` for a comment and
`options.metadata.add_icc_profile(&profile)?` for one ICC profile. Both
encoding paths emit these segments in call order after any JFIF or Adobe
marker. Profiles are split into numbered APP2 segments. The encoder copies
the supplied bytes without applying the profile to the samples.
Use `options.metadata.clear()` before reusing the options for another image
that needs different metadata. For grayscale datasets, pass the options to
`set_jpeg_dct_frames_with_options(frames, uid, &options)` for .51–.56
or .50 with `color-jpeg`.

For arithmetic lossless JPEG (.58), borrow a `jpeg_markers::Metadata` with
`LosslessOptions::with_metadata(&markers)` and call `encode_gray`,
`encode_pair`, `encode_rgb` or `encode_cmyk` on the returned encoder.
For hierarchical JPEG (.59–.66), use
`jpeg_extended::encode_hierarchical_planes_with_metadata` or
`jpeg_extended::encode_hierarchical_ybr_with_metadata`. Pass the same
arguments as the corresponding `_with_expansions` function followed by
`&markers`. These writers emit the markers once before the DHP segment.

With `jpeg-extended`, use `jpeg_extended::DctOptions::new(bits, quality)`
for standalone processes .50–.56. Choose `DctMethod::Integer` (default),
`Fast` or `Float` via `DctOptions::method`. Fast, Float, native YCbCr planes,
custom component tables and scripted sequential scans use the coefficient
writer. It optimizes unspecified Huffman tables and accepts
up to 2^21 blocks including MCU padding. Set `quant_tables` to supply luma and chroma
tables in natural order or leave it unset for quality scaling. For both `DctOptions` and `DctTransformOptions`, use
`restart_interval` for a fixed MCU count or `restart_rows` for MCU rows.
Each scan uses its own row width, capped at 65,535 MCUs per interval.
Leave both zero to disable restarts. Huffman optimization is unavailable for arithmetic coding.
Baseline requires 8-bit samples and quantizers in 1–255.
Use `DctOptions::set_qualities(luma, chroma, baseline)` to set independent
qualities. Pass `true` to clamp quantizers to 255. The corresponding
`JpegBaselineOptions::set_qualities(luma, chroma)` always clamps.
Both methods install explicit tables that take precedence over `quality`.
Both option types accept `smoothing` from 0 (off) through 100. As in
cjpeg, smoothing applies to full-resolution and 2×2 downsampled components.

To assign up to four tables independently, set
`DctOptions::component_quantization` to a `ComponentQuantization` with
natural-order `tables` and a zero-based `slots` entry per encoded component.
For example, `vec![2, 0, 1]` assigns Y to table 2, Cb to 0 and Cr to 1.
Use `layout.scaled_for_qualities(&[70, 90], true)?` to scale table 0 at
quality 70 and all subsequent tables at 90, clamping entries to 255.
The method returns a new layout with unchanged slot assignments.
Leave `quant_tables` unset. All three methods quantize each block once
and preserve slot numbers. When encoding pixels, custom quantization,
Huffman and arithmetic tables also work with omitted AC bands.
Coefficient rewrites require complete schedules to preserve all coefficients.

For sequential processes .50–.52, `DctOptions::scans` can group components
into separate scans. Each component appears once with coefficients 0–63
and zero approximation bits. Custom schedules preserve APP and COM markers.

For spectral selection and full progression, set `DctOptions::scans` to
a sequence of up to 3,584 `ScanSpec` values. Component indices start at zero.
For example, send the grayscale DC term first, then two AC bands, then
refine the low frequencies.

```rust
use dicos::{jpeg_extended::{DctOptions, ScanSpec}, transfer::JPEG_FULL_PROGRESSION, GrayImage};

let mut options = DctOptions::new(12, 90);
options.scans = Some(vec![
    ScanSpec::dc(vec![0], 0, 0),
    ScanSpec::ac(0, 1, 9, 0, 1),
    ScanSpec::ac(0, 10, 63, 0, 0),
    ScanSpec::ac(0, 1, 9, 1, 0),
]);
let bytes = options.encode_gray(&GrayImage::new(8, 8, 1024), JPEG_FULL_PROGRESSION)?;
# Ok::<(), dicos::CodecError>(())
```


For standalone classic JPEG frames, `jpeg_markers::visit_markers` passes
borrowed APP and COM payloads to a callback in file order, including
between scans. `jpeg_markers::read_icc_profile` reassembles ICC APP2 chunks
in sequence order and borrows single-chunk profiles. Use `write_marker`
and `write_icc_profile` in the same module to add metadata.
Use `replace_icc_profile(frame, Some(profile))` to replace existing chunks
or `replace_icc_profile(frame, None)` to remove them. Both preserve compressed
scans and other metadata. Changing a profile does not convert sample values.

Use `ds.jpeg_icc_profile(index)?` to read a JPEG frame's APP2 profile in sequence
order. A single segment borrows the frame bytes. Neither reader needs the
`icc` feature. Checked JPEG file I/O rejects incomplete or duplicate segments
and compares each embedded profile with the dataset profile when both are
present, excluding DICOM padding ([PS3.5 §8.2.1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)).
These checks verify the segment layout and byte agreement only.

With `icc`, use `ds.set_icc_profile(bytes, label)?` to replace the dataset
profile. This leaves JPEG segments unchanged. The setter accepts RGB
input device profiles (ICC v2 or v4, XYZ or Lab). Supply a matching Color
Space label or pass `None` to clear it. The caller is responsible for the
label's agreement with the profile.

Use `set_planar_rgb_frames(frames, bits, uid)` or
`set_planar_ybr_full_frames(frames, bits, uid)` to write
[Planar Configuration 1](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.3.html).
Pass the usual row-major triplets. Each frame stores its three planes
consecutively without padding between planes. Use `u16` samples for 1–16
stored bits, `u32` for 17–32 and `u64` for 33–64. Both setters accept
Explicit VR Little Endian, Encapsulated Uncompressed and both DEFLATE
syntaxes. The YBR setter preserves the supplied components without conversion.

Use `rgb32_frame` for 24- and 32-bit allocations and `rgb64_frame` for
40-, 48-, 56- and 64-bit allocations. Both support planar native RGB.
`rgb_frame` reads unsigned 8- or 16-bit allocations and packed 1-bit
RGB and YBR in native, encapsulated uncompressed and per-frame DEFLATE
data. Color setters store 1-bit samples in byte cells. For packed output,
call `Dataset::set_binary_color_frames` with `BinaryColorLayout::Rgb`,
`PlanarRgb`, `YbrFull`, `PlanarYbrFull` or `YbrFull422`. Baseline JPEG uses
8 bits. PALETTE COLOR supports direct and
[segmented](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.9.2.html)
8/16-bit RGB tables, including indirect references. The reader accepts legacy
direct 8-bit entries padded to 16 bits with a zero high byte. Linear segments
round halfway values to the nearest even integer. Ordinary PALETTE COLOR indices and RGB channels are unsigned.

For PALETTE COLOR, `palette_indices(index)` returns the unsigned index image
before lookup. `palette()` expands the RGB table into a `Palette` with its first
mapped index and entry precision. Use `set_palette_frames(frames, bits, &palette, uid)`
to write a direct table with native, Encapsulated Uncompressed, DEFLATE, RLE, JPEG Lossless, lossless
JPEG-LS, lossless JPEG 2000 or lossless HTJ2K storage.
Use `set_segmented_palette_frames(frames, bits, &palette, uid)` with the same
storage options where the [target IOD permits segmented tables](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.9.html).
It encodes exact integer ramps as linear segments and other values as
discrete segments. Both setters preserve the entries and
indices, including those outside the mapped range. Only RGB display clamps
to the first or last entry. Neither setter preserves original segment boundaries. Use 16-bit entries for ordinary image IODs and check
[PS3.3 §C.7.6.3.1.5](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.3.html)
before selecting 8-bit entries. Index precision is independent of entry precision.

With `jpegli`, use `set_jpeg_lossless_palette_frames(frames, &palette, &options)`
to configure predictors, restarts and Huffman optimization. Point transforms
must preserve every index exactly.

With `jpegls`, use `set_jpegls_palette_frames(frames, &palette, &options)`
for explicit precision, presets, restart intervals and deferred heights.
The indices must be encoded losslessly. The DICOM RGB palette remains
separate from any JPEG-LS codestream tables.

With `jpeg2k` or `htj2k`, use `set_jpeg2k_palette_frames(frames, &palette, &options)`
to choose the tile grid, precincts and preview layers for a direct table.
Indices must be unsigned, 1–16 bits and reversibly coded. Set
`options.high_throughput = true` for HTJ2K.

Use `ybr_frame(index)`, `ybr32_frame(index)` or `ybr64_frame(index)` to
read full-range Y, Cb, Cr triplets without RGB conversion or clipping.
These readers accept independent components and expand subsampled chroma
to the decoded pixel grid. They reject RGB, YBR_RCT, YBR_ICT and XYB.
Their `_reduced` variants also support JPEG 2000 resolution reduction.
Native and RLE color readers honor legacy High Bit alignment.

Use `set_ybr_full_frames(frames, bits, uid)` for `YbrImage<u16>`,
`set_ybr_full32_frames` for 17–32 bits and `set_ybr_full64_frames` for
33–64 bits. The last setter uses native, encapsulated uncompressed or
deflated storage. Check the image IOD's precision restrictions before use.

For packed [YBR_FULL_422](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.3.html),
use `set_ybr_full_422_frames` for 1–16 bits, `set_ybr_full_422_frames_u32`
for 17–32 bits or `set_ybr_full_422_frames_u64` for 33–64 bits. Each accepts
native Explicit VR Little Endian, encapsulated uncompressed and both DEFLATE
syntaxes. The width must be even. The two pixels in each horizontal pair
must share Cb and Cr. The writer packs Y1, Y2, Cb, Cr in that order and
the reader expands both chroma samples without interpolation. Check the
target IOD before using wide samples.

For explicit coding options, use `set_jpegls_ybr_frames` or
`set_jpeg2k_ybr_frames`. JPEG 2000 also accepts `YbrImage<u32>` through
`set_jpeg2k_ybr32_frames` and `YbrImage<u64>` through `set_jpeg2k_ybr64_frames`.
Keep codec color transforms disabled for these independent components.
JPEG 2000 Part 2 collections may transform like channels across frames.

[JPEG XL](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.15.html)
does not allow YBR_FULL. For JPEG XL JPEG Recompression labeled YBR_FULL_422,
`ybr_frame` reconstructs the original JPEG and decodes it with `color-jpeg`.
This requires both `jpeg-xl` and `color-jpeg`.

As a compatibility measure, JPEG 2000 `YBR_FULL` readers accept full-grid
luma and two subsampled chroma planes with the same sampling intervals.
The readers replicate chroma on the reference grid before RGB conversion,
including at reduced resolutions. Pixels preceding the first chroma sample
on an offset grid use zero for both chroma components. Writers continue to
emit full-resolution `YBR_FULL` planes.
The `rgb_frame`, `rgb32_frame` and `rgb64_frame` readers convert them to RGB.

For JPEG 2000, set `options.multi_component_transform = true` and call
`set_jpeg2k_rgb_frames_with_options(frames, &options)` with RGB input.
The writer sets [Photometric Interpretation](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.4.html)
to `YBR_RCT` with reversible coding or `YBR_ICT` with scalar quantization.
The default keeps independent RGB channels.

Use `set_jpeg_baseline_rgb_frames(frames, quality)` to encode lossy 8-bit
JPEG with 4:2:2 chroma subsampling. To keep three full-resolution RGB
components, use
`set_jpeg_baseline_rgb_frames_with_color(frames, quality, JpegBaselineColor::Rgb)`.
Both modes are lossy even at quality 100. The default
`JpegBaselineColor::YbrFull422` converts RGB to YCbCr before compression.
See [PS3.5 Table 8.2.1-1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
for the permitted color layouts. Quality ranges from 1 to 100. The grayscale
registry entry `jpeg-baseline` uses quality 90 and rejects samples above 255.

Use `rgb32_frame(index)` and `set_rgb32_frames(frames, uid)` for native, encapsulated uncompressed, deflated,
RLE and lossless JPEG 2000 RGB with 32 bits per channel. `RgbImage32` stores `[u32; 3]` triplets.
The 16-bit API rejects these frames to prevent silent truncation.

For lossless JPEG-LS, `set_jpegls_rgb_frames(frames, bits, mode)` accepts
`JpegLsInterleaveMode::{Planar, Line, Sample}`. For restart intervals or near-lossless JPEG-LS, use
`set_jpegls_rgb_frames_with_options` with `JpegLsEncodeOptions` and an explicit
precision. To mix scan layouts, supply `JpegLsScanSpec` entries in `scans`
using channel indices 0 (red), 1 (green) and 2 (blue). Explicit scans override
the global layout, error bound and point transform. For per-scan presets
and 32-bit restart intervals, supply one `JpegLsScanParameters` entry per
scan in `scan_parameters`, in scan order. Nonzero `near` or
`point_transform` in any scan selects the near-lossless transfer syntax and
sets Lossy Image Compression to `01`. The grayscale and RGB decoders reject
either setting under the lossless transfer syntax. Signature sniffing uses
the general JPEG-LS decoder for SOF55 and SOF57. Standalone JPEG-LS
Part 2 options are available through `pure_jpegls`. The `scan_coding`
field reports one `JpegLsEntropyCoding` value per scan. Dataset setters
accept an empty list or one `Golomb` value per scan because they require
[Part 1](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.3.html)
for the two DICOM JPEG-LS transfer syntaxes.

`Dataset::jpegls_frame(index)?` returns a `JpegLsFrame` without expanding
subsampled planes, applying a DICOM palette or converting YBR to RGB.
`frame.image()` exposes the stored samples, plane offsets, sampling factors,
component IDs, color transform metadata and per-scan settings. To preserve
the wire IDs on write, copy `component_ids` into `JpegLsEncodeOptions`.
Scan indices still refer to zero-based plane positions. Signed samples
remain two's-complement codes.
For JPEG-LS mapping tables, `frame.entries(component)` yields the original
opaque byte strings for the decoded indices. The ordinary display readers
reject mapped streams. To recover an abbreviated frame, pass a slice of
`JpegLsMappingTable` values to `ds.jpegls_frame_with_tables(index, &tables)?`.
Use tables from the same source. Embedded definitions take precedence for
matching IDs. The supplied tables apply only to that call and leave the
dataset unchanged. Checked files require referenced tables inside each
frame, following [PS3.5 A.4.3](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.3.html).

To make a JPEG-LS frame self-contained, call
`ds.embed_jpeg_tables(index, &table_stream)?` with the matching T.87 C.4
table stream. This works without the pixel decoder. It copies only the
mapping definitions needed by scans before a local definition takes effect,
including any continuation segments. It checks table structure and entry
counts. Only the source can establish that the table values are correct.

Use `set_jpegls_rgb_planes` to encode consecutive red, green and blue planes
at their native resolutions. Supply a slice of frame buffers, the reference
width and height, three horizontal/vertical factor pairs and explicit
precision. Each axis rounds up after scaling by the component factor divided
by the largest factor. The writer never resamples the input. Use planar or
line interleave for unequal plane sizes. Near-lossless compression ratios
use the actual input plane sizes.

For lossless JPEG 2000,
`set_jpeg2k_rgb_frames(frames, bits, tile_width, tile_height)` selects the
tile size. Zero spans the corresponding dimension. The generic setter
defaults to planar JPEG-LS and single-tile JPEG 2000.
Use `set_jpeg2k_rgb_frames_with_options(frames, &opts)` with `Jpeg2kOptions`
to select grid origins, precincts and progression order. Set entries in
`opts.component_coding` to override wavelet depth, precincts and code-block
sizes in RGB order. Use `opts.default_coding()` to copy the frame settings.
Set `opts.packet_headers` to `Jpeg2kPacketHeaders::Main` or
`Jpeg2kPacketHeaders::TilePart` for packed headers. The default is inline.
Set `opts.tile_parts` to `Jpeg2kTileParts::Position` to split through the
precinct position in packet order. With PCRL this groups all packets at
each position. With LRCP each packet gets its own part. The writer accepts
up to 255 parts per tile.

The JPEG 2000 RGB reader requires matching unsigned component grids. The standalone codec exposes unequal grids through `decode_planar`. The writer sets the pixel layout and transfer
syntax. Callers supply the remaining study and instance metadata.

### Enhanced palettes and alpha

Use `enhanced_palettes()?` to read the
[Enhanced Palette Color LUT Sequence](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.23.html).
It returns `None` if the sequence is absent. Otherwise `EnhancedPalettes`
identifies the primary and secondary paths by Data Path ID, in either order.
Each path has its own RGB and alpha functions.

```rust
use dicos::{AlphaLut, Dataset, EnhancedPalettes, PaletteTransform, RgbLut};

let mut ds = Dataset::new();
let paths = EnhancedPalettes {
    primary: Some(PaletteTransform {
        rgb: RgbLut::EqualRgb,
        alpha: Some(AlphaLut::Table((0..=255).collect())),
    }),
    secondary: None,
};
ds.set_enhanced_palettes(&paths).unwrap();
assert_eq!(ds.enhanced_palettes().unwrap(), Some(paths));
```

`set_enhanced_palettes` replaces that sequence with one or two items using
direct tables. It leaves frame assignments, blending weights and pixels
unchanged. For an individual [presentation state classification component](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.11.27.html),
use `palette_transform`, `set_palette_transform` or
`set_segmented_palette_transform` on its sequence item. An omitted alpha
function differs from `Some(AlphaLut::Opaque)`, which writes DICOM `NONE`.
`AlphaLut::Identity` passes the input through. Alpha tables contain 8-bit
entries. Tables start at zero, and RGB and alpha tables in the same item
must have equal lengths.

### Supplemental palettes

Use `set_supplemental_palette(&SupplementalPalette { first, entries })` on a
losslessly stored MONOCHROME2 image. `first` is a stored pixel value and can
be negative for signed pixels. Supply 1–65,536 RGB triplets of 16-bit
channels. The setter preserves pixel values and derives Pixel Presentation
from existing CT or MR frame type groups. With no frame type groups, it
selects COLOR for the whole image. Use `supplemental_palette()` to read the table.

`supplemental_rgb_frame(frame, voi)` returns 16-bit RGB. For COLOR frames,
stored values below the threshold follow the grayscale presentation pipeline.
Higher values select a table entry directly, clamping at the last entry.
For MIXED images the selected frame determines which pipeline applies.
`presentation_frame` continues to render the entire image as grayscale.
See [PS3.3 C.7.6.19](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.19.html)
and [C.8.16.2](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.16.2.html).
The API rejects declared lossy history and DCT JPEG. For syntaxes allowing
both reversible and irreversible coding, callers must ensure the stored
indices have been preserved.

### Enhanced frame blending

Use `ds.blend_frames(&[0, 1, 2])?` to blend one to three co-located frames.
Choose zero-based indices with matching position and orientation. Order is
irrelevant. `frame_data_type(i)?` resolves the shared or per-frame Image Data
Type macro. If the file lacks that macro, supply the data types explicitly
with `ds.blend_named_frames(&[("TISSUE_INTENSITY", 0), ("FLOW_POWER", 1)])?`.
An explicit label must agree with the file when both are present.

The [enhanced blending pipeline](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.23.html)
uses `frame_assignments()`, `enhanced_palettes()` and `blending_weights()`.
Use their corresponding `set_` methods to replace these sequences separately.
The renderer applies the frame modality transform and the first assignment
VOI choice, if present. Normalized VOI values are scaled to Bits Stored.
Inputs are rounded to the nearest integer and clamped to the unsigned
stored range before extracting the specified high bits. A split secondary
path concatenates the mapped high and low fields, as in
[PS3.17 Annex QQ](https://dicom.nema.org/medical/dicom/current/output/chtml/part17/chapter_QQ.html).

Weights can be constants, either alpha, a table indexed by both alphas,
or the complement of weight one for the secondary path. Blending tables
use one word per 8–16 bit entry. The result is full-range 16-bit RGB
after clamping and before ICC conversion. With the `icc` feature,
`blend_frames_srgb` applies the required dataset ICC profile to the clamped
colors before quantizing to 16-bit sRGB. This does not change `rgb_frame`.
For grayscale `PRIMARY_PVALUES`, pass the selected VOI choice to
`presentation_frame` instead.

## Multi-file concatenations

For multi-frame images with functional groups, pass the parsed instances
of a single [concatenation](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html)
in any order. The view borrows the datasets. Both global and local frame
indices are zero-based.

```rust
use dicos::{Concatenation, Dataset, DicosError, GrayImage};

fn read_slice(files: &[Dataset], index: usize) -> Result<GrayImage<u16>, DicosError> {
    let image = Concatenation::new(files)?;
    let (part, local) = image.frame(index)
        .ok_or_else(|| DicosError::Validation("frame out of range".into()))?;
    part.gray_frame(local)
}
```

The view checks consecutive part numbers and frame offsets starting at
the first part, matching identifiers, shared attributes and any declared
totals. Shared attributes are compared as parsed Rust values. A missing
tail cannot be detected when neither total is present. In that case
`has_declared_total()` returns false and only the supplied prefix is available.

`ds.logical_frame_range()?` gives the logical indices stored in one part.
Pixel readers and extraction take local indices. Shared representative
frames and frames of interest use logical indices, so `view.frame(index)`
can resolve an annotation to its part and local index. Frame times follow
the shared timeline. A part's `display_frame_range()?` is the local
intersection with the shared trim interval and may be empty. Extraction
maps annotations, timing and secondary capture vectors into the new image.

Set shared metadata on the source before splitting. The library interprets
shared vectors as covering the logical image, since the
[concatenation rules](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html)
require these attributes to remain identical. If the total is unknown,
an individual part can only check that a vector reaches its last frame.

To split an existing image, call
`ds.split_concatenation(uid, &[(first_uid, 32), (second_uid, 16)])?`
for a 48-frame source. Supply new UIDs for the concatenation and each
part. The source must have study, series, class and instance UIDs, an
Instance Number, a Number of Frames, one shared functional groups item
and inline pixels. The splitter preserves the source instance UID in
(0020,0242) and copies the corresponding per-frame items. Check that the
specific IOD permits concatenations.

Specify logical frame counts even for JPEG 2000 Part 2. The splitter
copies complete codestreams unchanged. With `jpeg2k`, a collection that
crosses one or more part boundaries is decoded once and its reconstructed
samples are encoded reversibly in each part. This preserves the decoded
samples and any existing lossy history. If a split crosses a collection
labeled `YBR_RCT` or `YBR_ICT`, all parts use RGB, including parts containing
only copied Annex J streams. Without `jpeg2k`, split between whole collections.

[Concatenation attributes](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html#sect_C.7.6.16.2.2.4)
must match across parts, including overlay data. A shared mask works with
any split. A sequence of masks can repeat across equal-sized parts. For
unequal parts, identical masks covering every frame become one shared
mask. Embedded masks require equal-sized parts. Splits or reassemblies
that would change mask coverage return an error.

`image.reassemble()?` restores the source UID and copies the stored frames
into a single dataset. This requires a verified total and a common transfer
syntax. Encapsulated data gets a new Extended Offset Table except for
JPEG 2000 Part 2 collections. Creation dates
and times specific to the parts are omitted. Use the borrowed view when
the combined data exceeds single-instance encoding or memory limits.

## X-ray and CT exposure

`ds.xray_exposure()?` reads [classic X-ray generation attributes](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.7.9.html).
The `XRayExposure` fields retain the reported ms, mA, mAs, µs, µA and µAs
values separately. No measurement is calculated from another.
`ds.set_xray_exposure(values)?` replaces the six fields and clears any
whose value is `None`.

For enhanced CT, `ds.frame_ct_exposures(frame)?` returns the shared or
per-frame [CT Exposure Sequence](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.15.3.8.html)
in item order. The frame argument is zero-based. Multi-energy items may
reference several sources. Functional group validation checks cardinality,
required source references, ORIGINAL frame and image requirements for
measurements and modulation, and single-item phantom and diameter method
codes. It does not verify calibration or calculated values.

`ds.multi_energy_ct()?` borrows the acquisition tables from the
[classic acquisition item](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.2.2.html)
or the [enhanced image dataset](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.15.4.html).
The source, detector and path lookup methods take **one-based** indices.
Several entries may have the same physical device ID. For example, a
multilayer detector can have one entry per layer.

```rust
use dicos::{tag, Dataset, DicosError};

fn first_source_id(ds: &Dataset) -> Result<Option<&str>, DicosError> {
    Ok(ds.multi_energy_ct()?
        .and_then(|ct| ct.path(1))
        .and_then(|path| path.source.get_string(tag::XRAY_SOURCE_ID)))
}
```

The lookup checks consecutive indices, source timestamps, switching
phase numbers, photon-counting energy fields and path endpoints.
`validate_functional_groups()` also checks source references in CT
exposures and path references in CT geometry, acquisition details and
X-ray details. Use `parse` to inspect incomplete producer data.

Some classic files also have a top-level CT Exposure Sequence. Read each
item separately with `item.ct_exposure()?`. The readings may differ from
those in the classic attributes. `item.set_ct_exposure(&values)?` replaces
the typed measurements, source indices and modulation together. It leaves
other fields in place and writes an empty CTDIvol when its value is unknown.

## Image geometry

`ds.pixel_aspect_ratio()?` reads the explicit
[Pixel Aspect Ratio](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.3.html#sect_C.7.6.3.1.7)
as `[vertical, horizontal]` in relative units. The original integer scale
is preserved. Both values must be positive even on singleton axes.
Use `ds.set_pixel_aspect_ratio(Some([6, 5]))?` to set it or pass `None`
to remove it. Missing or empty values yield `None`. The ratio conveys no
physical size and is independent of the spacing attributes.

For a projection without a full image plane, `ds.pixel_spacing()?` reads
the top-level [spacing and calibration attributes](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_10.7.html).
Each pair is in millimeters, row first and column second. The three
measurements are independent. Missing Pixel Spacing stays absent even
when the detector or scanned medium has a known spacing.

```rust
use dicos::{Dataset, PixelSpacing, SpacingCalibration};

let mut ds = Dataset::new();
ds.set_pixel_spacing(PixelSpacing {
    pixel: Some([0.12, 0.12]),
    imager: Some([0.15, 0.15]),
    calibration: Some(SpacingCalibration::Fiducial),
    description: Some("10 mm reference marker"),
    ..Default::default()
})?;
assert_eq!(ds.pixel_spacing()?.nominal_scanned, None);
# Ok::<(), dicos::DicosError>(())
```

The setter replaces all five top-level attributes and removes omitted
ones. It also changes the Pixel Spacing used by a classic image plane.
Enhanced functional groups retain their own spacing. Declaring a calibration
type requires Pixel Spacing and a description. An absent type leaves the
calibration method unknown.

Use `frame_geometry(frame, space)` to read the center of the first pixel,
the row and column direction cosines, and the spacing between rows and
columns. `GeometrySpace::Patient` reads classic [Image Plane](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.2.html)
attributes on single-frame images or the corresponding [functional groups](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html).
For a [Grid Frame Offset Vector](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.8.8.3.2.html),
it accepts increasing or decreasing offsets along the plane normal and
legacy absolute Z coordinates for axial images. The vector must match the
frame count and be the sole Frame Increment Pointer target.
`GeometrySpace::Volume` reads the separate volume position and orientation
groups. The method returns `Ok(None)` when both position and orientation are
absent. It never estimates slice positions from frame order or thickness.
For historical multi-frame files with a single top-level plane, use
`image_plane()` to read that plane independently of the frames. The reader
accepts overlength numeric DS values in existing files.

```rust
use dicos::{Dataset, DicosError, GeometrySpace};

fn center_mm(ds: &Dataset, frame: usize) -> Result<Option<[f64; 3]>, DicosError> {
    Ok(ds.frame_geometry(frame, GeometrySpace::Patient)?
        .map(|plane| plane.pixel_center(12.0, 5.0)))
}
```

Indices are zero-based. `pixel_center(column, row)` accepts fractional
indices. The [spacing pair](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_10.7.html)
is in row, column order. Zero spacing is allowed only on a singleton axis.
The library allows an absolute error of 0.0001 in each squared direction
length and the dot product to accommodate decimal rounding.

Use `set_image_plane` for a classic single-frame image. For enhanced
images, set the frames first and call `set_frame_geometries(space, &planes)`
in stored order. New constant groups are shared. Varying groups are
stored per frame. Both spaces use the same Pixel Measures. The writer
preserves unrelated attributes such as Slice Thickness and rounds decimal
strings as needed to fit 16 bytes. Volume positions and directions retain
binary double precision. The caller manages frame of reference UIDs and
dimension indices.

## Multi-frame metadata

Use `Dataset::validate_functional_groups()` to check the
[functional group layout](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.html)
without decoding pixels. When either sequence is present, Number of Frames
and one shared item are required. Per-frame items may be omitted as a set
or supplied one per frame. Frame Content belongs only in per-frame items.
Groups cannot appear at both levels. Private groups are compared by group
number, creator and offset. Checked file I/O, extraction and concatenation
apply these checks. IOD-specific macro requirements remain separate.

The same check verifies [dimension definitions](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.17.html)
against the declared organization UIDs, checks private pointers for creator
names and requires one positive index per explicit dimension in Frame Content.
`TILED_FULL` may omit explicit dimensions or use implicit frame positions.
Ordinals can span related instances, so a subset need not start at one.
The check does not decide whether two attribute values are equivalent.

`Dataset::functional_group(frame, tag)` borrows the requested group from
the per-frame or shared functional groups. Frame numbers in this API are
zero-based. Missing groups return `Ok(None)`. Invalid item counts and
conflicting shared and local definitions return errors.

`Dataset::frame_dimensions(frame)` pairs the frame's one-based logical
indices with their definitions in Dimension Index Sequence order. The
result is empty for images without explicit dimensions. A logical index
can differ from both the stored frame number and the referenced value.
The API preserves stored frame order and does not infer tile positions.

Use `dim.elements(ds, frame)` to borrow the referenced elements in item
order. A pointer to a whole functional group returns its sequence element.
Missing targets yield an empty vector. Private groups and attributes use
the creator and offset in each item, even when block numbers change.

Use `ds.frame_timing(frame)?` to read the acquisition number, start,
representative reference time, acquisition duration in milliseconds and
one-based temporal position from [Frame Content](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html).
The zero-based argument selects a stored frame. The two timestamps
retain their own precision and offsets. Use the enclosing dataset for
`effective_offset_minutes` when the timestamp has no explicit offset.
Acquisition duration is independent of cine playback speed.

`ds.set_frame_timings(&timings)?` replaces these five fields together,
one `FrameTiming` per frame in storage order. A `None` field clears that
attribute. The setter and checked I/O check required timing for ORIGINAL
frame types, including the legacy conversion and whole-slide exceptions.
Enhanced PET and functional MR require a temporal position and a named
stack when validating functional groups.

Read `ds.frame_stack_position(frame)?` for the Stack ID and one-based
In-Stack Position Number of a zero-based frame. These are stored in Frame
Content and may differ from the dimension ordinals. For a repeated
[stack position](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.2.html),
checked file I/O and `Concatenation::new` compare available patient
positions, orientations, pixel spacing and slice thickness numerically.
An attribute absent on both frames provides no geometry to compare.

Use `set_frame_dimensions` after setting the image frames and the
attributes you want to index. Supply one `DimensionIndex` per dimension
in priority order, with one positive ordinal per stored frame. For example,
a two-frame stack stored in reverse position order can be indexed as follows.

```rust
use dicos::{tag, Dataset, DicosError, DimensionIndex, StackPosition};

fn index_stack(ds: &mut Dataset, organization: &str) -> Result<(), DicosError> {
    ds.set_frame_stack_positions(&[
        StackPosition { id: "A", position: 2 },
        StackPosition { id: "A", position: 1 },
    ])?;
    let content = Some(tag::FRAME_CONTENT_SEQUENCE);
    let stack = DimensionIndex::new(organization, tag::STACK_ID, content, &[1, 1]);
    let mut position = DimensionIndex::new(
        organization, tag::IN_STACK_POSITION_NUMBER, content, &[2, 1],
    );
    position.label = Some("Position");
    ds.set_frame_dimensions(&[stack, position])
}
```

The setter replaces the dimension definitions, organization list and
per-frame indices together. Other frame content, shared groups and pixel
data are preserved. Use `None` for the group when indexing a functional
group itself. Set `private_creator` or `functional_group_private_creator`
for private pointers. The caller supplies the indexed attributes and
assigns ordinals consistently across related instances, including a
distinct ordinal for missing values. See
[PS3.3 C.7.6.17](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.17.html).

```rust
use dicos::{Dataset, DicosError};

fn print_dimensions(ds: &Dataset, frame: usize) -> Result<(), DicosError> {
    for dim in ds.frame_dimensions(frame)? {
        println!("{} index {}", dim.pointer, dim.index);
        for element in dim.elements(ds, frame)? {
            println!("{:?}", element.value);
        }
    }
    Ok(())
}
```

These accessors follow [PS3.3 C.7.6.16](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.16.html)
and [C.7.6.17](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.17.html).
They check the requested frame's metadata. They do not validate every
dimension organization or IOD requirement.

## Transfer Syntaxes

The default `write` function normalizes Implicit VR Little Endian and
Explicit VR Big Endian input to Explicit VR Little Endian. Signed 16-bit
samples retain their two’s-complement bits in `u16`.

For [Implicit VR Little Endian](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_A.html)
output, use `dicos::write_implicit_vr(&mut output, &ds)?`. This works on native
datasets, including those read from deflated files. Decode encapsulated
pixels first. [File metadata](https://dicom.nema.org/medical/dicom/current/output/chtml/part10/chapter_7.html)
stays explicit. The dataset and nested items use 32-bit value lengths
without VR codes. The original dataset is unchanged.

The writer rejects VR conflicts such as a legacy string at a registered
sequence address. Private and unknown scalar values may read back as raw
bytes. The writer uses undefined-length sequences so the reader can recover
item structure without a private dictionary. The reader treats unknown
undefined-length implicit elements as sequences and keeps unknown
defined-length values opaque. Use explicit output when preserving unknown
VRs matters.

Use `transfer::ENCAPSULATED_UNCOMPRESSED` for
[Encapsulated Uncompressed Explicit VR Little Endian](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.11.html).
Each frame occupies one OB fragment. Binary frames start on a fresh byte.
Supply unpadded bytes when constructing `PixelData::encapsulated` directly.
The writer pads each item to an even length. With complete pixel metadata
the reader removes this pad before exposing the frame or rebuilding offsets.
The `encapsulated-uncompressed` registry codec uses 16-bit grayscale words.
Use the dataset accessors for other layouts, since a single padded 8-bit
pixel and a single 16-bit pixel have the same item length.

Both DEFLATE syntaxes use the Rust backend of `flate2` without optional features.

- [Deflated Explicit VR Little Endian](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.5.html)
  keeps native pixels. Set `TRANSFER_SYNTAX_UID` to `transfer::DEFLATED_EXPLICIT_VR`
  before writing. The reader uses the File Meta Information Group Length to
  locate the stream and applies the per-element limit to inflated values.
  Permissive `parse` also accepts the verified CRC and size footer in pydicom's
  `image_dfl.dcm` and complete odd-length streams missing the final zero pad
  (observed with DCMTK 3.7.1). Checked `parse_dicos` rejects both deviations.
  Both readers require a complete final DEFLATE block.
- [Deflated Image Frame Compression](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.13.html)
  uses `transfer::DEFLATED_IMAGE_FRAME` with one fragment per frame.
  The `deflate` registry codec writes 16-bit grayscale and reads 8 or 16 bits
  based on expanded size. Use `deflate::encode_frame(bytes, writer)` and
  `deflate::decode_frame(data, expected_bytes)` for other native layouts,
  including bit-packed masks. Exclude item padding from both byte counts.
  To reuse a native buffer, call `deflate::decode_frame_into(data, &mut bytes)`.
  For repeated frames, reuse `deflate::FrameEncoder::new(level)?` and
  `deflate::FrameDecoder::default()`. The encoder's `encode_into` returns
  the number of compressed bytes written before padding. On `WriteZero`,
  retry with a larger buffer. Pass the compressed slice and an exact-sized
  native buffer to `decode_into`. Each call resets codec state, even after errors.
  To stream one frame, use `deflate::encode_frame_from(reader, level, writer)`
  or `deflate::decode_frame_to(reader, expected_bytes, writer)`. Limit the
  reader to one frame including any item padding on decode. Discard output
  on error, since length and padding checks can fail after writing.
  The buffer must fit the decoded frame exactly. Discard its contents on error
  because the final stream and padding checks follow the pixel writes.

For native one-bit images the API exposes one 0 or 1 per sample. The writer
packs frames consecutively, padding only the complete Pixel Data element.
For one item per encapsulated frame with an empty Basic Offset Table,
`Dataset::set_extended_offsets()` adds 64-bit offsets and lengths. The writer
rebuilds both tables. The reader checks item boundaries and removes frame padding
when the length excludes it. If Encapsulated Pixel Data Value Total Length
(7FE0,0003) is present, the reader checks it and the writer updates it
after edits. `PixelData::encapsulated_value_length()` includes padding
between frames and excludes the final pad byte and item headers.

Use `dicos::write_fragmented(&mut output, &ds, 64 * 1024)?` to stream
JPEG, JPEG-LS or JPEG 2000 frames as [bounded fragments](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.html)
without decoding them. Supply complete compressed frames. The limit is the
even payload size in bytes, excluding the eight-byte item header. Only the
final fragment of a frame may need padding. The writer replaces the original
offset tables in the output with a Basic Offset Table that accounts for
every fragment header. It leaves that table empty if its length or the
start of any frame exceeds 32 bits. The source dataset stays unchanged.
Use `write` for RLE, Encapsulated Uncompressed and per-frame DEFLATE, which
require one item per frame.

For encapsulated images the reader groups fragments using the Basic Offset
Table. With an empty table it joins single-frame data, or uses one fragment
per frame when the counts match. For fragmented multi-frame JPEG, JPEG-LS and
JPEG 2000 it checks codestream markers at item boundaries against NumberOfFrames.
It skips length-delimited marker segments so embedded thumbnails and binary
comments cannot create false frame boundaries. Ambiguous boundaries return
a validation error.

For [JPEG 2000 Part 2 collections](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.4.html),
use `Dataset::number_of_frames()` for logical frames. `PixelData::num_frames()`
counts stored codestreams. The grayscale and RGB frame accessors inspect
collection headers and decode the collection containing the requested frame.
Repeated requests within one collection repeat that work. The grayscale
registry accepts a single reconstructed component through 16 bits under
both Part 2 UIDs. Use `jpeg-2000-mc` or `jpeg-2000-mc-signed` for reversible
16-bit encoding. Signature detection selects the general Part 2 UID
(`.93`) for raw Annex J streams. For RGB or multiple logical frames,
use the dataset accessors.

With `jpeg2k`, pass `transfer::JPEG_2000_MC_LOSSLESS` or `transfer::JPEG_2000_MC`
to the integer grayscale, RGB or YBR_FULL setters through 38 bits. Both
write reversible 5/3 component transforms. For 33–38 bits use
`set_gray64_frames_with_precision`, `set_signed_gray64_frames_with_precision`,
`set_rgb64_frames_with_precision` or `set_ybr_full64_frames`. Above 34 bits
the encoder skips spatial decomposition to limit coefficient growth.
At 38 bits the writer groups frames when their transformed coefficients
fit 37 magnitude planes. On overflow it retries that group as individual
frames. Single-frame collections use independent offsets for each channel
and tile. With zero origins, zero spatial decomposition levels and no
explicit tile size, the writer subdivides tiles containing both 38-bit
endpoints in the same channel. It returns an error if the resulting grid
would exceed 65,535 tiles. Explicit grids must already separate these values.
Both readers support reversible matrices and
dependency transforms. The general syntax also reads irreversible 9/7,
matrix and dependency transforms. `write_fragmented` uses an empty Basic Offset Table
because frame starts can fall inside a codestream.

For explicit coding options use `set_jpeg2k_mc_gray_frames` or
`set_jpeg2k_mc_rgb_frames`. Reversible coding selects `.92`. Scalar quantization
selects `.93` and uses 9/7 spatial coding. Across frames, the default is
5/3 for reversible and 9/7 for irreversible coding. Set
`options.part2_transform = Jpeg2kComponentTransform::PreviousFrame` to
encode differences independently for each channel. Prediction restarts at
each collection boundary. Both setters accept 33–38 bit samples with
reversible and irreversible Annex J wavelets, prediction, matrices and
dependencies, including tile overrides. Lossy coding uses single-precision
spatial coefficients and can lose low bits before quantization. Fixed-size transforms preserve the requested
group size and return an error on overflow. Automatic endpoint tiling
requires an empty tile override map.
Use `i64` for signed grayscale and `u64` for unsigned grayscale or RGB.
Set `num_decomp_levels` to zero to avoid spatial coefficient growth.
Prediction restarts if a 38-bit group needs to be split. Lossy prediction can accumulate error within a
collection. Fixed `ReversibleMatrix` and `ReversibleDependency` arrays
select the collection size from the coefficient count. The frame count must
be a multiple of that size. Both use lossless quantization.
For scalar quantization, `IrreversibleDependency` accepts fractional weights
and `IrreversibleMatrix` accepts separate analysis and synthesis arrays.
Rectangular matrices can reduce or expand the number of coded planes.
Fixed transforms permit up to 16,384 components and 2²⁴ samples per collection
for both counts. Automatic grouping keeps the 256-component limit. The dataset
frame count always describes the reconstructed images.

Use `options.part2_tile_transforms` to select transforms by zero-based tile
index in raster order. The same overrides apply to every collection. A
fixed-size transform on any tile sets the group size for all tiles. The
default and every override must agree on plane counts and quantization mode.

For lossy collections the writer appends `ISO_15444_1` and the ratio of all allocated sample bytes
to the combined codestream lengths. Pass signed grayscale samples directly.
RGB channels are unsigned and transformed independently.

```rust
use dicos::{Dataset, GrayImage, Jpeg2kOptions, Jpeg2kQuantization, Jpeg2kQuantizationStep};

let frames = [0i16, -10, 20].map(|v| GrayImage::from_data(16, 16, vec![v; 256]).unwrap());
let mut options = Jpeg2kOptions::default();
options.precision = 12;
options.signed = true;
options.quantization = Jpeg2kQuantization::ScalarDerived(Jpeg2kQuantizationStep {
    exponent: 16,
    mantissa: 0,
});
let mut ds = Dataset::new();
ds.set_jpeg2k_mc_gray_frames(&frames, &options)?;
# Ok::<(), dicos::DicosError>(())
```

Some JPEG-family files use implicit VR headers throughout the dataset despite
declaring an explicit transfer syntax. When the first registered body tag
has an even implicit length below 256 that cannot be a VR, the reader keeps
the JPEG transfer syntax and reports `ParseWarning::ImplicitVrInJpegDataset`.
Rewriting restores explicit headers. Separately, [undefined-length UN
sequences](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.2.2.html)
use implicit VR little endian inside their items, even in an explicit or
big-endian file. The reader and writer preserve those items.

JPEG 2000 accepts single- and multi-tile grayscale samples at 1–38 bits, signed or
unsigned, with all five progression orders. The lossless UID requires the reversible
5/3 transform. The general UID also accepts irreversible 9/7 with scalar
derived or expounded quantization. Set `opts.preview_layers = vec![8, 4]`
to encode [two previews](../jpeg2k/README.md#progressive-quality-layers)
followed by the full reconstruction. The default is one layer. The DICOS
reader reconstructs all layers. To prioritize regions in the previews,
add `Jpeg2kRegionOfInterest` rectangles to `opts.regions_of_interest`.
See [Maxshift and decoder limits](../jpeg2k/README.md#regions-of-interest)
before using this option with external readers.

For 33–38 bits stored, use `set_jpeg2k_gray64_frames` or
`set_jpeg2k_rgb64_frames` with `Jpeg2kOptions`. These write the
[40-bit allocation](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.4.html).
Read it with `gray64_frame` or `rgb64_frame`. The Rust containers are
`GrayImage<u64>` and `RgbImage64`. Signed grayscale words are sign-extended
to 64 bits. The [coefficient limits](../jpeg2k/README.md#wide-grayscale-rgb-and-native-planes)
can prevent lossless encoding of some inputs near the precision limit.

For 17–32 bits stored, use `set_jpeg2k_gray32_frames` or
`set_jpeg2k_rgb32_frames` with `Jpeg2kOptions`. These methods set Bits
Allocated to 24 or 32. Read with `gray32_frame` or `rgb32_frame`.
For full-range lossless encoding the `set_gray32_frames`,
`set_signed_gray32_frames` and `set_rgb32_frames` methods also accept
`transfer::JPEG_2000_LOSSLESS`. See the [wide sample interoperability
limits](../jpeg2k/README.md#wide-grayscale-rgb-and-native-planes).

For up to 16 bits, use `Dataset::set_jpeg2k_frames(frames, &opts)` for grayscale or
`Dataset::set_jpeg2k_rgb_frames_with_options(frames, &opts)` for RGB.
Both use lossless compression by default. Set `opts.signed = true` for
signed grayscale with sign-extended samples cast to `u16`. For lossy
encoding, select `Jpeg2kQuantization::ScalarDerived(step)` or
`Jpeg2kQuantization::ScalarExpounded(vec![step])` with a
[`Jpeg2kQuantizationStep`](../jpeg2k/README.md#lossy-encoding).
Both scalar modes select the general JPEG 2000 UID and set Lossy Image
Compression to `01`. Recompressing losslessly preserves prior lossy history.

The following UIDs are recognized. Codec availability depends on crate features.

| Transfer Syntax | UID | Compressed | Codec Crate |
|-----------------|-----|------------|-------------|
| Implicit VR Little Endian | `1.2.840.10008.1.2` | No | -- |
| Explicit VR Little Endian | `1.2.840.10008.1.2.1` | No | -- |
| Explicit VR Little Endian Extended | `1.2.840.10008.1.2.1.64` | No | -- |
| Encapsulated Uncompressed Explicit VR Little Endian | `1.2.840.10008.1.2.1.98` | No | -- |
| Explicit VR Big Endian (Retired) | `1.2.840.10008.1.2.2` | No | -- |
| RLE Lossless | `1.2.840.10008.1.2.5` | Yes | `jpegrle` |
| JPEG Lossless (Process 14) | `1.2.840.10008.1.2.4.57` | Yes | `jpegli` |
| JPEG Lossless First-Order (Process 14, SV1) | `1.2.840.10008.1.2.4.70` | Yes | `jpegli` |
| JPEG-LS Lossless | `1.2.840.10008.1.2.4.80` | Yes | `jpegls` |
| JPEG-LS Near-Lossless | `1.2.840.10008.1.2.4.81` | Yes | `jpegls` |
| JPEG 2000 Lossless | `1.2.840.10008.1.2.4.90` | Yes | `jpeg2k` |
| JPEG 2000 | `1.2.840.10008.1.2.4.91` | Yes | `jpeg2k` |
| JPEG 2000 Part 2 Lossless | `1.2.840.10008.1.2.4.92` | Yes | `jpeg2k` |
| JPEG 2000 Part 2 | `1.2.840.10008.1.2.4.93` | Yes | `jpeg2k` |
| [JPIP Referenced](#jpip-referenced-images) | `1.2.840.10008.1.2.4.94` | External | `jpeg2k` |
| JPIP Referenced Deflate | `1.2.840.10008.1.2.4.95` | Dataset and external | `flate2`, `jpeg2k` |
| JPIP HTJ2K Referenced | `1.2.840.10008.1.2.4.204` | External | `htj2k` |
| JPIP HTJ2K Referenced Deflate | `1.2.840.10008.1.2.4.205` | Dataset and external | `flate2`, `htj2k` |
| JPEG XL Lossless | `1.2.840.10008.1.2.4.110` | Yes | `jpeg-xl` |
| JPEG XL JPEG Recompression | `1.2.840.10008.1.2.4.111` | Yes | `jpeg-xl` to recover JPEG, `jpeg-xl-encode` to transcode Baseline |
| JPEG XL | `1.2.840.10008.1.2.4.112` | Yes | `jpeg-xl` for Modular, `jpeg-xl-encode` for VarDCT |
| HTJ2K Lossless | `1.2.840.10008.1.2.4.201` | Yes | `htj2k` |
| HTJ2K Lossless RPCL | `1.2.840.10008.1.2.4.202` | Yes | `htj2k` |
| HTJ2K | `1.2.840.10008.1.2.4.203` | Yes | `htj2k` |
| JPEG Baseline (Process 1) | `1.2.840.10008.1.2.4.50` | Yes | `color-jpeg` (8-bit grayscale and color) |
| [Retired non-hierarchical JPEG](#retired-jpeg-processes) | `1.2.840.10008.1.2.4.{52–56,58}` | Yes | `jpeg-extended` |
| [Hierarchical DCT JPEG](#hierarchical-dct-jpeg) | `1.2.840.10008.1.2.4.{59–64}` | Yes | `jpeg-extended` |
| [Hierarchical JPEG Lossless](#hierarchical-jpeg-lossless) | `1.2.840.10008.1.2.4.{65,66}` | Yes | `jpeg-extended` |
| JPEG Extended (Process 2 & 4) | `1.2.840.10008.1.2.4.51` | Yes | `jpeg-extended` (8/12-bit grayscale and color decoding) |
| Deflated Explicit VR Little Endian | `1.2.840.10008.1.2.1.99` | Yes | `flate2` |
| Deflated Image Frame Compression | `1.2.840.10008.1.2.8.1` | Yes | `flate2` |

```rust
use dicos::transfer::{self, TransferSyntax};

let ts = TransferSyntax::new(transfer::JPEG_LS_LOSSLESS);
assert!(ts.is_encapsulated());
assert!(ts.is_jpeg_ls());
assert!(ts.is_explicit_vr());
println!("{}", ts.name()); // "JPEG-LS Lossless"
```

## Library Usage

Add `dicos` to your `Cargo.toml`:

```toml
[dependencies]
dicos = "1.0"

# Enable compression codecs as needed:
# dicos = { version = "4.0", features = ["all-codecs"] }
```

### Reading a DICOS File

```rust
use std::fs::File;
use std::io::BufReader;
use dicos::reader;

let file = File::open("scan.dcs")?;
let ds = reader::parse(BufReader::new(file))?;

println!("Modality: {}", ds.modality());
println!("Dimensions: {}x{}", ds.columns(), ds.rows());
println!("Frames: {}", ds.number_of_frames());
println!("Bits Allocated: {}", ds.bits_allocated());
println!("Transfer Syntax: {}", ds.transfer_syntax());
```

### JPIP referenced images

[JPIP transfer syntaxes](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.4.html)
store a Pixel Data Provider URL in (0028,7FE0). All four support raw
datasets and Part 10 files without enabling codecs. `is_jpip()` identifies
these syntaxes and `is_deflated()` indicates compression of the dataset
body. The codec registry has no inline frame adapter for these UIDs.

```rust
use dicos::{tag, transfer, Dataset, Vr};

let mut ds = Dataset::new();
ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "17");
ds.set_jpip_reference(
    transfer::JPIP_REFERENCED_DEFLATE,
    "https://example.org/jpip?target=image.jp2",
)?;
assert_eq!(ds.jpip_frame_url(16)?,
           "https://example.org/jpip?target=image.jp2&stream=17");
# Ok::<(), dicos::DicosError>(())
```

`set_jpip_reference` requires a dataset without inline pixels or offset
tables. It never uploads or discards image data. The reader checks the
HTTP(S) scheme and basic URL syntax. Treat the URL as untrusted and apply
your application's network policy before fetching anything. The library
performs no network requests.

Pass a complete full-resolution response to
`ds.decode_jpip_frame(&bytes)?`. It checks the image dimensions and
component layout against the dataset and returns native planes in
`u64` words. Cast signed samples to `i64`. Enable `jpeg2k` for JP2 and raw JPEG 2000
with .94 and .95. Enable `htj2k` for JPH and raw HTJ2K
with .204 and .205. The decoder expects one or three components and at
most 2^26 total samples.

For `image/jpt-stream`, call `ds.decode_jpt_frame(csn, &[&first, &second])?`
with the codestream identifier carried in the messages and the response
bodies from one target. Each body must include its end-of-response
message. A frame can span several responses. The decoder requires complete
tile data and a complete main header. It ignores metadata messages, accepts
identical retransmissions and rejects conflicting data. The message CSn
and the one-based `stream` URL parameter are separate inputs. Multi-tile
streams with main-header packed packet headers (PPM) require a tile-part
length table (TLM) to restore the original order unless all PPM records
are byte-identical and the tile bins account for every record. For JPP,
use SOD markers to separate successive parts in each tile header.

For `image/jpp-stream`, call `ds.decode_jpp_frame(csn, &[&first, &second])?`
with the same response and CSn conventions. Supply a complete main header,
all tile headers and all precincts. JPP supports inline headers, PPM with
the same order requirements as JPT, and tile-header packing (PPT). Retain
SOD markers between successive sets of PPT indices. Both APIs
return native component planes.

For a preview, `ds.decode_jpp_preview(csn, &responses, 2, None)?` omits
the two finest resolutions. A 768 × 512 frame at the grid origin yields
192 × 128 samples per full-resolution component. The response can omit
precincts belonging to the discarded resolutions. Pass
`std::num::NonZeroU16::new(1)` in place of `None` to request only the
first quality layer. For a multi-layer tile, each required precinct then
needs only a contiguous prefix through that layer. Main and tile headers
must still be complete. The dataset dimensions describe the original frame.

To read a region of that preview, use
`ds.decode_jpp_window(csn, &responses, 2, None, 11..39, 17..66)?`.
The ranges start at the reduced image's top-left corner and exclude the
endpoints. This example returns a 28 × 49 region. The output retains its
absolute reference-grid origin and native component sampling. The server
may omit tiles outside the region and precincts that contribute no
coefficients to it. Keep neighboring precincts needed by wavelet synthesis.
The decoder rejects empty or out-of-bounds ranges and missing dependencies.

The same reduction, layer limits and region coordinates apply to
`ds.decode_jpt_preview(csn, &responses, 2, None)?` and
`ds.decode_jpt_window(csn, &responses, 2, None, 11..39, 17..66)?`.
JPT needs a contiguous prefix through the last required packet of each
intersecting tile. Include any intervening packets in codestream order.
A tile requested in full at all layers needs its completion flag. Tiles
outside the region may be absent or partial, including when the main
header carries PPM and TLM. For a complete JP2, JPH or raw codestream, use
`ds.decode_jpip_preview(&bytes, 2, None)?` or
`ds.decode_jpip_window(&bytes, 2, None, 11..39, 17..66)?`.

#### JPIP HTTP channels

With either feature, create a sequential channel for a single provider using
`ds.jpip_session(dicos::JpipStream::Jpp, 32 * 1024 * 1024)?`. Use
`JpipStream::Jpt` for tile responses. The byte limit applies to cached
response bodies. Enforce transport limits separately in your HTTP client.

1. Build the first GET URL with `session.frame_url(0)?` or request a
   rectangle with `session.window_url(0, (192, 128), 11..39, 17..66, None)?`.
   The index is zero-based. The dimensions describe the rendition grid.
2. Send the URL with your HTTP client. Inspect any returned `JPIP-fsiz`,
   `JPIP-roff` and `JPIP-rsiz` adjustments before decoding a window.
   Pass a successful response to
   `session.accept_response(content_type, cnew, body)?`. Use the
   Content-Type value, optional JPIP-cnew value and dechunked bytes
   including the end-of-response message.
3. Use the returned `JpipEnd` to decide whether to request more data.
   A byte limit can require another request. Build a fresh URL each time
   so it uses the assigned channel ID and path. Decode with
   `session.decode_frame(csn)?`, `session.decode_preview(csn, 2, None)?`
   or `session.decode_window(csn, 2, None, 11..39, 17..66)?` for either
   stream type. The wire CSn is independent of the outgoing frame selector.
   For packed main-header records (PPM) across multiple tiles without a
   tile-part length table (TLM), use
   `session.decode_with_order(csn, 2, None, Some((11..39, 17..66)), &order)?`
   with a trusted index from that codestream. Include the zero-based tile
   index of every tile-part in original order, even outside the window.
   Arrival order can differ and using it can silently corrupt pixels.
4. Send the GET URL returned by `session.close_url()` if present.

Use `JpipSession::adjusted_window` for the effective response grid and
bounds. `JpipSession::tile_part_order` derives an ordering from trusted
SOT records and their original offsets. The caller supplies transport
and verifies that the index belongs to the requested stream.

The channel supports [T.808](https://www.itu.int/rec/T-REC-T.808) HTTP
transport on the provider origin. It rejects host and port overrides,
auxiliary transports and channel IDs or path segments outside the URI
unreserved character set. Only the initial URL includes the provider's
target query fields. A stateless response replaces earlier stateless
data. A session-limit EOR leaves cached bytes available for decoding
until the next successful response. After a failed exchange, start a
fresh session because the server may have advanced its cache model.

### Raw datasets

Use `parse_dataset` and `write_dataset` when the enclosing protocol supplies
the [transfer syntax](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_10.html).
The input must start at the first element and end at the dataset boundary.
A length-delimited stream can use `Read::take`. These APIs omit the Part 10
preamble, DICM prefix and File Meta Information. The parser records the
supplied UID in memory so pixel accessors can choose the correct decoder.

```rust
use dicos::{parse_dataset, transfer, write_dataset, DicosError};

fn convert_native(bytes: &[u8]) -> Result<Vec<u8>, DicosError> {
    let ds = parse_dataset(bytes, transfer::IMPLICIT_VR_LITTLE_ENDIAN)?;
    let mut output = Vec::new();
    write_dataset(&mut output, &ds, transfer::EXPLICIT_VR_LITTLE_ENDIAN)?;
    Ok(output)
}
```

Native output supports implicit and explicit VR little endian, deflated
explicit VR and the [retired explicit VR big endian layout](https://dicom.nema.org/dicom/2013/output/chtml/part05/sect_A.3.html).
Encapsulated frames require their existing transfer syntax. Neither function
transcodes compressed samples. Use `parse_dataset_with_warnings_and_limit`
to set a per-element byte limit and collect warnings. Use `parse` and `write`
when working with complete Part 10 files.

### Accessing Data Elements

```rust
use dicos::{reader, tag, types::Value, vr::Vr};

let ds = reader::parse(std::fs::File::open("scan.dcs")?)?;

// String elements
if let Some(name) = ds.get_string(tag::PATIENT_NAME) {
    println!("Patient: {name}");
}
if let Some(manufacturer) = ds.get_string(tag::MANUFACTURER) {
    println!("Manufacturer: {manufacturer}");
}

// Numeric elements
if let Some(rows) = ds.get_u16(tag::ROWS) {
    println!("Rows: {rows}");
}

// Iterate all elements in tag order
for (tag, elem) in ds.iter() {
    println!("{tag} {}: {:?}", elem.vr, elem.value);
}
```

### Character sets

Read and write text as Rust strings. For SH, LO, ST, PN, LT, UC and UT,
the reader uses [Specific Character Set (0008,0005)](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.html#sect_C.12.1.1.2).
Sequence items inherit the parent declaration unless they supply their own.
Supported mappings include UTF-8, GBK, GB18030, the listed ISO 8859 alphabets,
Thai, Japanese and ISO 2022 code extensions. Decoding precedes value splitting
so a byte inside a multibyte character cannot split the value.

With Japanese IR 13, byte 0x5C represents a yen sign in ST, LT and UT.
It separates values in multi-valued fields. The ISO 2022 writer restores
the initial character set at the boundaries specified by
[PS3.5 §6.1.2.5.3](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/chapter_6.html).

Checked DICOS I/O validates declarations in each item and checks that
decoded text can be encoded before writing. Use plain Rust strings without
escape sequences. Checked reads require a declaration for non-ASCII text
and check ISO 2022 resets. The writer can add a UTF-8 declaration for new
datasets.

For compatibility the recovery reader `parse` accepts undeclared UTF-8. Undecodable fields
remain `Value::Bytes` and bypass text conversion on write. The writer adds
`ISO_IR 192` for undeclared non-ASCII strings without changing the input
dataset. With a declaration, it returns a validation error if a string
cannot be represented. Changing a declaration does not transcode opaque bytes.

### Graphics and ROI overlays

`ds.overlay_groups()` lists the even groups from 0x6000 through 0x601E
containing embedded masks or separate [Overlay Data](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.9.2.html).
`ds.overlay(group)?` borrows a separate plane or extracts an embedded mask. Its `frame(index)` returns an iterator
of row-major booleans or `None` when the overlay does not cover that image
frame. The signed origin is a one-based row and column. The mask retains its
own dimensions, even where it extends beyond the image.

Use `ds.set_overlay(group, kind, origin, first, &masks)?` with
`GrayImage<bool>` masks. For [multi-frame images](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.9.3.html),
`None` shares one mask across all frames. `Some(i)` places consecutive masks
starting at zero-based image index `i`. The setter removes stale ROI statistics.
For [legacy embedded overlays](https://dicom.nema.org/medical/dicom/2004/printed/04_03pu3.pdf)
the plane must span the single-channel image and use a bit outside the
stored sample range. Native, encapsulated uncompressed, frame-deflated and
RLE pixels retain these bits. Call `ds.separate_overlay(group)?` before
transcoding to another codec. This copies the mask into Overlay Data and
leaves the original pixel words intact, including their unused bits.
Separate overlay reads tolerate excess even-length zero padding.

### Icon images

For private GEIIS thumbnails in GE and Siemens files, use
`ds.geiis_icon_frame()?` with `jpeg-extended`. It returns the unsigned
monochrome JPEG samples independently of the main image transfer syntax.
The reader preserves the private JPEG as OB bytes. Writing replaces a
missing fragment wrapper in a fixed-size item with a defined byte length.
For MR thumbnails where all blocks carry the same out-of-range DC offset,
reconstruction can differ from libjpeg-turbo by one sample level.

`ds.icon_image()?` borrows the optional thumbnail. Read monochrome samples
with `icon.gray_frame(0)?` or palette colors with `icon.rgb_frame(0)?`.
To attach a thumbnail, build a single-frame dataset with `set_gray_frames`
or `set_palette_frames`, then call `ds.set_icon_image(icon)?`. Native icons
can accompany compressed images. Encapsulated icons use the parent codec.
Replace or remove a compressed icon before changing the parent codec.

These helpers check the [default icon rules](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.html#sect_C.7.6.1.1.6).
For an IOD with different requirements, access `tag::ICON_IMAGE_SEQUENCE`
through `get_sequence`. Nested pixel data uses the item's own sample layout.

### Working with Pixel Data

```rust
use dicos::{reader, tag, types::Value};

let ds = reader::parse(std::fs::File::open("scan.dcs")?)?;

if let Some(pd) = ds.pixel_data() {
    println!("Frames: {}", pd.num_frames());
    println!("Compressed: {}", pd.is_compressed());

    if !pd.is_compressed() {
        // Native pixel data -- access raw u16 values
        let pixels = pd.flat_data().unwrap();
        println!("Total pixels: {}", pixels.len());

        // Access individual frames
        let frame0 = pd.frame(0).unwrap();
        println!("Frame 0 pixels: {}", frame0.data.len());
    }
}
```

### Building and Writing Datasets

```rust
use dicos::types::{Dataset, Element, Value};
use dicos::{tag, vr::Vr, writer};

let mut ds = Dataset::new();
ds.put_string(tag::PATIENT_NAME, Vr::PN, "DOE^JOHN");
ds.put_string(tag::MODALITY, Vr::CS, "CT");
ds.put_u16(tag::ROWS, Vr::US, 512);
ds.put_u16(tag::COLUMNS, Vr::US, 512);
ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);

let mut output = std::fs::File::create("output.dcs")?;
let bytes_written = writer::write(&mut output, &ds)?;
println!("Wrote {bytes_written} bytes");
```

### Using Codecs for Compressed Pixel Data

```rust
use dicos::codec_registry;

// Look up a codec by name
if let Some(codec) = codec_registry::codec_by_name("jpeg-ls") {
    println!("Codec: {}", codec.name());
    println!("TS UID: {}", codec.transfer_syntax_uid());
}

// Look up a codec by transfer syntax UID
use dicos::transfer;
if let Some(codec) = codec_registry::codec_for_transfer_syntax(transfer::RLE_LOSSLESS) {
    println!("Found codec: {}", codec.name());
}

// Decode a compressed frame (auto-selects codec from transfer syntax)
let decoded_pixels = codec_registry::decode_frame(
    &compressed_data,
    width,
    height,
    transfer::JPEG_2000_LOSSLESS,
)?;

// Encode using the GrayImage type
use dicos::GrayImage;
let img = GrayImage::from_data(512, 512, pixel_vec).unwrap();
let mut buf = Vec::new();
codec.encode(&img, &mut buf)?;
```

For signed JPEG 2000, select `jpeg-2000-signed` (aliases `jpeg2000-signed`
and `j2k-signed`). Set Pixel Representation (0028,0103) to `1` in the dataset.
The lossless UID is the same for both signs. UID lookup encodes unsigned
samples by default and decodes either sign from the codestream.

```rust
use dicos::{codec_registry::codec_by_name, GrayImage};

let samples = [i16::MIN, -1, 0, i16::MAX].repeat(1024);
let words = samples.into_iter().map(|v| v as u16).collect();
let image = GrayImage::from_data(64, 64, words).unwrap();
let codec = codec_by_name("jpeg-2000-signed").unwrap();
let mut frame = Vec::new();
codec.encode(&image, &mut frame).unwrap();
```

### JPEG Baseline and Extended

With `color-jpeg`, use `dataset.set_jpeg_baseline_frames(&frames, 90)?`
to write unsigned 8-bit grayscale. Both grayscale writers take
`GrayImage<u16>` frames, preserve MONOCHROME1 and accept quality 1–100.
Quality 100 still uses lossy compression. The dataset reader checks the
grayscale precision and sample layout before applying any bit masking.

For full-range 8-bit Y, Cb, Cr input, use
`dataset.set_jpeg_baseline_ybr_frames(&frames, 90)?`. Supply one
`YbrImage` triplet per pixel, as returned by `ybr_frame`. The encoder
subsamples chroma horizontally and writes YBR_FULL_422 directly, avoiding
the clipping that an intermediate RGB conversion can introduce.
Use `set_jpeg_baseline_rgb_frames` for RGB input.

For restart markers or per-frame Huffman tables, create
`JpegBaselineOptions::new(quality)`. Set `restart_interval` in minimum
coded units or `restart_rows` in MCU rows. Set `optimize_huffman` to
generate tables from the frame.
For YCbCr, `JpegBaselineOptions::sampling` selects `S444`, `S422` (default),
`S420`, `S440`, `S411`, `S441`, `S410` or `S24`. Direct RGB stays full-resolution.
The defaults use no restart markers and standard tables. Pass the options
by reference to `set_jpeg_baseline_frames_with_options`,
`set_jpeg_baseline_rgb_frames_with_options` (after the color argument)
or `set_jpeg_baseline_ybr_frames_with_options`.

To include metadata, replace the `_with_options` suffix with `_with_metadata`
and pass a reference to `jpeg_markers::Metadata` after the options.
For example, `set_jpeg_baseline_frames_with_metadata(frames, &options, &metadata)`
embeds the same markers in every grayscale frame. The dataset ICC Profile
attribute is unchanged.

For standalone images, `jpeg_extended::encode_pair` and `decode_pair`
preserve two independent planes. Use `encode_cmyk` and `decode_cmyk` for
four ink channels with zero meaning no ink. `CmykColor` selects CMYK
or YCCK with 4:4:4, 4:2:2, 4:2:0, 4:4:0, 4:1:1 or 4:4:1 sampling.
The DCT writers support processes .50–.56. For arithmetic lossless
JPEG at 2–16 bits, use `LosslessOptions::encode_pair` or
`LosslessOptions::encode_cmyk`.

With `jpeg-extended`, use `dataset.set_jpeg_extended_frames(&frames, 12, 90)?`
for lossy 12-bit grayscale at quality 90. The input is a slice of
`GrayImage<u16>`. The precision can be 8 or 12. The registry entry
`jpeg-extended` encodes at 12 bits and quality 90 and decodes both precisions.
The [PS3.5 image pixel table](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.html)
specifies unsigned monochrome for this syntax. The writer emits SOF1.
The receiver accepts SOF0 for compatibility with older files.
For color files outside the table, `rgb_frame` uses the dataset's RGB or YBR
interpretation and checks the JPEG precision against Bits Stored.

For standalone JPEG streams, `jpeg_extended::encode_rgb` accepts an
`RgbImage`, precision, quality and component encoding. Choose `Color::Rgb`
for independent channels or `Color::Ycbcr444`, `Ycbcr422`, `Ycbcr420`,
`Ycbcr440`, `Ycbcr411`, `Ycbcr441`, `Ycbcr410` or `Ycbcr24` for YCbCr. The standalone decoder uses JPEG
markers and component identifiers to return RGB at the stored precision.

```rust
use dicos::{jpeg_extended::{encode_rgb, decode_rgb, Color}, RgbImage};

let image = RgbImage::new(19, 13, [20, 2048, 4095]);
let bytes = encode_rgb(&image, 12, 95, Color::Ycbcr422)?;
let decoded = decode_rgb(&bytes, image.width(), image.height())?;
# Ok::<(), dicos::CodecError>(())
```

### Retired JPEG processes

The `jpeg-extended` feature also reads and writes these fourteen retired
[PS3.6 transfer syntaxes](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_A.html)
for legacy interchange. The UID prefix is `1.2.840.10008.1.2.4.`.
Use the existing active syntaxes for new deployments.

| Suffix | Process | Registry name | Frame marker |
|---|---|---|---|
| 52 | 3, 5 | `jpeg-extended-arithmetic` | SOF9 |
| 53 | 6, 8 | `jpeg-spectral-selection` | SOF2 |
| 54 | 7, 9 | `jpeg-spectral-selection-arithmetic` | SOF10 |
| 55 | 10, 12 | `jpeg-full-progression` | SOF2 |
| 56 | 11, 13 | `jpeg-full-progression-arithmetic` | SOF10 |
| 58 | 15 | `jpeg-lossless-arithmetic` | SOF11 |
| 59 | 16, 18 | `jpeg-extended-hierarchical` | DHP, SOF1, SOF5 |
| 60 | 17, 19 | `jpeg-extended-hierarchical-arithmetic` | DHP, SOF9, SOF13 |
| 61 | 20, 22 | `jpeg-spectral-selection-hierarchical` | DHP, SOF2, SOF6 |
| 62 | 21, 23 | `jpeg-spectral-selection-hierarchical-arithmetic` | DHP, SOF10, SOF14 |
| 63 | 24, 26 | `jpeg-full-progression-hierarchical` | DHP, SOF2, SOF6 |
| 64 | 25, 27 | `jpeg-full-progression-hierarchical-arithmetic` | DHP, SOF10, SOF14 |
| 65 | 28 | `jpeg-lossless-hierarchical` | DHP, SOF3, SOF7 |
| 66 | 29 | `jpeg-lossless-hierarchical-arithmetic` | DHP, SOF11, SOF15 |

For .52–.56 and .59–.64, use `set_jpeg_dct_frames(frames, bits, quality, uid)`
for unsigned grayscale or `set_legacy_jpeg_rgb_frames(frames, bits, quality, uid)`
for independent RGB channels. Both accept 8 or 12 bits and quality 1–100.
These writers are lossy. Spectral selection writes a DC scan and one AC scan per
component. The reader checks the scan headers for successive approximation
to distinguish spectral selection from full progression. The registry
encodes 12-bit grayscale at quality 90.

For .58, pass `transfer::JPEG_LOSSLESS_ARITHMETIC` to `set_gray_frames`,
`set_signed_gray_frames`, `set_palette_frames` or `set_rgb_frames`.
These setters use predictor 1 at 2–16 bits, with no point transform or
restarts. The registry encodes 16-bit words. To choose a predictor (1–7),
point transform, or restart interval, pass `jpeg_extended::LosslessOptions`
to `set_arithmetic_jpeg_gray_frames`, `set_signed_arithmetic_jpeg_gray_frames`
or `set_arithmetic_jpeg_rgb_frames`. The setter rejects a transform that
would discard nonzero bits and an interval exceeding 65,535 samples per
component. A failed encode leaves the dataset unchanged.

```rust
use dicos::{jpeg_extended::LosslessOptions, Dataset, GrayImage};

let mut ds = Dataset::new();
let frame = GrayImage::new(32, 16, -1024i16);
let mut options = LosslessOptions::new(12);
options.predictor = 4;
options.restart_rows = 2;
ds.set_signed_arithmetic_jpeg_gray_frames(&[frame], options)?;
# Ok::<(), dicos::DicosError>(())
```

For independent Process 15 tests, set `DICOS_JPEG_XT` to the absolute path
of the `jpeg` executable from [JPEG XT 1.70](https://github.com/thorfdbg/libjpeg/tree/c719010a26ce0c666e98b2acf924ad5fc24b4f5d)
and run `cargo test -p dicos --features jpeg-extended --test jpeg_legacy`.
The tests exchange grayscale and RGB streams in both directions at
2–16 bits. The executable is only used for tests. Version 1.70 initializes
the predictor at full precision even with a point transform, so the
external comparison uses zero transform. A separate Rust test compares
the entropy data against an explicitly reduced-precision frame as specified
in [T.81 H.1.2.1](https://www.w3.org/Graphics/JPEG/itu-t81.pdf).

### Hierarchical DCT JPEG

The encoder writes a half-resolution DCT image and a differential DCT
frame. It restarts each MCU in the differential frame to code absolute DC
coefficients. The decoder also accepts longer restart intervals and streams
without restart markers. It reconstructs up to 255 levels within the scan
and block limits described below, including an
optional final predictive correction as described in
[T.81 Annex J](https://www.w3.org/Graphics/JPEG/itu-t81.pdf).
The correction is encoded losslessly, but the reconstructed image depends
on the DCT decoder's rounding. Use .65 or .66 for exact sample preservation.

Hierarchies may declare heights in the headers or use DNL immediately after
the first scan of each frame. The decoder tracks the reference grid for
each component separately. Base frames can introduce disjoint groups,
and differential frames can regroup components. Each final grid must
match the hierarchy header. Standalone
`jpeg_extended::encode_hierarchical_planes` and
`jpeg_extended::decode_hierarchical_planes` handle 1–255 sequential or
predictive components and 1–4 progressive components.
`jpeg_extended::encode_hierarchical_ybr` takes already sampled YCbCr planes
for all eight hierarchical transfer syntaxes. Both encoders default to
two levels. For a shared schedule, use `encode_hierarchical_planes_with_levels` or
`encode_hierarchical_ybr_with_levels` with a final level count of 2–255.
Each reduction rounds up. Additional levels at 1×1 refine the same grid.

For explicit expansion on each axis, use
`encode_hierarchical_planes_with_expansions` or
`encode_hierarchical_ybr_with_expansions`. Each step selects the same grid
(`0`), horizontal (`0x10`), vertical (`0x01`) or both axes (`0x11`).
For DCT hierarchies the final step can use a predictive correction relative
to the local decoder's reconstructed reference.

For independent component depths, pass a frame schedule to
`encode_hierarchical_planes_with_schedule` or
`encode_hierarchical_ybr_with_schedule`. Each frame lists zero-based plane
indices in scan order. For example, `&[&[0], &[1, 2], &[0], &[0, 1, 2]]`
encodes three levels for plane 0 and two each for planes 1 and 2.
Each plane must appear 1–255 times. A frame can introduce planes or refine
previously introduced planes. All planes in that frame must have the same
number of levels remaining.
For compatibility with JPEG XT 1.70, use the shared schedule. Its decoder
rejects frames that contain only a subset of the hierarchy's components.

For DICOM color images, use
`Dataset::set_legacy_jpeg_rgb_frames_with_color` for RGB or full-range
YCbCr at 4:4:4, 4:2:2, 4:2:0, 4:4:0, 4:1:1, 4:4:1, 4:1:0 or 2:4.
Subsampled modes use
`YBR_FULL_422` for encapsulated pixels. The JPEG frame header specifies
the actual sampling factors. The encoder box-filters chroma and replicates
the edge for incomplete groups. The RGB reader replicates samples after
reconstruction. `jpeg_extended::decode_hierarchical_planes` returns the
native planes in header order before replication and color conversion.

The decoder limits DCT blocks
to 2²¹ per level and 2²³ overall, with at most 1,024 DCT scans.
Full progression normally uses six scans per component per level. When
that would exceed the budget, differential frames use three scans with
DC refinement, allowing 255 grayscale levels.
The JPEG XT tests compare 8- and 12-bit grayscale and RGB images in
both directions, including sequential, spectral and successive
approximation scans. On these test images the two decoders differed by
at most two sample units at 8 bits and three at 12 bits.
A separate grayscale test uses JPEG XT 1.70 to decode all eight processes
at 4 and 255 levels with both 8-bit and 12-bit input. Predictive samples
match exactly. The DCT comparison allows four sample units, or five for
the 255-level 12-bit case.

### Hierarchical JPEG Lossless

Pass `transfer::JPEG_LOSSLESS_HIERARCHICAL` (Huffman) or
`transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC` (arithmetic) to
`set_gray_frames`, `set_signed_gray_frames`, `set_palette_frames` or
`set_rgb_frames`. Both accept 2–16 bits. The registry uses 16 bits.
The encoder writes a half-resolution predictive image followed by a
full-resolution differential frame. Both levels belong to one DICOM frame.

The decoder supports up to 255 predictive levels per component. It accepts explicit heights
and DNL after the first scan of each frame.
For already sampled data, `jpeg_extended::encode_hierarchical_lossless_ybr`
accepts three native planes and preserves their samples without RGB conversion.
The decoder expands
each axis according to EXP, truncating the horizontal average before the
vertical average. It limits each level to 2²⁸ samples, the sum to 2²⁹
samples, and accumulated coding tables to 1 MiB.

The JPEG XT interoperability test reads two-level Huffman and two- and
three-level arithmetic streams at 2–16 bits. It uses patterns that stay
integral during reference filtering. JPEG XT 1.70 rejects hierarchical
headers outside 8 and 12 bits on decode, so the reverse test uses those
two precisions. Neither codec links to the reference executable.

### Lossy compression history

`Dataset::has_lossy_compression()?` reports what the metadata says about the
image's lifetime. It returns `Some(true)` for a flag of `01` or documented
steps, `Some(false)` for `00`, and `None` for unknown history. It does not
inspect the current codestream. Rewriting an image uncompressed does not
erase earlier loss.

`Dataset::lossy_compression_steps()?` returns the recorded steps in order.
Each `LossyCompressionStep` has an optional borrowed method and an optional
numeric ratio. A flag alone yields no steps. Empty positions within a list
keep their indices, and a ratio below one is valid for images that grew
during compression. Both methods work without codec features.

Checked file I/O rejects contradictory flags, unequal lengths of populated
lists, and ratios that are nonpositive or nonfinite. It also rejects an
explicit `00` for DCT JPEG or JPEG XL JPEG Recompression. Use `parse` to
inspect the raw fields in older files.

After a successful lossy encode, the dataset setters set Lossy Image
Compression to `01` and append the method and measured ratio in
[PS3.3 C.7.6.1.1.5](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.6.html)
order. The ratio divides the input sample bytes at the allocated width
by the total encoded frame bytes, excluding item headers and padding.
RGB input counts all three channels before chroma subsampling.

The writers preserve previous steps across lossless rewrites. When only
one of the two history attributes exists, empty entries mark the missing
values. If both contain values but their counts disagree, a lossy setter
returns an error without changing the dataset.

### Creating a lossy copy

When making a new lossy copy of an existing image, call
`record_lossy_derivation` once after encoding, while the copy still has
the source instance UID. Supply a globally unique replacement UID.
For example, with `color-jpeg` enabled and an 8-bit grayscale source:

```rust
use dicos::{Dataset, DicosError, GrayImage};

fn compress_copy(mut copy: Dataset, frames: &[GrayImage<u16>], uid: &str)
    -> Result<Dataset, DicosError>
{
    copy.set_jpeg_baseline_frames(frames, 90)?;
    copy.record_lossy_derivation(uid)?;
    Ok(copy)
}
```

The metadata update requires recorded lossy compression and an existing
Image Type with a primary or secondary designation. It changes the first
value to `DERIVED`, updates the instance UID in the dataset and any file
meta instance UID, and clears the old instance creation date, time and
creator UID. It appends the predecessor reference and the
[Lossy Compression derivation code](https://dicom.nema.org/medical/dicom/current/output/chtml/part16/sect_CID_7203.html)
without changing pixel bytes. A failed metadata update leaves the encoded
copy unchanged. The helper cannot infer the predecessor's encoding or
whether a new compression step occurred. Review signatures, series membership
and IOD-specific attributes separately.

## JPEG XL

Enable `jpeg-xl` or `all-codecs`. The frame readers accept raw codestreams
and JPEG XL containers with a single still image. Each frame occupies one
fragment under [PS3.5 A.4.12](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.12.html).
The registry names `jpeg-xl` and `jxl` select 16-bit grayscale lossless
encoding. Sniffing selects the standalone grayscale decoder. It checks
the oriented dimensions and infers either zero axis with a 64 MiB inferred
output limit. The standalone Modular APIs support axes beyond 65,535
pixels within the sample budget. Above 262,144 pixels on either axis the
writer uses a Level 10 container. Dataset and UID-based codecs retain
the 16-bit Rows and Columns limits.

Use `set_gray_frames`, `set_signed_gray_frames` or `set_rgb_frames` with
`transfer::JPEG_XL_LOSSLESS` or `transfer::JPEG_XL` for reversible Modular
encoding. Stored precision can be 1–16 bits for monochrome and 8–16
bits for RGB in these setters. Single pixels, rows and columns are valid.
The Modular writer uses a raw codestream with 16-bit working buffers through
12 bits and a Level 10 container with wider buffers at 13–24 bits.

For 17–24 bits use `set_jpeg_xl_gray32_frames`,
`set_signed_jpeg_xl_gray32_frames` or `set_jpeg_xl_rgb32_frames` with the
stored precision. They write JPEG XL Lossless with a Level 10 container
and a 24-bit allocation. Read with `gray32_frame` or `rgb32_frame`.
Signed monochrome uses two's-complement words.

For lossy Modular encoding use `set_jpeg_xl_lossy_gray_frames` or
`set_signed_jpeg_xl_lossy_gray_frames` for 2–24 bits and
`set_jpeg_xl_lossy_rgb_frames` for 8–24 bits. Each takes frames, stored
precision and the maximum absolute error per component in stored sample
units. For example, `ds.set_signed_jpeg_xl_lossy_gray_frames(&frames, 12, 2)?`
allows a difference of at most two before rescaling or windowing.
The error must be positive and less than half the sample range. Negative
samples stay negative and nonnegative samples stay nonnegative. The setters
write the general JPEG XL transfer syntax and append the measured ratio
and method `ISO_18181_1` to the compression history.

For perceptual encoding, add `jpeg-xl-encode` explicitly. This feature
enables `jpeg-xl` and the [jixel](https://crates.io/crates/jixel) encoder
and requires Rust 1.94 or later. The existing `all-codecs` and `cli`
features retain their Rust 1.88 minimum.

```rust
use dicos::{Dataset, GrayImage};

let frame = GrayImage::from_data(32, 32, (0..1024).collect()).unwrap();
let mut ds = Dataset::new();
ds.set_jpeg_xl_perceptual_gray_frames(&[frame], 10, 90).unwrap();
let decoded = ds.gray_frame(0).unwrap();
assert_eq!(decoded.num_pixels(), 1024);
```

Use `set_jpeg_xl_perceptual_rgb_frames(&frames, bits, quality)` with
`RgbImage` for color. Both perceptual setters take unsigned 8, 10, 12 or
16-bit samples and quality 1–100. Even quality 100 can lose detail. There
is no per-sample error bound. Frames use progressive VarDCT. A 16-bit
frame consisting entirely of replicated bytes (multiples of 257) uses
reversible Modular to prevent automatic reduction to 8 bits. RGB stacks
with such frames use RGB photometry throughout. Other color stacks use
XYB. An entirely reversible stack adds no lossy compression step.

For XYB frames whose lookup-table profile prevents conversion to the
original device space, the regular RGB readers return linear samples.
With `icc`, `srgb_frame` converts those frames directly from XYB to sRGB,
skipping the dataset transform because there are no device samples to
transform. Other JPEG XL color frames use the dataset profile when present.
Without one, `srgb_frame` uses the codestream color encoding, including
embedded RGB lookup profiles for non-XYB frames. It keeps floating-point
precision until the final 16-bit conversion. Animation, extra channels,
and floating-point source samples are rejected by the dataset readers.

Use `ds.jpeg_xl_icc_profile(index)?` for the original embedded ICC bytes
of a JPEG XL frame. The standalone decoder borrows the same bytes through
`original_icc()`. Both return `None` when the codestream uses a predefined
color encoding. The original profile can differ from `rendered_icc()`,
which describes the decoder's output. Inspect `original_color_encoding()`
for the original declaration. When the transfer function is unknown,
`rendered_icc()` returns an empty vector and native samples remain available.

For standalone JPEG XL files, `JpegXlDecoder::new(&bytes)?` exposes
`bit_depth()` and `extra_channels()`. Use `planar_frame(index)?` to read
the oriented grayscale, RGB or CMY planes followed by extra channels in
declaration order. This keeps spot colors separate and preserves the black
plane of a CMYK image. With `icc`, `rgba_frame` converts CMYK to sRGB using the embedded profile.
Use `decoder.rgba_frame_with_icc(index, &target_profile)?` to convert the
composited frame to an RGB or grayscale ICC profile while retaining alpha association.
Use `decoder.rgba_region_with_icc(index, region, &target_profile)?` for a crop.
Grayscale output repeats the converted value across the three RGB channels.
CMYK converts directly unless spot colors need compositing in sRGB.
Use `planar_frame` for the original separations.

Use `orientation()`, `encoded_dimensions()`, `intrinsic_dimensions()` and
`preview_dimensions()` to inspect geometry before orientation. For HDR,
inspect `tone_mapping()`, `hdr_type()` and `rendered_cicp()`.
With `jpeg-xl-reference`, `decode_jpeg_xl_preview(&bytes)?` returns an
optional oriented RGBA preview without validating the main image.

For random access with `jpeg-xl-reference`, build a
`JpegXlFrameIndex::new(&bytes)?` and call `rgba_frame(index)?` in any order.
Use `frame(index)?` for RGBA plus separate extra channels, including spot inks.
Use `frame_with_selected_extra_channels(index, &[0, 2])?` to return only
the listed extra planes alongside RGBA. Indices must be strictly increasing.
An empty list keeps spot inks out of RGBA. Call `extra_channel_info(source)`
to inspect an original channel descriptor before rendering. Switching
output selections resets the decoder’s cached frame references.
Use `rgba_frame_with_alpha` or `frame_with_alpha` to select straight or
premultiplied RGB without changing the separate extra planes.

Both indexed and progressive decoders expose `basic_info()` for encoded
dimensions, orientation, preview size, source precision, extra channel count,
alpha association, original profile usage and tone mapping. Progressive
decoding returns `None` until the header arrives. Use `original_icc()` for
embedded bytes and `rendered_icc()` for the output profile when available.
The index borrows the input and scans visible frame headers without rendering
pixels. A successful scan does not guarantee that every frame will decode.
Use `duration_ticks`, `frame_name`, `file_offset` and `is_keyframe` to inspect
each entry. The decoder can reuse saved references across seeks. Dependent
frames and Modular corrections may still require decoding earlier layers.

For incremental decoding with the same feature, use `JpegXlProgressiveDecoder`.
Pass each available slice to `feed` and retain the unconsumed suffix. A call
stops at a visible frame boundary or when the decoder needs more bytes.
When `frame_complete()` is true, read `image()`, `frame_name()` and
`frame_duration()` before feeding again. Call `feed(&[])` to drain buffered
frames when no more input remains. Zero bytes consumed without a completed
frame means more input is needed. Call `finish()` to detect a truncated image.
Call `reset()` to discard the current stream and reuse the decoder with the
same settings, including after a decode error.

Between completed frames, `flush()` returns true when a partial rendering
is available through `image()`. Some streams only yield complete frames.
The decoder reuses one oriented RGBA float buffer. By default it skips
embedded previews. Use `JpegXlProgressiveDecoder::with_preview()` to retain
the embedded image separately through `preview()` until reset. Trailing
container metadata remains unchecked. Use
`JpegXlProgressiveDecoder::with_output(alpha, render_spot_colors)` to control
alpha association and spot rendering for previews and completed frames.

For animations that need Modular blend corrections, use
`JpegXlProgressiveDecoder::with_modular_replay()`. It preserves the encoded
alpha association and renders spot inks. To override those defaults, call
`with_replay_output(alpha, render_spot_colors)`. Replay retains up to 512 MiB of input
and reparses the accumulated bytes at each visible frame, which can be
expensive for long animations. Corrections apply to recognized frames only.
Previews and unsupported prefixes use jxl-rs output.

Use `JpegXlProgressiveDecoder::with_extra_channels()` to read all extra
planes in codestream order through `extra_channels()`. This includes
alpha, depth and spot coverage. Spot inks remain separate from RGBA.
The planes follow the same orientation and lifetime as `image()` and
share its 512 MiB limit. This mode enables Modular replay and preserves
encoded alpha association. To allocate output for a subset, use
`JpegXlProgressiveDecoder::with_selected_extra_channels(&[0, 2])?`.
Indices must be strictly increasing. Only selected planes count toward the
output limit alongside RGBA. The decoder may still need other channels
internally for blending. An empty selection returns RGBA without spot inks.

In either extra-channel mode or Modular replay mode, use
`extra_channel_info(index)` after the header to inspect a source channel
by its original index, including unselected channels. Descriptors include
the name, type, depth and sampling shift when the header parser recognizes
the stream. Reset discards descriptors and keeps the output selection.

On a mutable decoder, pass a nonempty `JpegXlRegion` in display coordinates
to `planar_region(index, region)?` or `rgba_region(index, region)?`.
CMYK and some sample corrections require rendering the full frame first.
Use `region.destination_len(stride)?` to size a caller buffer without final
row padding. `rgba_region_into` writes floating-point RGBA pixels and
`extra_channel_region_into` writes a single extra plane in declaration
order. Both preserve floating-point range and leave row padding untouched.
Use `rgba8_region_into` or `rgba16_region_into` for integer RGBA and
`extra_channel8_region_into` or `extra_channel16_region_into` for one
integer extra channel. These methods render a float region first, then
clip and round to the full integer range. NaNs become zero.
For binary16, use `rgba_f16_region_into` or `extra_channel_f16_region_into`
with `half::f16` samples. Values outside 0–1 are preserved within binary16
precision. Strides count pixels for RGBA or samples for a single channel.
Use `set_render_spot_colors(false)` to omit spot inks from RGB output.
For straight or premultiplied output, pass a `JpegXlAlphaMode` to
`rgba_frame_with_alpha` or `rgba_region_with_alpha`. By default, RGBA
retains the alpha association declared by the image.

For grayscale and RGB use `frame_count()` and `rgba_frame(index)?` to
read displayed frames in any order, including animation. Each output is an
oriented `img::Image<[f32; 4]>`. The decoder maps nominal integer ranges to
0–1 and preserves values outside that range. It repeats grayscale across
RGB and supplies opaque alpha when absent. Check `alpha_associated()` for
premultiplication and `rendered_icc()` for the output profile. For animations,
`duration_ticks(index)` uses the time base returned by `animation()`.

Use `encode_jpeg_xl_gray(&image, bits)?` or `encode_jpeg_xl_rgb(&image, bits)?`
for standalone lossless grayscale and RGB stills.
`encode_jpeg_xl_rgba(&image, bits)?` and `encode_jpeg_xl_gray_alpha(&image, bits)?`
write lossless standalone stills from `img::Image<[T; 4]>` and
`img::Image<[T; 2]>` respectively. Use unsigned 8-, 16- or 32-bit words and
one precision of 1–24 significant bits for all channels. Alpha is straight
and colors are preserved even when alpha is zero. These layouts are outside
the [standard DICOM JPEG XL layouts](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.15.html).

For standalone auxiliary channels, pass `encode_jpeg_xl_planar` one gray
or three sRGB planes followed by the extra planes, a common 1–24 bit
precision and a slice of `JpegXlExtraChannelType` in matching order.
For finite IEEE binary16 samples, use `encode_jpeg_xl_planar_f16(&planes, &extras)?`
with `Image<half::f16>` planes. For binary32, pass `Image<f32>` planes to
`encode_jpeg_xl_planar_f32(&planes, &extras)?`. Both preserve signed zero,
subnormals and values outside 0–1. For other floating-point layouts use
`encode_jpeg_xl_planar_float_bits(&planes, bits, exp_bits, &extras)?`.
Each right-aligned `u32` word contains one sign bit, 2–8 exponent bits and
2–23 fraction bits. For example, a 24-bit word with 7 exponent bits stores
16 fraction bits. Nonfinite values and nonzero unused high bits are rejected.

For mixed precision or named channels, use
`encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras)?` or
`timing.encode_planar_with_metadata(&frames, depth, &extras)?`. Pass
`Image<u32>` planes in the same order as above. The color planes share
one `JpegXlBitDepth`. Each `JpegXlExtraChannel` supplies its own integer
or floating-point depth, type and UTF-8 name (up to 1,071 bytes). Use
right-aligned sample words, including raw bits for floats. For each extra
plane, set `dim_shift` to 0, 1, 2 or 3 and divide each canvas dimension
by 1, 2, 4 or 8 respectively, rounding up. For example, a 257 × 259
canvas with `dim_shift = 2` takes a 65 × 65 plane. Supply the sampled
values directly. The writer does not resample the input.

For a still with an embedded ICC profile, call
`encode_jpeg_xl_planar_with_icc(&planes, depth, &extras, profile)?`.
Use one color plane for gray or three for RGB. For CMYK, pass three color
planes and declare a fourth plane as a `Black` extra channel. Maximum
sample values represent zero ink. Supply samples in the profile’s color
space. The encoder embeds the profile without converting the samples.

Use `JpegXlModularOptions` for stills, full-canvas animation frames or
cropped layers. Its `encode`, `encode_animation` and `encode_layers` methods
accept the same planar sample words. All frames share a color declaration,
EXIF orientation (1–8), intrinsic display size and tone mapping.
Specify dimensions and crop origins before orientation. Tone mapping
uses binary16 fields and does not change the stored samples.

Use `JpegXlModularOptions::encode_nearest` to repeat each supplied sample
over a 1×, 2×, 4× or 8× cell, clipping the final cells at the canvas edges.
Extra channels repeat over cells sized for their own sampling grids.
Use `encode_animation_nearest` or `encode_layers_nearest` for sequences
with the same frame and layer arguments as the resampled APIs below.
Each frame may choose a different factor. The writer stores the required
filters once in the image header, including those for coarser extra channels.
With `jpeg-xl-encode`, `encode_jpeg_xl_with_upsampling` detects constant
cells in full-size 8-, 10-, 12- or 16-bit artwork. It accepts gray, gray
with alpha, RGB and RGBA. Gray and neutral RGB use the native Modular writer
to avoid a backend panic. The color backend can add opaque alpha when
representing a repeated region.

For pre-downsampled input, use `encode_resampled` for stills,
`encode_animation_resampled` for full frames or `encode_layers_resampled`
for cropped updates. Each frame can use a factor of 1, 2, 4 or 8. Pass
`(planes, info, factor)` for each full frame and
`(layer, displayed_size, factor)` for each crop. Specify the canvas,
crop sizes and origins in full-resolution pixels before clipping. Round
each plane dimension up after division. A 13 × 11 crop at 4× takes
4 × 3 color samples. Divide extra channel dimensions by the larger of
the frame factor and `1 << dim_shift`. Previews keep their own grid.

Set `color_encoding` to an `EnumColourEncoding` from `dicos::jpeg_xl_color`
for gray or RGB data. The fields describe the input samples, including
custom white points, RGB primaries and transfer functions. Gamma is stored
as a reciprocal scaled by ten million. Use either `color_encoding` or
`icc`. Leaving both unset selects sRGB or its grayscale equivalent.

```rust
use dicos::{img::Image, JpegXlBitDepth, JpegXlModularOptions};
use dicos::jpeg_xl_color::{EnumColourEncoding, RenderingIntent, TransferFunction};

let planes = [Image::new(640, 480, 100u32)];
let thumbnail = [Image::new(80, 60, 100u32)];
let color = EnumColourEncoding {
    tf: TransferFunction::Hlg,
    ..EnumColourEncoding::gray_srgb(RenderingIntent::Relative)
};
let mut tone = JpegXlModularOptions::default_tone_mapping();
tone.intensity_target = 1000.;
let options = JpegXlModularOptions {
    color_encoding: Some(&color),
    orientation: 6,
    tone_mapping: Some(&tone),
    preview: Some(&thumbnail),
    ..Default::default()
};
let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
let bytes = options.encode(&planes, depth, &[])?;
# Ok::<(), dicos::CodecError>(())
```

Supply preview planes with the same channel order, depths and sampling
as the main image. Each preview dimension can range from 1 to 5,440.
The writer does not generate or resample the thumbnail. With
`jpeg-xl-reference`, `decode_jpeg_xl_preview` reads the preview pixels.
When preview and canvas group counts differ, the default decoder adapts
the preview table in a private copy so jxl-oxide skips the right bytes.

Use `JpegXlDecoder::new_checked` to reject known risky subsampling and
mixed-blend layouts, including those in hidden frames. This conservative
check can also reject constant planes that would have rendered correctly.
Use `jpeg_xl_boxes` to inspect borrowed container payloads in file order.
It checks box framing and leaves compressed payloads in their raw form.
Raw codestreams yield no boxes. Use `with_jpeg_xl_boxes` to insert
application metadata or `with_jpeg_xl_compressed_boxes` with the
`jpeg-xl-compression` feature. Repeated application box types are allowed.
With that feature, `item.decoded(limit)` returns the original box type and
payload. It borrows plain bytes and expands a compressed box up to the
smaller of the caller's byte limit and 512 MiB. The limit applies per box.

Use `with_jpeg_xl_parts(&data, 65536)` to split the codestream into numbered
`jxlp` boxes containing up to 64 KiB of image data each. Existing parts
are subdivided in place. Use `with_jpeg_xl_codestream_box(&data)` to
replace the parts with a single `jxlc` at the last part's position.
Other boxes keep their bytes and relative order. Both functions wrap raw
input in a Level 10 container and check framing and codestream magic
without decoding pixels. Input and output are each limited to 512 MiB.

Use `jpeg_xl_gain_map(&bytes)?` to borrow a version-zero HDR gain map
(`jhgm`). Decode its independent image with
`JpegXlDecoder::new(bundle.codestream)?`. Read the alternate rendition's
color declaration and ICC profile with `alternate_color()` and
`alternate_icc()`. To write these fields with the `jpeg-xl` feature alone,
use `JpegXlGainMapBundle::encode_alternate_color` or
`JpegXlGainMapBundle::encode_alternate_icc`. Borrow the returned bytes
in `color_encoding` or `compressed_icc`, respectively.
For a Brotli-wrapped box, call `item.decoded(limit)?`
and pass the resulting `jhgm` payload to `JpegXlGainMapBundle::parse`.
`with_jpeg_xl_gain_map` attaches a bundle without re-encoding the base.
Ordinary frame decoding returns the base rendition. With `jpeg-xl-encode`,
call `decode_jpeg_xl_gain_map(&bytes, 2.0)?` for two stops of headroom.
This resamples the map bilinearly and returns straight linear RGBA in the
application primaries selected by the metadata. SDR white is 1.0 and
highlights can exceed it. For PQ and HLG stills, SDR white corresponds to 203 nits.
The renderer accepts RGB and gray ICC profiles that resolve to JPEG XL
color fields. It also recognizes sampled D65 PQ and HLG profiles generated
by jxl-color for grayscale, sRGB, P3 and BT.2100 primaries by matching
the entire profile. Device LUT profiles remain unsupported. Enable
`jpeg-xl-compression` for Brotli-wrapped gain maps.

With `jpeg-xl-encode`, use `JpegXlGainMapMetadata::from_floats` to build
ISO 21496-1 metadata or `bundle.iso_metadata()?` to parse it. Pass an
independently sized `JpegXlGainMap` to `JpegXlPerceptual::with_gain_map`.
The map can be grayscale or RGB at 8, 10, 12 or 16 bits. Use
`map.with_lossless(true)` to preserve the map samples exactly.

Use `with_jpeg_xl_metadata` to add Exif and XML boxes to a standalone image.
With `jpeg-xl-compression`, `with_jpeg_xl_compressed_metadata` writes the same
payloads in Brotli-compressed boxes. Supply Exif starting at the TIFF header.
Both forms are readable with `JpegXlDecoder::exif` and `JpegXlDecoder::xml`.

With `jpeg-xl-encode`, `JpegXlPerceptual` adds standalone integer and
floating-point input with optional alpha and a CMYK path with ICC.
Use `with_coding_transform(JpegXlCodingTransform::YCbCr)?` to select YCbCr
for lossy RGB input. The other choices are `Xyb` (the usual default) and
`Rgb` (direct coding). Input channels keep their original order. Progressive
DC requires XYB. CMYK and extended linear input require direct coding, which
the encoder selects automatically unless you override it.

Use `with_icc_profile(&profile)?` when the source samples already use
an RGB or gray ICC profile. The encoder checks the header and channel layout
and preserves the profile bytes. The caller is responsible for ICC tag
validity. Gray input uses direct coding. RGB also supports explicit YCbCr.
The profile conflicts with XYB, progressive DC, HLG, PQ, extended linear
input and CMYK. Use `encode_cmyk` with its own profile for CMYK.
For direct VarDCT gray frames, the decoder uses
the first rendered color plane, matching libjxl, and retains separate alpha.

For normalized gray with straight alpha, pass `Image<[f32; 2]>` to
`encode_float` with precision 16 or 32. The file declares one gray channel
and one 16-bit opacity channel. This path always uses VarDCT, even when
lossy Modular is requested. The writer temporarily expands the samples
to four lanes, subject to the same 512 MiB sample budget as RGBA.

Use `encode_linear_float` for linear sRGB samples in −0.5 through 7.5.
It uses direct RGB VarDCT, replicates gray and gray-alpha into RGB and RGBA, and accepts
straight alpha in 0–1. It preserves quantized 16-bit alpha unless you set
a positive `with_alpha_distance`. Colors behind zero opacity may change.
HLG, PQ and lossy Modular settings are incompatible.
The backend documents normalized inputs, so rerun `jxl_extended_float`
when upgrading it.
Use `with_distance` to replace quality with a Butteraugli distance from
0.05 to 25. Lower values favor fidelity. Set `with_alpha_distance(0.)?`
to preserve integer alpha exactly. Floating alpha is quantized to 16 bits.
`with_speed` selects the compression effort and `with_orientation` declares
the display transform while keeping the stored pixel grid unchanged.

Use `with_exif` for a raw TIFF packet and `with_xmp` for XML. Each
replaces the previous packet of that kind. The combined limit is 512 MiB.
Enable `jpeg-xl-compression` and call `with_brotli_effort(4)?` to compress
both packets. The default leaves them uncompressed. For JPEG reconstruction
data, use `recompress_jpeg_to_jpeg_xl_with_effort(&jpeg, 4)?`. Both APIs
accept 0 (fastest) through 11 (slowest). The recompressor checks exact
recovery of the source JPEG at every effort setting.

Use `with_tone_mapping` to specify peak luminance, black level and linear
threshold. A later `with_hlg` or `with_pq` replaces the peak. The writer
restores the full tone fields in the still header because jixel 0.5.16
can drop fields other than the peak.

`with_quality_metric(JpegXlQualityMetric::Cvvdp)` tunes perceptual
decisions for ColorVideoVDP. The default is SSIMULACRA2. The two can
produce identical output, especially at faster speeds. At
`JpegXlSpeed::MediumSlow` and slower, `with_learned_rate(false)` uses
a fixed rate model for VarDCT transform selection instead of collecting
coefficient statistics from the image.

`with_decoding_speed` selects a coding preference that can affect Modular
channels such as alpha. It provides no timing guarantee.
`with_fill_invisible(false)` disables smoothing under zero alpha.
Perceptual color can still change. Use `with_grain` for VarDCT photon
noise, measured grain, automatic grain or an explicit lookup table.
Automatic grain requires `with_progressive_passes(1)?` and no progressive
DC. Clean inputs may produce no grain.

Use `with_threads` with a nonzero budget including the caller. The default
is one thread. Native builds cap the budget at available parallelism and
WebAssembly uses one thread. Set `with_speed` before overriding patch
search with `with_patches` or filter fitting with `with_patch_epf`.
At Slow or ExtraSlow effort, `with_splines`, `with_edge_splines` and
`with_dots` enable experimental searches for lines, edges and isolated
spots. The encoder decides which candidates to keep. For edge pairs use
a single AC pass, no DC preview, no grain and a distance above one.

For progressive VarDCT, `with_progressive_passes` selects one to four AC
passes. A single pass disables progressive AC. Alternatively, pass
nonincreasing shifts ending in zero to `with_progressive_shifts`, for
example `&[3, 1, 0]`. Use `with_group_order(JpegXlGroupOrder::CenterFirst)`
to prioritize the center within each pass. `with_progressive_dc(None)?`
requests a low-frequency preview for eligible lossy gray or RGB images
without alpha. Small images can lack enough levels for a separate preview.

`with_lossy_modular(JpegXlLossyModular::Force)` requests lossy Modular
coding where supported. The backend falls back to VarDCT for ineligible
images. `Auto` compares both encodings at Slow speed or higher.
In forced XYB Modular mode, `with_modular_vertical_first(true)` starts
the Squeeze transform vertically. The default starts along the longer
axis. The choice can change reconstructed pixels.
Use `Off` (the default) for progressive DC previews.

For a maximum error in integer sample values, use
`encode_jpeg_xl_near_lossless(&image, bits, max_error)?` with gray,
gray-alpha, RGB or RGBA input at 8, 10, 12 or 16 bits. Zero preserves
every sample. The color bound also applies under transparent pixels.
Alpha stays exact for every bound.

For HDR gray or BT.2020 RGB input, use
`JpegXlPerceptual::new(98)?.with_hlg(1000.)?` or `with_pq(4000.)?`.
Supply already encoded samples. Alpha remains straight and linear.
The peak in nits is rounded to binary16 and controls HLG system gamma.
PQ code 1.0 represents 10,000 nits regardless of the peak. Choose a peak
that covers the content. For independent XYB stills and Modular
replay, the decoder converts directly to D65 gray or BT.2020 PQ, preserving
highlights above the declared peak. CMYK excludes these HDR options.

**Decoder limitation.** The Rust renderer (`malmal-jxl-render` 0.12.4)
can interpolate incorrect values when a subsampled extra plane is only
one sample wide or tall. The decoder corrects integer and floating-point extra planes at
2×, 4× and 8× subsampling in full-canvas Modular stills and independent animation frames
with any of the eight orientations, replacement blending, full-resolution color
and no patches or inter-frame dependencies. For full-canvas Modular animations
the decoder also follows each extra channel’s reference slots through hidden
and visible layers. Each frame can replace all channels or combine addition
and multiplication independently per channel. In the latter case an alpha
channel can also use itself for Over or MulAdd. Over combines both opacities
and MulAdd retains the background opacity. This requires normal frames with unchanged sampling,
full-resolution color, no patches or low-frequency dependencies and references
saved after color conversion.

Low-frequency frames supply coefficients to VarDCT decoding. Modular
replay skips them without replacing the display canvas or saved references.
A Modular frame may signal a previously initialized low-frequency level.

For normal full-canvas or cropped Modular layers, the decoder
can also reconstruct the entire canvas when alpha feeds color or another
extra channel through Over or MulAdd. When a layer replaces an opacity
plane across the full canvas, Over still reads the original opacity from
reference slot zero. This also applies when an extra channel uses depth
as its opacity selector. With no declared alpha, Over replaces
the background color and MulAdd adds the foreground color to it.
The decoder applies Gabor and edge-preserving
restoration to the stored color grid before upsampling, including when
color planes are one sample wide or tall. Both color and extra channels
support 2×, 4× and 8× sampling. Sampling may vary between frames.
Modular reference-only frames saved after color conversion must cover
the canvas. Replay stores their converted color and extra planes directly
in the selected slot for later blends, without displaying a frame.
Replay applies all eight patch modes after restoration and before splines.
Patch sources are Modular layers saved before color conversion, including
reference-only frames. They retain their own dimensions and share the
512 MiB budget with display canvases. The decoder reads each patch’s
original background channels together, so replacing alpha does not alter
the opacity used by another channel in that patch. At full color resolution
it expands subsampled extra channels before applying patches. Otherwise,
color and extra channels must use the same effective upsampling factor.
Patch work is limited to 2²⁷ channel samples per layer, counting overlaps.

Replay draws splines on the restored layer before frame upsampling.
It samples each curve at unit distance and reconstructs color and width
along the path. Each layer allows up to 2²² path samples and 2²⁷ pixel
visits across the clipped stroke bounds. Larger workloads return an error.
For grayscale and three-channel layers, replay synthesizes noise
after upsampling and before color conversion and blending. The noise seed
depends on the original visible and hidden layer counts. The noise grids
and scratch plane use up to 512 MiB in addition to the reference canvases.
Grayscale replay uses the first noise lane, matching native gray output
from jxl-rs 0.8.0. The optional reference decoder’s RGBA output can
instead return different values for red, green and blue on these images.
For YCbCr layers the decoder reads the native component grids, including
odd-sized and multigroup images. It expands JPEG chroma before restoration
and converts to RGB after frame upsampling, before blending.
For XYB, the decoder reconstructs the blue residual and applies the
frame’s dequantization weights before restoration. It converts to the
declared RGB or grayscale encoding before blending, using the image’s
opsin matrix and tone mapping. For D65 grayscale with sRGB transfer,
the decoder computes linear luminance before applying the transfer curve.
This preserves contributions from saturated colors outside the RGB gamut.
Modular replay supports grayscale HLG and
embedded ICC profiles that jxl-color can express as an enumerated target.
For other valid ICC profiles, replacement frames use linear RGB or gray
and retain the original profile bytes. Color blending requires the original
color space. Unknown transfer functions remain outside replay support.
For D65 grayscale HLG or PQ, the standalone decoder also handles an independent
single-frame VarDCT image by converting its raw XYB planes. The registry
and dataset reader share this conversion for eligible integer stills.
With `jpeg-xl-reference`, animations outside Modular replay use jxl-rs for
enumerated D65 grayscale HLG or PQ and BT.2020 RGB PQ. The decoder checks
the output profile before returning planar samples, retains a copy of
the input (up to 512 MiB) and decodes from the beginning for each requested
frame. Without this path, grayscale HLG animations outside Modular replay
return an unsupported error and PQ uses the backend's gamut mapping,
which can suppress highlights.
The decoder interpolates relative to the layer origin before clipping.
Outside a crop, each channel retains its selected background, even for
replacement. Inside a crop, replacement can mix with other blend modes.
It reads each channel’s background from its own reference slot, then
applies color Over’s opacity to the selected alpha plane, even when that
plane specifies full-canvas Replace. The current
canvas and live reference planes share a 512 MiB limit. Full-canvas
layers can mix replacement with other operations. The decoder adapts
the frame headers for jxl-frame 0.13 and preserves the original reference
slots separately. The compressed groups and caller's input stay unchanged.

Outside these cases the issue affects full-size presentation in
`planar_frame` and can affect alpha or spot colors in `rgba_frame`.
For clamped multiplication, the main decoder follows
[libjxl](https://github.com/libjxl/libjxl/blob/main/lib/jxl/alpha.cc#L77-L87)
and clamps the foreground before multiplication. The optional jxl-rs 0.8.0
decoder clamps the background in the floating-point depth test.
Without an alpha channel, both Blend Above and Blend Below copy the patch
color, even when a depth plane is present. The reference APIs also parse
stills with the primary decoder because hidden frames can supply patches.
They track Blend Below corrections and clamped multiplication through
saved layers. Affected Modular
planes are replayed together, including background alpha consumed by Over.
This preserves source alpha association and handles integer sums above one,
linear RGB, spot inks, non-XYB CMYK and XYB with RGB or grayscale profiles.
For CMYK, the reference frame exposes CMY in the three color lanes and K
as a separate extra plane. Replay uses the main decoder’s memory budget
in addition to reference output buffers. If the animation cannot be parsed
in full, the reference output is retained. For ICC-tagged XYB animations,
reference replay uses the backend’s linear sRGB output space before blending.
The primary decoder still honors representable embedded profiles.
Unsupported blends can still differ outside 0–1. For round trips
through this renderer, use a smaller shift or supply a full-resolution
plane so each subsampled axis retains at least two samples.

The planar writers support up to 256 extra planes, including associated
or straight alpha, depth, spot colors, selection masks, CFA and thermal
data. Spot metadata uses binary16. With `jpeg-xl-encode`, use
`encode_jpeg_xl_cmyk` for lossless standalone CMYK with a matching ICC
profile and 8, 10, 12 or 16 bits per sample. Input zero means no ink.
The planar reader returns the inverted values stored in the codestream,
with black in the extra plane. To reuse inverted samples directly, pass
`JpegXlInkConvention::Inverted` as the final argument to
`encode_jpeg_xl_cmyk_with_convention` or
`JpegXlPerceptual::encode_cmyk_with_convention`. In this convention
the maximum sample value means no ink.

For lossless standalone animation, call `JpegXlAnimation::encode_gray`,
`encode_gray_alpha`, `encode_rgb` or `encode_rgba` on a timing value.
Pass a slice of `(&image, duration_ticks)` pairs followed by the shared
precision (1–24 bits). For auxiliary channels, `encode_planar` takes pairs
of plane slices and durations, followed by the precision and shared extra
channel types. For finite floating-point planes, use `encode_planar_f16`
or `encode_planar_f32` with the same pairs and extra channel types. The
sample type determines precision. For custom widths, use
`encode_planar_float_bits(&frames, bits, exp_bits, &extras)?` with the same
word layout as the still writer. Each frame replaces the full canvas.
Only the final frame may have zero duration.

For per-frame names and SMPTE timecodes, pass pairs of plane slices and
`JpegXlFrameInfo` to `timing.encode_planar_frames(&frames, depth, &extras)?`.
Names are UTF-8 strings of up to 1,071 bytes. A zero timecode means
unspecified. Nonzero timecodes must increase in display order. Use
`decoder.frame_info(index)` to read the name, timecode and duration
without rendering pixels.

For partial updates, use `timing.encode_layers((width, height), &layers, depth, &extras)?`.
Each `JpegXlLayer` supplies planes, a signed pixel origin, a `JpegXlBlend`
operation and frame metadata. Layers must intersect the canvas. Pixels
outside it are clipped. By default, layers blend against the previous result,
starting with a zero-filled canvas. A non-final layer with zero duration
updates the canvas without displaying a frame and must have timecode zero.
Set `extra_blends: &[]` to apply the color operation to all extra channels,
or supply one operation per entry in `extras`. For example, a grayscale
layer with one alpha channel can use `blend: JpegXlBlend::Add` and
`extra_blends: &[JpegXlBlend::Replace]` to add intensity while replacing
opacity. `Over` and `MulAdd` select a channel by its zero-based position in
`extras` (0–10). Auxiliary planes such as depth can weight extra-channel
blends even when color uses the no-alpha rules. With empty `extras`, use
`alpha: 0` and `clamp: false`. Both fields are omitted from the stream.

Use `JpegXlModularOptions::encode_layers_with_references` to emit
`ReferenceOnly` headers for hidden layers at the origin that cover the canvas
and replace every channel. The writer saves these after color conversion
for use as blend backgrounds. Partial updates, offsets, blends and the last
layer keep regular headers. Use `encode_layers_resampled_with_references`
or `encode_layers_nearest_with_references` for per-layer upsampling.
If jxl-rs 0.8.0 rejects a canvas-sized buffer because a hidden reference
is larger, the standalone frame, range, RGBA and extra-channel functions
(including strided output) use checked Modular replay when available.
The frame index can also recover. If the backend scan fails, the index
tracks reference dependencies from Modular headers and retains the most
recent requested frame’s uncomposited planes. Switching to another frame
replays its dependencies from the parsed stream. Progressive
recovery requires `with_modular_replay` or `with_replay_output`. It retains
a supplemental frame parser and returns completed frames only after
switching to replay. Drain any buffered frames with empty input. The existing
`encode_layers` method keeps its original output.

Use `references: JpegXlReferences::default()` to read and update slot 1.
All four slots start at zero. Set `source` to choose a background and
`extra_sources` to override it per extra channel. Set `save_as` to 1–3
to retain the result for later layers. With `save_as: 0`, a displayed
overlay leaves the saved canvases unchanged, while a hidden layer updates
slot 0. The last layer is never saved.

The underlying jxl-frame 0.13 parser can misread full-canvas layers when
color uses replacement and an extra channel uses another operation, or
vice versa. For compatibility with older readers the writer expresses replacement as addition
to a zero-filled reference when possible. If all four slots have been
written, the writer can clear a slot whose contents are no longer needed.
It can also borrow a slot and restore its image by replaying saved layers
whose external sources are unchanged. Across the animation, replay is
limited to one additional pass by both layer count and full-resolution
sample count. Only the first replayed layer
can require a blank replacement source. If no slot can be borrowed, the
writer can add to a known integer zero plane or multiply by a known
integer or floating-point unit plane in a live slot. Each extra channel
can choose its own operation and reference slot. RGB channels share one
operation and one slot. The writer can clear unused planes while preserving
live channels and their alpha dependencies, including subsampled extra
channels. For floating-point input, the writer tracks a magnitude bound
through saved layers and skips selective clearing when multiplying a
potentially infinite value by zero could produce NaN. If a replacement
contains negative zero, the writer can fill cleared planes with one and
use multiplication to preserve the sign. When later frames need the
cleared planes, the writer can restore the slot by replaying its saved
layers. For supported Modular animations, the checked decoder corrects
narrow-exponent zeros and subnormals before blending.
Hidden updates can increase
file size without changing display timing. When no slot can be reused
safely, the writer preserves the original operations. The decoder supports
these directly for the Modular layouts above.

For other mixed-blend animations, enable `jpeg-xl-reference` and call
`decode_jpeg_xl_rgba(&bytes, index)` directly on the original file.
Use `decode_jpeg_xl_frame(&bytes, index)` to return RGBA and all extra
planes together. Spot colors stay separate in this output.
Use `decode_jpeg_xl_frames(&bytes, 2..5)` for visible frames 2, 3 and 4.
For the same frames with only extra planes 0 and 2, call
`decode_jpeg_xl_frames_with_selected_extra_channels(&bytes, 2..5, &[0, 2])`.
Indices must be strictly increasing. Passing `&[]` keeps RGBA alpha
and omits separate planes without compositing spot inks.
The reference decoder retains only requested outputs. Supplemental
corrections replay each contributing layer once across the requested range.
The range must be nonempty and fit within the animation and the 512 MiB
combined output limit.
To read a depth plane, alpha or another extra channel separately, call
`decode_jpeg_xl_extra_channel(&bytes, index, channel)` with the zero-based
extra-channel index in codestream order.
Use `encode_jpeg_xl_strided` to encode interleaved gray, gray with alpha,
RGB or RGBA rows without repacking. The stride counts individual samples,
so an RGBA row of 100 pixels with eight padding samples has stride 408.

For caller-owned buffers, use `decode_jpeg_xl_rgba_into` with a row stride
in RGBA pixels or `decode_jpeg_xl_extra_channel_into` with a stride in
`f32` samples. Both return the oriented dimensions and preserve padding.
A decoding error may leave earlier frames in the output buffer.
This uses the JPEG XL project's Rust decoder independently of
`JpegXlDecoder`. The zero-based index counts visible frames. The result
uses the decoder's default color profile and source alpha association.
The call stops at the requested frame and does not validate later data.

The tick rate is an exact fraction with numerator 1–2³⁰ and denominator
1–1024. A loop count of zero repeats indefinitely. The encoder writes a
Level 10 container and limits the encoded animation to 512 MiB.
Use the dataset setters above for DICOM multi-frame images.

For standalone files, `reconstruct_jpeg_from_jpeg_xl(&bytes)?` restores
the original JPEG bytes from a JPEG XL container with reconstruction data.
It accepts both a single codestream box and numbered parts. Ordinary JPEG XL
images without reconstruction data return an error.

With `jpeg-xl-encode`, `transcode_jpeg_to_jpeg_xl(&jpeg)?` transfers
quantized coefficients from 8-bit grayscale or three-component DCT JPEG,
including arithmetic sequential and progressive streams. It resolves a
deferred height even for progressive images. The output omits JPEG
reconstruction data. Arbitrary markers and trailing bytes may be lost.

With `jpeg-xl-encode`, `recompress_jpeg_to_jpeg_xl(&jpeg)?` accepts
8-bit grayscale and three-component sequential or progressive JPEGs.
It uses the JPEG markers for color interpretation and verifies byte-for-byte
recovery before returning. A standalone progressive JPEG retains its scans.
Sequential images can defer the height to a Define Number of Lines (DNL)
marker. Progressive images must have the final height in SOF2. A DNL
marker that changes it would prevent byte-exact reconstruction.

With `jpeg-xl-encode`, use `ds.recompress_jpeg_baseline()?` to transcode
an existing JPEG Baseline dataset to JPEG XL JPEG Recompression. The
[permitted source layouts](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.15.html)
are unsigned 8-bit MONOCHROME2, RGB or YBR_FULL_422 with interleaved
color. RGB requires equal component sampling. When a JPEG lacks clear
color markers, the dataset label determines the transform. A file that
declares RGB but subsamples components cannot be reversibly coded as RGB.
The method verifies byte-exact JPEG reconstruction for every frame
before replacing pixel data. Recompression and restoration both check
the Baseline frame headers, including agreement between any embedded
JPEG APP2 profile and the dataset ICC profile. Unsupported layouts or a failed comparison
leave the dataset unchanged. Successful transcoding retains the instance
UID and compression history.

For `transfer::JPEG_XL_JPEG_RECOMPRESSION`, call
`ds.reconstruct_jpeg_frame(index)?` to recover the original compressed JPEG
bytes including markers and metadata. This also works with the general
syntax when reconstruction data is present. Reconstruction supports
subsampled progressive, separate and partially interleaved JPEG scans.
The pure Rust [malmal-jxl-oxide](https://crates.io/crates/malmal-jxl-oxide)
fork computes scan dimensions from the sampling factors of the entire frame.

Use `ds.restore_jpeg_baseline()?` to restore all original 8-bit JPEG
Baseline frames in place. This preserves instance identity, compression
history and the exact JPEG streams. It updates the transfer syntax and
removes stale offset tables and lengths. Keep the original `RGB` or
`YBR_FULL_422` label when available. For `XYB` or `YBR_RCT` the writer
infers the label from the JPEG XL transform, which can be ambiguous
for JPEGs without color markers.
If any frame cannot be restored, uses progressive JPEG or needs a different
color interpretation from the others, the dataset stays unchanged.
Only `jpeg-xl` is needed for restoration. Enable `color-jpeg` to read
the restored pixels.

## High-Throughput JPEG 2000

Enable `htj2k` or `all-codecs`. Use the standard monochrome and RGB frame
setters with `transfer::HTJ2K_LOSSLESS`, `transfer::HTJ2K_LOSSLESS_RPCL`
or `transfer::HTJ2K` for reversible coding. For reversible color decorrelation, pass
RGB frames, stored precision and the same UID to `set_htj2k_rct_frames`.
It writes YBR_RCT and reconstructs RGB on read. Ordinary RGB setters
keep the channels independent. The registry names `htj2k`, `htj2k-signed`,
`htj2k-rpcl` and `htj2k-rpcl-signed` encode 16-bit grayscale. UID lookup
uses unsigned input and decodes either sign. Sniffing selects the general
decoder since the HT capability bit alone does not establish losslessness.

```rust
use dicos::{transfer, Dataset, GrayImage};

let frames = [GrayImage::new(256, 128, 2047u16)];
let mut ds = Dataset::new();
ds.set_gray_frames(&frames, 12, transfer::HTJ2K_LOSSLESS_RPCL)?;
assert_eq!(ds.gray_frame(0)?, frames[0]);
# Ok::<(), dicos::DicosError>(())
```

The [RPCL syntax](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_10.18.html)
uses resolution tile parts and tile length markers. Ordinary frame access returns
the full resolution. For JPEG 2000 and HTJ2K, `ds.gray_frame_reduced(0, 2)?`
and `ds.rgb_frame_reduced(0, 2)?` omit the two finest wavelet levels.
The 32- and 64-bit frame readers have the same `_reduced` variants.
Each step divides both grid endpoints by two, rounding up. Use the
returned image dimensions for odd sizes and shifted origins. Reduction
requires a complete frame and enough levels in every component. Zero
selects normal decoding.

For PALETTE COLOR, `palette_indices_reduced(index, reduce)` selects the
original indices at absolute grid coordinates divisible by `2^reduce`.
`rgb_frame_reduced` looks up those same samples. This avoids introducing
new colors by averaging indices. It requires full-resolution decoding,
so the smaller output does not imply a corresponding decoding speedup.
For example, at reduction 2 with an image origin of (3, 5), the first
sample is at absolute (4, 8), or image-relative (1, 3).

[Encapsulation](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_A.4.4.html)
requires one fragment per frame, so `write_fragmented` rejects HTJ2K.

For irreversible compression, call `set_htj2k_lossy_gray_frames`,
`set_signed_htj2k_lossy_gray_frames` or `set_htj2k_lossy_rgb_frames`
with 1–32 stored bits and quality 1 through 100. Use unsigned RGB
samples and a container wide enough for the declared precision. These write the general UID, record
`ISO_15444_15` in lossy history and use YBR_ICT for color.

The [frame layout](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_8.2.14.html)
must agree with codestream dimensions, precision, sign and color transform.
The `htj2k` feature uses the workspace JPEG 2000 packet decoder for
planes with matching precision up to 32 bits, including multilayer frames,
Maxshift regions, packed headers, scalar derived quantization and frames
mixing HT and Part 1 blocks. It limits full-resolution input to 2²⁷
samples across all channels. Decoding needs additional storage for
coefficient planes and output. Checking reversible transforms and
quantization cannot establish that a producer retained every coding pass.

Enable `jpeg2k` as well to register Part 1. With `htj2k` alone, set
`high_throughput = true` in the JPEG 2000 frame setters. Use `ht_block_coding` to
choose `HtBlockCoding::HtOnly` (default), `HtBlockCoding::Part1Components`
or `HtBlockCoding::Mixed`. For progressive quality, choose decreasing
`preview_layers` in the JPEG 2000 frame setters. Dataset readers return
the final quality layer, including when reducing spatial resolution.

For 33–38 stored bits in a 40-bit allocation, use the JPEG 2000
options and 64-bit frame APIs with
`high_throughput` enabled. The [HT block limits](../jpeg2k/README.md#ht-block-coding)
apply. The decoder caps the full-resolution frame at 2²⁶ samples across
all channels. Signed monochrome uses sign-extended `i64` cast to `u64`.

```rust
# #[cfg(feature="htj2k")]
# {
use dicos::{Dataset, GrayImage, Jpeg2kOptions, ProgressionOrder, transfer};
let mut opts = Jpeg2kOptions::default();
opts.high_throughput = true;
opts.precision = 36;
opts.progression = ProgressionOrder::Rpcl;
let frames = [GrayImage::new(97, 65, 1u64 << 34)];
let mut ds = Dataset::new();
ds.set_jpeg2k_gray64_frames(&frames, &opts)?;
assert_eq!(ds.transfer_syntax().uid(), transfer::HTJ2K_LOSSLESS_RPCL);
assert_eq!(ds.gray64_frame(0)?, frames[0]);
# }
# Ok::<(), dicos::DicosError>(())
```

For RGB and YBR_FULL use `set_jpeg2k_rgb64_frames` and
`set_jpeg2k_ybr64_frames`. Read the resulting color with `rgb64_frame`.
The writer selects .202 for reversible RPCL with no progression changes
and sufficient thumbnail levels. Inline headers split each tile by resolution.
Main and tile-part packet headers use one tile-part per tile. Checked I/O
and decoding verify [the RPCL requirements](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_10.18.html),
including the tile-length table, progression order and a base resolution
with width or height at most 64 pixels.
Other reversible layouts use .201. Scalar expounded quantization uses .203
and records `ISO_15444_15`.

## Feature Flags

The base crate requires Rust 1.85.

| Feature | Description |
|---------|-------------|
| `rle-decode` | Read RLE frames and decompress datasets. Included in `rle`. |
| `jpegli-decode` | Read JPEG Lossless, including SV1. Included in `jpegli`. |
| `jpegls-decode` | Read Part 1 JPEG-LS lossless and near-lossless streams. Included in `jpegls-part2`. |
| `jpegls-part2` | Also read standalone T.870 streams (SOF57). Included in `jpegls` and `all-decoders`. |
| `rle` | Enable RLE PackBits codec via `pure_jpegrle` package, imported as `jpegrle` |
| `jpegls` | Enable JPEG-LS codec via `pure_jpegls` package, imported as `jpegls` |
| `jpegli` | Enable JPEG Lossless codec via `pure_jpegli` package, imported as `jpegli` |
| `jpeg2k-decode` | Read standard JPEG 2000, including multicomponent images and JPIP. Included in `jpeg2k`. |
| `htj2k-decode` | Read HTJ2K, including JPIP. Included in `htj2k`. |
| `jpeg2k` | Enable JPEG 2000 codec via `pure_jpeg2k` package, imported as `jpeg2k` |
| `color-jpeg` | JPEG Baseline encoding and decoding with `oxiarc-jpeg`, plus color JPEG Lossless decoding with `pure_jpegli` |
| `jpeg-xl-decode` | JPEG XL reading, box utilities and JPEG reconstruction (Rust 1.88 or newer). Included in `jpeg-xl`. |
| `jpeg-xl` | Pure Rust JPEG XL Modular encoder and `malmal-jxl-oxide` decoder (Rust 1.88 or newer) |
| `htj2k` | High-Throughput JPEG 2000 via pure Rust `htj2k` |
| `jpeg-extended` | JPEG Extended, progressive and arithmetic coding via pure Rust `oxiarc-jpeg` (Rust 1.85 or newer) |
| `icc` | ICC color conversion via `rusty_icc` (Rust 1.87 or newer) |
| `color-jpeg-decode` | JPEG Baseline and color JPEG Lossless reading. Included in `color-jpeg`. |
| `jpeg-extended-decode` | Extended, progressive, arithmetic and hierarchical JPEG reading. Retains coefficient transformations used for regional decoding. Included in `jpeg-extended`. |
| `all-decoders` | All eight reader features and ICC, as used by Roxel (Rust 1.88 or newer). |
| `all-codecs` | Enable all of the above (Rust 1.88 or newer) |
| `htj2k-decode-simd` | Enable HTJ2K reading with runtime AVX2 dispatch for eligible cleanup passes on x86-64 (Rust 1.87 or newer). |
| `htj2k-simd` | Enable HTJ2K encoding and decoding with runtime AVX2 dispatch. Wide blocks use scalar routines. |
| `threads` | Opt into Rayon for enabled JPEG and JPEG XL backends. Does not select a codec. |
| `jpeg-xl-compression` | Brotli writing for Exif, XML and custom boxes, bounded box decoding via `JpegXlBox::decoded` |
| `jpeg-xl-reference-decode` | Independent RGBA, extra-channel, preview and progressive decoding via pure Rust `jxl` (Rust 1.89 or newer) |
| `jpeg-xl-reference` | Enable `jpeg-xl-reference-decode` and the `jpeg-xl` Modular writer. |
| `cli` | Build the `dicosctl` binary (includes `all-codecs` + clap + serde_json) |
| `jpeg-xl-encode` | Additional VarDCT and reversible JPEG encoders via pure Rust `jixel` (Rust 1.94 or newer) |

For native builds, combine `threads` with `color-jpeg`, `jpeg-extended` or
`jpeg-xl`. The JPEG backend can split large sequential scans at restart
boundaries. JPEG XL uses the global Rayon pool on native targets with
`threads` enabled. Its decoder explicitly selects serial execution on
WASM and when `threads` is off, even if another dependency enables Rayon. Neither
`all-codecs` nor `cli` enables `threads`. Omit it on browser targets to
avoid linking Rayon. Explicitly selecting it (including via `--all-features`)
also forwards the backend features on WASM, where ordinary browser builds
cannot spawn worker threads. JPEG 2000 keeps its separate tile worker controls.

## CLI Usage (dicosctl)

Build the CLI with the `cli` feature:

```sh
cargo build -p dicos --features cli --release
```

### dump -- Serialize metadata as JSON

```sh
$ dicosctl dump scan.dcs
{
  "FileMetaInformationGroupLength": {
    "vr": "UL",
    "Value": 186
  },
  "TransferSyntaxUID": {
    "vr": "UI",
    "Value": "1.2.840.10008.1.2.4.80"
  },
  "Modality": {
    "vr": "CS",
    "Value": "CT"
  },
  "Rows": {
    "vr": "US",
    "Value": 512
  },
  "Columns": {
    "vr": "US",
    "Value": 512
  },
  "BitsAllocated": {
    "vr": "US",
    "Value": 16
  },
  "PixelData": {
    "vr": "OW",
    "Encapsulated": true,
    "Frames": 300
  }
}
```

Pipe through `jq` for selective queries:

```sh
# Extract the modality
dicosctl dump scan.dcs | jq '.Modality.Value'

# List all tag names
dicosctl dump scan.dcs | jq 'keys'
```

### info -- Human-readable summary

```sh
$ dicosctl info scan.dcs
File: scan.dcs
Elements: 47
Modality: CT
Dimensions: 512x512
Frames: 300
Bits Allocated: 16
Transfer Syntax: JPEG-LS Lossless (1.2.840.10008.1.2.4.80)
SOP Class: 1.2.840.10008.5.1.4.1.1.501.1
SOP Instance: 1.2.276.0.7230010.3.1.4.1234567890.1234.1234567890
Manufacturer: Smiths Detection
Model: HI-SCAN 10080 XCT
```

### Generate Synthetic Luggage + Fish Tank Example

Generate a public-safe DICOS CT sample (no vendor/private branding values):

```sh
cargo run -p dicos --bin dicos-gen-luggage-fishtank -- \
  --out testdata/synthetic/luggage_fishtank_ct.dcs
```

Optional flags:

```sh
--size 256,256,160
--seed 20260225
--with-noise on
--include-threat-tags on
```

## Modules

| Module | Description |
|--------|-------------|
| `tag` | DICOM/DICOS tag dictionary and historical constants |
| `vr` | Value Representation type definitions (all 34 VRs) with encoding property queries |
| `transfer` | Transfer Syntax UID constants and `TransferSyntax` type with property queries |
| `types` | Core types: `Dataset`, `Element`, `Value`, `PixelData`, `Frame` |
| `reader` | Part 10 and raw dataset parser |
| `writer` | Part 10 and raw dataset writer |
| `codec` | `Codec` trait for lossless 16-bit grayscale image compression |
| `codec_registry` | Codec lookup by name, transfer syntax UID, or magic-byte sniffing |
| `img` | `GrayImage<T>` row-major pixel buffer type |
| `error` | `CodecError` and `DicosError` error types |

## Crate Structure

```
dicos.rs/
  crates/
    dicos/              Core library + dicosctl CLI
      src/
        lib.rs          Crate root, re-exports Codec, CodecError, GrayImage
        tag.rs          ~120 tag constants (groups 0002, 0008, 0010, 0018,
                         0020, 0028, 4010, 6100, 7FE0, FFFE)
        vr.rs           Vr enum (34 variants), encoding queries
        transfer.rs     TransferSyntax type, 14 UID constants
        types.rs        Dataset, Element, Value, PixelData, Frame
        reader.rs       Part 10 parser (implicit/explicit VR, encapsulated)
        writer.rs       Part 10 writer (explicit VR little endian)
        codec.rs        Codec trait (encode, decode, name, transfer_syntax_uid)
        codec_registry.rs  Static codec instances, lookup functions
        img.rs          GrayImage<T> pixel buffer
        error.rs        CodecError, DicosError
        bin/
          dicosctl.rs   CLI tool (dump, info subcommands)
    jpegrle/            RLE PackBits codec (DICOM Part 5 Annex G)
    jpegls/             JPEG-LS codec (ISO/IEC 14495-1, LOCO-I)
    jpegli/             JPEG Lossless codec (ITU-T T.81 Annex H, DPCM)
    jpeg2k/             JPEG 2000 codec (ITU-T T.800, wavelet)
    roxel/              3D volume viewer (wgpu + egui)
```

## DICOS-Specific Tags

The `tag` module includes all 86 group 4010 entries and the two group 0008
DICOS code extensions from the
[PS3.6 2026e data dictionary](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html).
Implicit-VR parsing and `Tag::name()` use the same definitions. Use
`Dataset::get_sequence` and `put_sequence` for nested items.

Several public constants previously addressed unrelated registered fields.
For example, `OOI_TYPE` now means (4010,1042) and `OOI_SIZE` means (4010,1043).
Use `tag::legacy` only for files known to use the old application-specific
mapping. Existing files are never automatically renumbered.

### Date and time precision

Use `Dataset::date`, `time` and `date_time` for single DA, TM and DT
attributes. Missing and zero-length values return `Ok(None)`. The matching
setters validate the registered VR and calendar or clock fields before
replacing an attribute. Combining a date and a time leaves the UTC offset
unspecified and preserves the number of fractional digits.

```rust
use dicos::{tag, Dataset, DicomDate, DicomTime, DicosError};

fn route_item() -> Result<Dataset, DicosError> {
    let date = DicomDate::parse("20240229").unwrap();
    let time = DicomTime::parse("083015.001200").unwrap();
    let mut item = Dataset::new();
    item.set_date_time(tag::ROUTE_SEGMENT_START_TIME, date.at(time))?;
    Ok(item)
}
```

`ds.date_time(tag::ACQUISITION_DATE_TIME)?` reads a single
[DT value](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.2.html).
Missing and empty attributes return `None`. A year without a month stays
that way, and fractional seconds retain their original digits. The parser
accepts second 60 without consulting a historical leap-second table.

`DicomDateTime::offset_minutes` holds the explicit suffix. Call
`time.effective_offset_minutes(&ds)?` with the top-level dataset, even for
a timestamp from a nested route segment. An explicit suffix takes
precedence over [Timezone Offset From UTC](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.html#sect_C.12.1.1.8).
If neither is present the offset is unknown. Use
`ds.set_timezone_offset_minutes(345)?` to specify `+0545`. This sets the
default for local dates and times without rewriting them.

Checked file reads and writes validate the shared DA, TM and DT fields
in the dictionary, including calibration dates and times. Use the recovery
reader for legacy formats such as colon-separated times.

### Contributing equipment

`Dataset::contributing_equipment()?` borrows the recorded items in order.
An absent sequence gives an empty slice. Each contributor needs a manufacturer
and a single purpose code under [PS3.3 §C.12.1](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.12.html#sect_C.12.1.1.5).
Use `add_contributing_equipment` to append an entry and fill optional fields.
A failed append leaves the previous history intact.

```rust
use dicos::{tag, CodeValue, CodedEntry, Dataset, DicosError, Vr};

fn record_processing(ds: &mut Dataset) -> Result<(), DicosError> {
    let purpose = CodedEntry {
        value: CodeValue::Short("109102"),
        scheme: Some("DCM"),
        version: None,
        meaning: "Processing Equipment",
    };
    let item = ds.add_contributing_equipment("Example", &purpose)?;
    item.put_string(tag::SOFTWARE_VERSIONS, Vr::LO, "1.2.3");
    Ok(())
}
```

Checked file I/O checks the history, including calibration pairs, operator
identification counts and [device identifier entries](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_10.29.html).
It cannot establish that codes belong to the intended vocabulary or that
operator names refer to the individuals in the same positions. Use `parse`
and `get_sequence(tag::CONTRIBUTING_EQUIPMENT_SEQUENCE)` to inspect malformed
history. Frame extraction checks the copied history before appending its own
entry and continues to omit private attributes and signatures.

### Equipment calibration history

`Dataset::calibrations()` reads Date of Last Calibration (0018,1200) and
Time of Last Calibration (0018,1201) in oldest-first order, following
[PS3.3 §C.7.5.1.1.1](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_C.7.5.html#sect_C.7.5.1.1.1).
Dates can stand alone. A populated time list must have one position per
date, and every populated time needs a corresponding date. Empty positions
in a populated list retain their indices. Partial times are compared only
to the precision provided. Checked file I/O applies these rules at the
top level and in contributing equipment items. Use `parse` to inspect inconsistent historical files.

`set_calibrations(&entries)` validates the entire history before replacing
either attribute. It removes the time field for date-only histories.
An empty slice clears both fields. The separate DT attributes (0018,1202)
and (0018,1203) are left unchanged.

### Coded entries

`Dataset::coded_entry()` reads the [basic code fields](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/sect_8.8.html)
on a single item. `set_coded_entry` validates before changing those fields.
It preserves other attributes, so review any retained context or equivalent
codes when changing the concept.

```rust
use dicos::{tag, CodeValue, CodedEntry, Dataset, DicosError};

fn example() -> Result<Dataset, DicosError> {
    let mut item = Dataset::new();
    item.set_coded_entry(&CodedEntry {
        value: CodeValue::Short("M1"),
        scheme: Some("99EXAMPLE"),
        version: None,
        meaning: "Example material",
    })?;
    item.validate_code_item()?;
    let mut ds = Dataset::new();
    ds.put_sequence(tag::BASIS_MATERIALS_CODE_SEQUENCE, vec![item]);
    Ok(ds)
}
```

The example uses a private scheme for illustration. Following
[PS3.3 §8.1](https://dicom.nema.org/medical/dicom/current/output/chtml/part03/chapter_8.html),
use `Short` for up to 16 characters. For longer identifiers use `Uri` for
URNs and URLs, or `Long` for other codes. `validate_code_item` additionally
checks enhanced fields, including context group extensions and equivalent
codes. It cannot determine vocabulary membership or whether a scheme needs a
version to disambiguate a code.

Read and write DICOS `EXTENDED_CODE_VALUE` (0008,0101) as LO and
`EXTENDED_CODE_MEANING` (0008,0108) as LT with `get_string` and `put_string`.
These attributes remain independent of DICOM Long Code Value (0008,0119).
`validate_dicos_attributes` checks their VR, multiplicity and text limits.
Their edition-specific relationship to basic code fields remains unverified.

### Historical series energy constants

These two addresses are absent from the public [PS3.6 registry](https://dicom.nema.org/medical/dicom/current/output/chtml/part06/chapter_6.html).
Their status under IIC 1 v04 and v05 remains unverified. The constants
remain available for compatibility. The reader does not infer their VR
in implicit datasets.

| Constant | Tag | Name |
|----------|-----|------|
| `SERIES_ENERGY` | (6100,0030) | SeriesEnergy |
| `SERIES_ENERGY_DESCRIPTION` | (6100,0031) | SeriesEnergyDescription |

## Compression Support

The `Codec` trait uses 16-bit words. JPEG Baseline and Extended are lossy and have narrower sample ranges.

| Codec | Standard | Package | Imported as | Feature | Transfer Syntax UID |
|-------|----------|---------|-------------|---------|---------------------|
| JPEG Baseline | ITU-T T.81 Process 1 | `oxiarc-jpeg` | `oxiarc_jpeg` | `color-jpeg` | `1.2.840.10008.1.2.4.50` |
| JPEG Extended | ITU-T T.81 Processes 2 and 4 | `oxiarc-jpeg` | `oxiarc_jpeg` | `jpeg-extended` | `1.2.840.10008.1.2.4.51` |
| RLE PackBits | DICOM Part 5 Annex G | `pure_jpegrle` | `jpegrle` | `rle` | `1.2.840.10008.1.2.5` |
| JPEG-LS | ISO/IEC 14495-1 (LOCO-I) | `pure_jpegls` | `jpegls` | `jpegls` | `1.2.840.10008.1.2.4.80` |
| JPEG Lossless | ITU-T T.81 Annex H (DPCM) | `pure_jpegli` | `jpegli` | `jpegli` | `1.2.840.10008.1.2.4.70` |
| JPEG 2000 | ITU-T T.800 (Wavelet) | `pure_jpeg2k` | `jpeg2k` | `jpeg2k` | `1.2.840.10008.1.2.4.90` |

Use the registry with a dataset to preserve pixel metadata across codecs.

```rust
use dicos::{codec_registry::{decode_typed_frame, encode_typed_frames, Frame},
            transfer, Dataset, RgbImage32};

let mut ds = Dataset::new();
let image = RgbImage32::new(3, 2, [1, 2, u32::MAX]);
encode_typed_frames(&mut ds, std::slice::from_ref(&image), 32,
                    transfer::DEFLATED_IMAGE_FRAME)?;
assert_eq!(decode_typed_frame(&ds, 0)?, Frame::Rgb32(image));
# Ok::<(), dicos::DicosError>(())
```

The typed API dispatches signed and unsigned grayscale and unsigned RGB
using 16-, 32- or 64-bit Rust sample types. Decoding expands palette and
YBR images to RGB. Use the dedicated readers for palette indices, original
YBR values or floating point. The existing raw `Codec` trait carries
grayscale words and does not infer metadata.

The codec registry provides three ways to resolve a codec:

1. **By name** -- `codec_registry::codec_by_name("jpeg-ls")`
2. **By transfer syntax UID** -- `codec_registry::codec_for_transfer_syntax(uid)`
3. **By magic bytes** -- `codec_registry::sniff_codec(data)` (JPEG-family signatures only, RLE requires a UID)

Sniffing also recognizes standalone JPEG 2000 Part 2 and HT streams with
extensions such as nonlinear point transforms. The returned UID identifies
the decoder family. Use `decode_frame` with the dataset's declared UID to
enforce DICOM profile restrictions.

For grayscale JPEG and JPEG-LS, `decode_frame_sniffed` infers each zero
dimension and checks any supplied dimension. It uses the final DNL height,
the output dimensions of a JPEG hierarchy, and JPEG-LS extended LSE
dimensions. Inference limits the decoded buffer to 64 MiB. To retrieve the
dimensions along with the pixels, call `decode` on the result of `sniff_codec`.

With `htj2k`, signature detection distinguishes standalone JPH files from
JP2 files by the file type box. For raw HT streams and JPH files,
`decode_frame_sniffed` accepts 32-bit dimensions and infers each zero
dimension from the codestream. Transfer-syntax lookup for DICOM HTJ2K
frames still requires a raw codestream and nonzero 16-bit dimensions.

## Value Representations

The reader and writer recognize all 34 standard DICOM value representations.

| Category | VRs |
|----------|-----|
| **String** | AE, AS, CS, DA, DS, DT, IS, LO, LT, PN, SH, ST, TM, UC, UI, UR, UT |
| **Binary** | AT, FL, FD, OB, OD, OF, OL, OV, OW, SL, SS, SV, UL, UN, US, UV |
| **Sequence** | SQ |

Explicit VR uses a 4-byte length field for OB, OD, OF, OL, OV, OW, SQ,
SV, UC, UN, UR, UT and UV. Other VRs have a 2-byte length field.

When a short VR exceeds 65,534 bytes after character encoding and padding,
the writer uses UN with a little-endian payload under
[PS3.5 §6.2.2](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_6.2.2.html).
This applies even in Explicit VR Big Endian. File meta information (group
0002) cannot use this fallback. Implicit VR already uses 4-byte lengths.

The reader restores the short VR from the dictionary so a large DICOS
Bounding Polygon, for example, still yields floating-point coordinates.
The recovery reader also interprets ordinary explicit UN elements with a
unique public VR as implicit little-endian values, including sequence items.
It leaves ambiguous tags and unrecognized VR codes opaque. Checked DICOS
reads retain the stricter VR checks.
Private values need a matching private definition for this conversion.
Without one, the reader preserves the UN bytes.

## References

- [NEMA DICOS Standard](https://www.nema.org/standards/view/Digital-Imaging-and-Communications-in-Security) -- NEMA IIC 1 v04-2023
- [DICOM Standard](https://www.dicomstandard.org/) -- PS3.5 Data Structures and Encoding, PS3.10 Media Storage
- [DICOS/DICOM Format Overview (Stratovan)](https://www.stratovan.com/products/dicos)
- [JPEG-LS (Wikipedia)](https://en.wikipedia.org/wiki/Lossless_JPEG#JPEG-LS) -- ISO/IEC 14495-1 LOCO-I algorithm
- [JPEG 2000 (Wikipedia)](https://en.wikipedia.org/wiki/JPEG_2000) -- ITU-T T.800 wavelet compression
- [DICOM RLE Encoding](https://dicom.nema.org/medical/dicom/current/output/chtml/part05/sect_g.2.html) -- Part 5 Annex G PackBits
- [TSA DICOS Resources](https://www.tsa.gov/for-industry/dicos) -- TSA DICOS program information

## License

Licensed under MIT OR Apache-2.0.
