//! DICOS/DICOM file writer.
//!
//! Writes datasets in the standard DICOM Part-10 file format using
//! explicit or implicit VR Little Endian encoding:
//!
//! 1. 128-byte preamble (all zeros)
//! 2. 4-byte "DICM" magic
//! 3. Group 0002 (File Meta Information) -- Explicit VR Little Endian
//! 4. Remaining dataset elements in tag order, optionally deflated

use std::io::{self, Write};

use byteorder::{BigEndian, LittleEndian, WriteBytesExt};

use crate::attributes::PixelContext;
use crate::charset::Charset;
use crate::error::DicosError;
use crate::tag;
use crate::transfer;
use crate::types::{Dataset, Element, PixelData, Value};
use crate::vr::Vr;

/// Rebuild the 64-bit frame index for one encapsulated item per frame.
fn extended_tables(ds: &Dataset) -> Result<[Element; 2], DicosError> {
    let invalid = || {
        DicosError::Validation(
            "extended offsets require nonempty encapsulated frames and an empty basic table".into(),
        )
    };
    let Some(PixelData::Encapsulated { frames, offsets }) = ds.pixel_data() else {
        return Err(invalid());
    };
    if !ds.transfer_syntax().is_encapsulated()
        || !offsets.is_empty()
        || frames.is_empty()
        || (ds.contains(tag::NUMBER_OF_FRAMES) && ds.number_of_frames() as usize != frames.len())
    {
        return Err(invalid());
    }
    let mut starts = Vec::with_capacity(frames.len());
    let mut lengths = Vec::with_capacity(frames.len());
    let mut start = 0u64;
    for frame in frames {
        let len = frame.len() as u64;
        if len == 0 || len >= u64::from(u32::MAX) {
            return Err(invalid());
        }
        starts.push(start);
        lengths.push(len);
        start = start.checked_add(8 + len + len % 2).ok_or_else(invalid)?;
    }
    Ok([
        Element::new(tag::EXTENDED_OFFSET_TABLE, Vr::OV, Value::U64s(starts)),
        Element::new(
            tag::EXTENDED_OFFSET_TABLE_LENGTHS,
            Vr::OV,
            Value::U64s(lengths),
        ),
    ])
}

impl Dataset {
    /// Add a 64-bit frame index. The Basic Offset Table must be empty.
    /// The writer recomputes the index after changes to frame lengths.
    pub fn set_extended_offsets(&mut self) -> Result<(), DicosError> {
        for table in extended_tables(self)? {
            self.insert(table);
        }
        Ok(())
    }
}

/// Write a Part 10 file after checking DICOS identity, metadata and registered
/// attributes. Uses the same output normalization as [`write()`]. The group length
/// is recomputed. This does not verify edition-specific required modules.
pub fn write_dicos(writer: &mut impl Write, ds: &Dataset) -> Result<u64, DicosError> {
    ds.validate_dicos_file()?;
    write(writer, ds)
}

/// Writes a dataset to a writer in DICOM Part-10 file format.
///
/// Encodes text in the declared Specific Character Set. Non-ASCII text
/// without a declaration gets a UTF-8 declaration in the output. Returns
/// [`DicosError::Validation`] for text that cannot be represented.
///
/// Returns the number of bytes written.
pub fn write<W: Write>(writer: &mut W, ds: &Dataset) -> Result<u64, DicosError> {
    write_part10(writer, ds)
}

/// Writes a dataset to a writer in DICOM Part-10 file format.
///
/// This function always emits a normalized File Meta Information section
/// (group `0002`) with a recomputed `(0002,0000)` group length and a
/// default Transfer Syntax UID when absent. Multi-frame PixelData supplies
/// NumberOfFrames if the dataset omitted it. Explicit counts are preserved.
///
/// Returns the number of bytes written.
pub fn write_part10<W: Write>(writer: &mut W, ds: &Dataset) -> Result<u64, DicosError> {
    write_file(writer, ds, Output::Standard)
}

/// Write a Part 10 file with bounded JPEG, JPEG-LS or JPEG 2000 fragments.
///
/// `max_fragment_len` is an even payload size in bytes, from 2 through
/// 4,294,967,294. Item headers are separate. Only the last item of a frame
/// may need a pad byte. The compressed frames are borrowed without recoding.
///
/// Replaces any existing offset tables on output with a Basic Offset Table.
/// The table is empty for JPEG 2000 Part 2 collections and when offsets
/// or table length exceed 32 bits.
/// The dataset is unchanged. Returns the number of bytes written.
pub fn write_fragmented<W: Write>(
    writer: &mut W,
    ds: &Dataset,
    max_fragment_len: usize,
) -> Result<u64, DicosError> {
    if max_fragment_len < 2 || max_fragment_len % 2 != 0 || max_fragment_len >= u32::MAX as usize {
        return Err(DicosError::Validation(
            "fragment length must be even and in 2..=4294967294".into(),
        ));
    }
    let ts = ds.transfer_syntax();
    if ts.jpeg_start().is_none() {
        return Err(DicosError::UnsupportedTransferSyntax(ts.uid().into()));
    }
    let frames = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| DicosError::Validation("expected encapsulated image frames".into()))?;
    if frames.is_empty()
        || frames.iter().any(Vec::is_empty)
        || ds.get(tag::NUMBER_OF_FRAMES).is_some_and(|e| {
            e.value.as_u32().is_none_or(|v| {
                if ts.is_jpeg_2000_mc() {
                    (v as usize) < frames.len()
                } else {
                    v as usize != frames.len()
                }
            })
        })
    {
        return Err(DicosError::Validation(
            "invalid encapsulated codestream count or empty codestream".into(),
        ));
    }
    write_file(
        writer,
        ds,
        Output::Fragmented(max_fragment_len, !ts.is_jpeg_2000_mc()),
    )
}

/// Write a Part 10 file with an Implicit VR Little Endian dataset.
///
/// Accepts native pixels, including datasets read from deflated or big-endian
/// files. File metadata remains Explicit VR Little Endian. Encapsulated pixels
/// must first be decoded. The source dataset is unchanged.
///
/// The reader needs a dictionary to recover VRs. Unknown scalar tags will be
/// read as raw bytes. Sequences use undefined length to preserve their item
/// structure. Conflicting registered VRs are rejected before writing.
pub fn write_implicit_vr<W: Write>(writer: &mut W, ds: &Dataset) -> Result<u64, DicosError> {
    if ds.is_encapsulated() || ds.transfer_syntax().is_jpip() {
        return Err(DicosError::UnsupportedTransferSyntax(
            ds.transfer_syntax().uid().into(),
        ));
    }
    check_implicit(ds, PixelContext::new(ds), 0)?;
    write_file(writer, ds, Output::Implicit)
}

fn check_implicit(ds: &Dataset, context: PixelContext<'_>, depth: usize) -> Result<(), DicosError> {
    for elem in ds.iter().filter(|e| depth != 0 || !e.tag.is_group_0002()) {
        let signed = context.signed(elem.tag)?.unwrap_or(false);
        let sequence = matches!(elem.value, Value::Sequence(_));
        if (elem.vr == Vr::SQ) != sequence && !(sequence && elem.vr == Vr::UN)
            || matches!(elem.value, Value::PixelData(PixelData::Encapsulated { .. }))
            || elem.tag.implicit_vr(signed).is_some_and(|vr| {
                vr != elem.vr && !(vr == Vr::OW && elem.tag.value_multiplicity(elem.vr).is_some())
            })
        {
            return Err(DicosError::Validation(format!(
                "cannot encode {} ({}) without an explicit VR",
                elem.tag, elem.vr
            )));
        }
        if let Value::Sequence(items) = &elem.value {
            if depth >= crate::reader::MAX_NESTING_DEPTH {
                return Err(DicosError::NestingTooDeep {
                    max: crate::reader::MAX_NESTING_DEPTH,
                });
            }
            for (i, item) in items.iter().enumerate() {
                check_implicit(item, context.item(elem.tag, i, item), depth + 1)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Output {
    Standard,
    Implicit,
    BigEndian,
    Fragmented(usize, bool),
}

impl Output {
    fn write_u16(self, w: &mut impl Write, n: u16) -> io::Result<()> {
        match self {
            Self::BigEndian => w.write_u16::<BigEndian>(n),
            _ => w.write_u16::<LittleEndian>(n),
        }
    }

    fn write_u32(self, w: &mut impl Write, n: u32) -> io::Result<()> {
        match self {
            Self::BigEndian => w.write_u32::<BigEndian>(n),
            _ => w.write_u32::<LittleEndian>(n),
        }
    }

    fn write_tag(self, w: &mut impl Write, tag: tag::Tag) -> io::Result<()> {
        self.write_u16(w, tag.group)?;
        self.write_u16(w, tag.element)
    }
}

/// Write just the dataset body using the specified transfer syntax UID.
/// Omits the Part 10 preamble, magic and all top-level group 0002 elements.
/// Supports native little-endian datasets, retired explicit big endian and
/// deflated explicit VR. Encapsulated frames require their original syntax.
/// Returns the number of bytes written without changing the dataset.
pub fn write_dataset(writer: &mut impl Write, ds: &Dataset, uid: &str) -> Result<u64, DicosError> {
    let syntax = transfer::raw_syntax(uid)?;
    if syntax.is_encapsulated()
        && (ds.contains(tag::FLOAT_PIXEL_DATA) || ds.contains(tag::DOUBLE_FLOAT_PIXEL_DATA))
    {
        return Err(DicosError::Validation(
            "cannot encapsulate floating-point pixels".into(),
        ));
    }
    if ds.contains(tag::PIXEL_DATA)
        && (syntax.is_encapsulated() != ds.pixel_data().is_some_and(PixelData::is_compressed)
            || (syntax.is_encapsulated() && ds.transfer_syntax().uid() != uid))
    {
        return Err(DicosError::Validation(
            "raw output requires matching pixel encoding".into(),
        ));
    }
    let output = if !syntax.is_little_endian() {
        Output::BigEndian
    } else if syntax.is_explicit_vr() {
        Output::Standard
    } else {
        check_implicit(ds, PixelContext::new(ds), 0)?;
        Output::Implicit
    };
    write_encoded(writer, ds, output, syntax, false)
}

fn write_file<W: Write>(writer: &mut W, ds: &Dataset, output: Output) -> Result<u64, DicosError> {
    write_encoded(writer, ds, output, ds.transfer_syntax(), true)
}

// A change to the top-level transfer syntax cannot silently relabel a
// compressed icon or another encapsulated sequence item.
fn check_item_codecs(ds: &Dataset, uid: &str, depth: usize) -> Result<(), DicosError> {
    if depth > crate::reader::MAX_NESTING_DEPTH {
        return Err(DicosError::NestingTooDeep {
            max: crate::reader::MAX_NESTING_DEPTH,
        });
    }
    for elem in ds.iter() {
        if let Value::Sequence(items) = &elem.value {
            for item in items {
                if item
                    .inherited_codec
                    .as_deref()
                    .is_some_and(|codec| codec != uid)
                {
                    return Err(crate::modality::invalid(
                        elem.tag,
                        "nested pixel codec differs from output transfer syntax",
                    ));
                }
                check_item_codecs(item, uid, depth + 1)?;
            }
        }
    }
    Ok(())
}

fn write_encoded(
    writer: &mut impl Write,
    ds: &Dataset,
    output: Output,
    syntax: transfer::TransferSyntax,
    part10: bool,
) -> Result<u64, DicosError> {
    let implicit = matches!(output, Output::Implicit);
    ds.validate_pixel_storage()?;
    check_item_codecs(ds, syntax.uid(), 0)?;
    if syntax.is_jpeg_2000_mc() && ds.contains(tag::PIXEL_DATA) {
        ds.collection_boundaries()?;
    }
    if syntax.is_jpip() {
        ds.validate_jpip_reference()?;
    } else if ds.transfer_syntax().is_jpip() {
        return Err(DicosError::UnsupportedTransferSyntax(syntax.uid().into()));
    }
    let deflated = !implicit && syntax.is_deflated();
    if transfer::single_fragment(syntax.uid()) && ds.contains(tag::PIXEL_DATA) {
        let raw_len = if syntax.uid() == transfer::ENCAPSULATED_UNCOMPRESSED {
            crate::native_frame::raw_length(ds)?
        } else {
            None
        };
        match ds.pixel_data() {
            Some(PixelData::Encapsulated { frames, .. })
                if !frames.is_empty()
                    && frames
                        .iter()
                        .all(|f| !f.is_empty() && raw_len.is_none_or(|len| f.len() == len))
                    && (!ds.contains(tag::NUMBER_OF_FRAMES)
                        || ds.number_of_frames() as usize == frames.len()) => {}
            _ => {
                return Err(DicosError::Validation(
                    "expected one fragment per frame for this transfer syntax".into(),
                ))
            }
        }
    }
    if deflated && ds.pixel_data().is_some_and(PixelData::is_compressed) {
        return Err(DicosError::Validation(
            "dataset deflation requires native pixels".into(),
        ));
    }
    // Extended offsets are only legal for one fragment per frame.
    let extended = if !matches!(output, Output::Fragmented(..))
        && (ds.contains(tag::EXTENDED_OFFSET_TABLE)
            || ds.contains(tag::EXTENDED_OFFSET_TABLE_LENGTHS))
    {
        Some(extended_tables(ds)?)
    } else {
        None
    };
    let total = if ds.contains(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH) {
        let length = ds
            .pixel_data()
            .and_then(PixelData::encapsulated_value_length)
            .ok_or_else(|| {
                DicosError::Validation("total length requires encapsulated pixel data".into())
            })?;
        Some(Element::new(
            tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
            Vr::UV,
            Value::U64(length),
        ))
    } else {
        None
    };
    let mut cw = CountingWriter::new(writer);

    if part10 {
        write_metadata(&mut cw, ds, &syntax, implicit)?;
    }
    if deflated {
        let start = cw.count;
        let mut encoder =
            flate2::write::DeflateEncoder::new(&mut cw, flate2::Compression::default());
        write_body(&mut encoder, ds, extended, total, Output::Standard)?;
        encoder.finish()?;
        if (cw.count - start) % 2 != 0 {
            cw.write_all(&[0])?;
        }
    } else {
        write_body(&mut cw, ds, extended, total, output)?;
    }
    Ok(cw.count)
}

fn write_metadata(
    cw: &mut impl Write,
    ds: &Dataset,
    syntax: &transfer::TransferSyntax,
    implicit: bool,
) -> Result<(), DicosError> {
    // 1. Preamble (128 zeros)
    cw.write_all(&[0u8; 128])?;

    // 2. DICM magic
    cw.write_all(b"DICM")?;

    // Metadata always uses explicit VR, independent of the body encoding.
    let default_ts = Element::new(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        Value::Str(
            if implicit {
                transfer::IMPLICIT_VR_LITTLE_ENDIAN
            } else {
                transfer::EXPLICIT_VR_LITTLE_ENDIAN
            }
            .into(),
        ),
    );
    let ts = ds
        .get(tag::TRANSFER_SYNTAX_UID)
        .filter(|_| {
            !implicit
                && !matches!(
                    syntax.uid(),
                    transfer::IMPLICIT_VR_LITTLE_ENDIAN | transfer::EXPLICIT_VR_BIG_ENDIAN
                )
        })
        .unwrap_or(&default_ts);
    let mut meta: Vec<_> = ds
        .iter()
        .filter(|e| {
            e.tag.group == 2
                && !matches!(
                    e.tag,
                    tag::FILE_META_INFORMATION_GROUP_LENGTH | tag::TRANSFER_SYNTAX_UID
                )
        })
        .collect();
    meta.push(ts);
    meta.sort_by_key(|e| e.tag);
    let mut meta_buf = Vec::new();
    for elem in meta {
        write_element(
            &mut meta_buf,
            elem,
            None,
            Charset::default(),
            Output::Standard,
        )?;
    }

    let group_length = u32::try_from(meta_buf.len())
        .map_err(|_| DicosError::Validation("group 0002 is too large".into()))?;

    write_element(
        cw,
        &Element::new(
            tag::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::UL,
            Value::U32(group_length),
        ),
        None,
        Charset::default(),
        Output::Standard,
    )?;
    cw.write_all(&meta_buf)?;

    Ok(())
}

fn write_body(
    writer: &mut impl Write,
    ds: &Dataset,
    extended: Option<[Element; 2]>,
    total: Option<Element>,
    output: Output,
) -> Result<(), DicosError> {
    // Without a count, an empty offset table denotes one fragmented frame.
    // Insert the missing attribute in tag order without cloning the dataset.
    let frames = ds.pixel_data().map_or(0, PixelData::num_frames);
    let mut needs_count = frames > 1 && !ds.contains(tag::NUMBER_OF_FRAMES);
    let bits = ds.bits_allocated();
    let charset = Charset::default().for_dataset(ds);
    let declaration = crate::charset::needs_utf8(ds).then(|| {
        Element::new(
            tag::SPECIFIC_CHARACTER_SET,
            Vr::CS,
            Value::Str("ISO_IR 192".into()),
        )
    });
    let mut pending = declaration.as_ref();
    for elem in ds.iter().filter(|e| e.tag.group != 2) {
        if matches!(
            elem.tag,
            tag::EXTENDED_OFFSET_TABLE
                | tag::EXTENDED_OFFSET_TABLE_LENGTHS
                | tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH
        ) {
            continue;
        }

        if elem.tag > tag::SPECIFIC_CHARACTER_SET {
            if let Some(declaration) = pending.take() {
                write_element(writer, declaration, None, charset, output)?;
            }
        }
        if needs_count && elem.tag > tag::NUMBER_OF_FRAMES {
            let count = Element::new(
                tag::NUMBER_OF_FRAMES,
                Vr::IS,
                Value::Str(frames.to_string()),
            );
            write_element(writer, &count, None, charset, output)?;
            needs_count = false;
        }
        if elem.tag == tag::PIXEL_DATA {
            if let Some(tables) = &extended {
                for table in tables {
                    write_element(writer, table, None, charset, output)?;
                }
            }
            if let Some(total) = &total {
                write_element(writer, total, None, charset, output)?;
            }
        }
        write_element(writer, elem, bits, charset, output)?;
    }
    if let Some(declaration) = pending {
        write_element(writer, declaration, None, charset, output)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Header {
    tag: tag::Tag,
    vr: Vr,
    output: Output,
}

impl Header {
    fn swap_width(&self) -> Option<usize> {
        self.vr
            .endian_word_size(self.tag)
            .filter(|_| matches!(self.output, Output::BigEndian))
    }
}

/// Writes a single element, using `bits_allocated` when encoding native pixels.
fn write_element<W: Write>(
    w: &mut W,
    elem: &Element,
    bits_allocated: Option<u16>,
    charset: Charset,
    output: Output,
) -> Result<(), DicosError> {
    // Encapsulated Pixel Data is an octet stream even for 16-bit images.
    let vr = match &elem.value {
        Value::PixelData(PixelData::Encapsulated { .. }) => Vr::OB,
        Value::PixelData(PixelData::Native { .. }) if matches!(output, Output::BigEndian) => {
            if matches!(bits_allocated, Some(1 | 8)) {
                Vr::OB
            } else {
                Vr::OW
            }
        }
        _ => elem.vr,
    };
    let header = &Header {
        tag: elem.tag,
        vr,
        output,
    };

    // Stream large payloads straight to the output. Only sequence items
    // require buffering to determine their individual lengths.
    match &elem.value {
        Value::PixelData(PixelData::Encapsulated { frames, offsets }) => {
            write_header(w, header, None)?;
            let (limit, with_bot) = match output {
                Output::Fragmented(limit, per_frame) => (
                    limit,
                    per_frame && fits_basic_table(frames.iter().map(Vec::len), limit),
                ),
                _ => (usize::MAX, !offsets.is_empty()),
            };
            write_encapsulated(w, frames, limit, with_bot)
        }
        Value::PixelData(PixelData::Native { frames }) => {
            write_native(w, header, frames, bits_allocated)
        }
        Value::Sequence(items) => {
            write_header(w, header, None)?;
            // Fragment only the top-level Pixel Data, never a nested icon.
            let nested = match output {
                _ if elem.vr == Vr::UN => Output::Implicit,
                Output::Fragmented(..) => Output::Standard,
                other => other,
            };
            for item in items {
                let mut buf = Vec::new();
                let bits = item.bits_allocated();
                let charset = charset.for_dataset(item);
                for child in item.iter() {
                    write_element(&mut buf, child, bits, charset, nested)?;
                }
                write_item_header(w, buf.len(), nested)?;
                w.write_all(&buf)?;
            }
            write_delimiter(w, nested)
        }
        Value::Bytes(bytes) => write_bytes(w, header, bytes),
        Value::Str(s) => write_string(w, header, charset, s),
        Value::Strings(values) => write_string(w, header, charset, &values.join("\\")),
        Value::U16(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::U64(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::I64(v) => write_bytes(w, header, &v.to_le_bytes()),
        #[cfg(target_endian = "little")]
        Value::U64s(v) if elem.vr == Vr::OV => write_bytes(w, header, bytemuck::cast_slice(v)),
        Value::U64s(v) => write_numbers(w, header, v, u64::to_le_bytes),
        Value::I64s(v) => write_numbers(w, header, v, i64::to_le_bytes),
        Value::Tags(tags) => write_numbers(w, header, tags, |tag| {
            let [g0, g1] = tag.group.to_le_bytes();
            let [e0, e1] = tag.element.to_le_bytes();
            [g0, g1, e0, e1]
        }),
        #[cfg(target_endian = "little")]
        Value::U32s(v) if elem.vr == Vr::OL => write_bytes(w, header, bytemuck::cast_slice(v)),
        Value::U32s(v) => write_numbers(w, header, v, u32::to_le_bytes),
        Value::U32(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::I16s(v) => write_numbers(w, header, v, i16::to_le_bytes),
        Value::I16(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::I32s(v) => write_numbers(w, header, v, i32::to_le_bytes),
        Value::I32(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::F32(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::F64(v) => write_bytes(w, header, &v.to_le_bytes()),
        Value::U16s(v) => write_numbers(w, header, v, u16::to_le_bytes),
        #[cfg(target_endian = "little")]
        Value::F32s(v) if elem.vr == Vr::OF => write_bytes(w, header, bytemuck::cast_slice(v)),
        #[cfg(target_endian = "little")]
        Value::F64s(v) if elem.vr == Vr::OD => write_bytes(w, header, bytemuck::cast_slice(v)),
        Value::F32s(v) => write_numbers(w, header, v, f32::to_le_bytes),
        Value::F64s(v) => write_numbers(w, header, v, f64::to_le_bytes),
    }
}

fn write_numbers<T: Copy, const N: usize>(
    w: &mut impl Write,
    elem: &Header,
    values: &[T],
    bytes: fn(T) -> [u8; N],
) -> Result<(), DicosError> {
    let wire = write_header(w, elem, Some(values.len().saturating_mul(N)))?;
    let swap = wire.swap_width();
    for &v in values {
        let mut data = bytes(v);
        if let Some(width) = swap {
            for word in data.chunks_exact_mut(width) {
                word.reverse();
            }
        }
        w.write_all(&data)?;
    }
    Ok(())
}

pub(crate) fn write_words(
    w: &mut impl Write,
    frame: &[u16],
    eight_bit: bool,
) -> Result<(), DicosError> {
    if eight_bit {
        for chunk in frame.chunks(8192) {
            let mut bytes = [0; 8192];
            for (dst, &v) in bytes.iter_mut().zip(chunk) {
                *dst = u8::try_from(v).map_err(|_| {
                    DicosError::Validation(format!(
                        "native sample {v} does not fit in 8-bit pixel data"
                    ))
                })?;
            }
            w.write_all(&bytes[..chunk.len()])?;
        }
    } else {
        #[cfg(target_endian = "little")]
        w.write_all(bytemuck::cast_slice(frame))?;
        #[cfg(target_endian = "big")]
        for &sample in frame {
            w.write_u16::<LittleEndian>(sample)?;
        }
    }
    Ok(())
}

fn write_native(
    w: &mut impl Write,
    elem: &Header,
    frames: &[Vec<u16>],
    bits_allocated: Option<u16>,
) -> Result<(), DicosError> {
    let samples = frames
        .iter()
        .try_fold(0usize, |n, f| n.checked_add(f.len()))
        .ok_or_else(|| DicosError::Validation("native pixel count overflow".into()))?;
    if let Some(bits @ (24 | 40 | 56)) = bits_allocated {
        let width = usize::from(bits / 8);
        let words = width.div_ceil(2);
        let invalid = || DicosError::Validation(format!("invalid native {bits}-bit pixel data"));
        crate::native_frame::validate_packed_words(frames, bits)?;
        let size = (samples / words)
            .checked_mul(width)
            .and_then(|n| n.checked_add(n % 2))
            .ok_or_else(invalid)?;
        write_header(w, elem, Some(size))?;
        // OW byte order applies to words in the concatenated stream, even
        // when a word straddles two samples or two frames (PS3.5 Annex D).
        let mut bytes = frames
            .iter()
            .flat_map(|f| f.chunks_exact(words))
            .flat_map(|cell| cell.iter().flat_map(|v| v.to_le_bytes()).take(width));
        let mut buf = [0u8; 8192];
        let mut left = size;
        while left > 0 {
            let n = left.min(buf.len());
            for pair in buf[..n].chunks_exact_mut(2) {
                pair[0] = bytes.next().ok_or_else(invalid)?;
                pair[1] = bytes.next().unwrap_or(0);
                if matches!(elem.output, Output::BigEndian) {
                    pair.reverse();
                }
            }
            w.write_all(&buf[..n])?;
            left -= n;
        }
        return Ok(());
    }
    if bits_allocated == Some(1) {
        write_header(w, elem, Some(samples.div_ceil(16) * 2))?;
        let mut buf = [0u8; 8192];
        let mut used = 0;
        for &v in frames.iter().flatten() {
            if v > 1 {
                return Err(DicosError::Validation(
                    "binary pixels must be 0 or 1".into(),
                ));
            }
            buf[used / 8] |= (v as u8) << (used % 8);
            used += 1;
            if used == buf.len() * 8 {
                w.write_all(&buf)?;
                buf.fill(0);
                used = 0;
            }
        }
        w.write_all(&buf[..used.div_ceil(16) * 2])?;
        return Ok(());
    }
    let width = if bits_allocated == Some(8) { 1 } else { 2 };
    let size = samples
        .checked_mul(width)
        .ok_or_else(|| DicosError::Validation("native pixel data too large".into()))?;
    write_header(w, elem, Some(size.saturating_add(size % 2)))?;
    for frame in frames {
        if matches!(elem.output, Output::BigEndian) && width == 2 {
            for chunk in frame.chunks(4096) {
                let mut buf = [0; 8192];
                for (bytes, sample) in buf.chunks_exact_mut(2).zip(chunk) {
                    bytes.copy_from_slice(&sample.to_be_bytes());
                }
                w.write_all(&buf[..chunk.len() * 2])?;
            }
        } else {
            write_words(w, frame, width == 1)?;
        }
    }
    if size % 2 != 0 {
        w.write_all(&[0])?;
    }
    Ok(())
}

/// Choose the wire VR after encoding and padding the value. PS3.5 §6.2.2
/// uses UN for oversized short VRs. Its payload stays little endian even
/// when the outer tag and length use big endian. Group 0002 forbids UN.
fn write_header(
    w: &mut impl Write,
    elem: &Header,
    length: Option<usize>,
) -> Result<Header, DicosError> {
    let mut elem = *elem;
    let implicit = matches!(elem.output, Output::Implicit);
    elem.output.write_tag(w, elem.tag)?;
    if !implicit {
        if !elem.vr.is_long_vr() && !elem.tag.is_group_0002() && length.is_some_and(|n| n > 65534) {
            elem.vr = Vr::UN;
        }
        w.write_all(&elem.vr.as_bytes())?;
    }
    if implicit || elem.vr.is_long_vr() {
        let len = match length {
            None => u32::MAX,
            Some(n) => u32::try_from(n)
                .ok()
                .filter(|&n| n != u32::MAX)
                .ok_or_else(|| {
                    DicosError::Validation(format!("value too large for element {}", elem.tag))
                })?,
        };
        if !implicit {
            w.write_all(&[0, 0])?;
        }
        elem.output.write_u32(w, len)?;
    } else {
        let n = length.ok_or_else(|| {
            DicosError::Validation(format!(
                "undefined length not supported for short VR {}",
                elem.vr
            ))
        })?;
        let len = u16::try_from(n).map_err(|_| {
            DicosError::Validation(format!(
                "value too large for short-VR element {} ({n} bytes, max 65535)",
                elem.tag
            ))
        })?;
        elem.output.write_u16(w, len)?;
    }
    Ok(elem)
}

fn write_bytes(w: &mut impl Write, elem: &Header, bytes: &[u8]) -> Result<(), DicosError> {
    let pad = bytes.len() % 2;
    let wire = write_header(w, elem, Some(bytes.len() + pad))?;
    if let Some(width) = wire.swap_width() {
        if bytes.len() % width != 0 {
            return Err(DicosError::Validation(format!(
                "misaligned numeric value at {}",
                elem.tag
            )));
        }
        for chunk in bytes.chunks(8192) {
            let mut buf = [0; 8192];
            let data = &mut buf[..chunk.len()];
            data.copy_from_slice(chunk);
            for word in data.chunks_exact_mut(width) {
                word.reverse();
            }
            w.write_all(data)?;
        }
    } else {
        w.write_all(bytes)?;
    }
    if pad != 0 {
        w.write_all(&[if elem.vr.is_string() && elem.vr != Vr::UI {
            b' '
        } else {
            0
        }])?;
    }
    Ok(())
}

fn write_string(
    w: &mut impl Write,
    elem: &Header,
    charset: Charset,
    s: &str,
) -> Result<(), DicosError> {
    let s = charset.for_tag(elem.tag).encode(elem.vr, s)?;
    let pad = s.len() % 2;
    write_header(w, elem, Some(s.len() + pad))?;
    w.write_all(&s)?;
    if pad != 0 {
        w.write_all(&[if elem.vr == Vr::UI { 0 } else { b' ' }])?;
    }
    Ok(())
}

fn write_item_header(w: &mut impl Write, length: usize, output: Output) -> Result<(), DicosError> {
    let len = u32::try_from(length)
        .ok()
        .filter(|&n| n != u32::MAX)
        .ok_or_else(|| DicosError::Validation("item too large".into()))?;
    output.write_tag(w, tag::ITEM)?;
    output.write_u32(w, len)?;
    Ok(())
}

fn write_delimiter(w: &mut impl Write, output: Output) -> Result<(), DicosError> {
    output.write_tag(w, tag::SEQUENCE_DELIMITATION_ITEM)?;
    output.write_u32(w, 0)?;
    Ok(())
}

// Every full fragment is even. Only the last fragment can contribute padding.
fn frame_span(len: usize, limit: usize) -> u64 {
    len as u64 + (len % 2) as u64 + 8 * len.div_ceil(limit) as u64
}

fn fits_basic_table(lengths: impl ExactSizeIterator<Item = usize>, limit: usize) -> bool {
    // Only frame starts need to fit. The last frame can end beyond 4 GiB.
    let count = lengths.len();
    count <= u32::MAX as usize / 4
        && lengths
            .take(count.saturating_sub(1))
            .try_fold(0u32, |sum, len| {
                sum.checked_add(u32::try_from(frame_span(len, limit)).ok()?)
            })
            .is_some()
}

fn write_encapsulated(
    w: &mut impl Write,
    frames: &[Vec<u8>],
    limit: usize,
    with_bot: bool,
) -> Result<(), DicosError> {
    if with_bot {
        write_item_header(w, frames.len().saturating_mul(4), Output::Standard)?;
        let mut offset = 0u64;
        for frame in frames {
            w.write_u32::<LittleEndian>(u32::try_from(offset).map_err(|_| {
                DicosError::Validation("encapsulated pixel data offsets overflow u32".into())
            })?)?;
            offset += frame_span(frame.len(), limit);
        }
    } else {
        write_item_header(w, 0, Output::Standard)?;
    }
    for frame in frames {
        if frame.is_empty() {
            return Err(DicosError::Validation("empty encapsulated frame".into()));
        }
        for fragment in frame.chunks(limit) {
            write_item_header(w, fragment.len() + fragment.len() % 2, Output::Standard)?;
            w.write_all(fragment)?;
            if fragment.len() % 2 != 0 {
                w.write_all(&[0])?;
            }
        }
    }
    write_delimiter(w, Output::Standard)
}

/// A writer wrapper that counts bytes written.
struct CountingWriter<W> {
    inner: W,
    count: u64,
}

impl<W: Write> CountingWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, count: 0 }
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.count += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader;
    use crate::tag;
    use crate::transfer;

    /// Helper: build a dataset, write it, read it back, and verify roundtrip.
    #[test]
    fn fragmented_basic_table_checks_starts_and_header_overhead() {
        let max = u32::MAX as usize - 1;
        assert!(fits_basic_table([max - 8, max].into_iter(), max));
        assert!(!fits_basic_table([max - 8, max].into_iter(), 1024));
        assert!(!fits_basic_table([max / 2, max / 2, 2].into_iter(), max));
        assert!(fits_basic_table([max].into_iter(), 2));
        assert!(!fits_basic_table(
            (0..(u32::MAX as usize / 4 + 1)).map(|_| 2),
            2
        ));
    }

    fn roundtrip(ds: &Dataset) -> Dataset {
        let mut buf = Vec::new();
        write(&mut buf, ds).expect("write should succeed");
        reader::parse(io::Cursor::new(buf)).expect("parse should succeed")
    }

    #[test]
    fn write_injects_transfer_syntax_when_missing() {
        let mut ds = Dataset::new();
        ds.put_string(tag::PATIENT_NAME, Vr::PN, "DOE^ALICE");

        let rt = roundtrip(&ds);
        assert_eq!(
            rt.get_string(tag::TRANSFER_SYNTAX_UID),
            Some(transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        );
    }

    #[test]
    fn write_recomputes_meta_group_length() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_string(tag::SOP_CLASS_UID, Vr::UI, "1.2.3.4");
        ds.put_string(tag::PATIENT_NAME, Vr::PN, "META^TEST");

        let rt = roundtrip(&ds);
        let elem = rt
            .get(tag::FILE_META_INFORMATION_GROUP_LENGTH)
            .expect("meta group length should be present");
        match &elem.value {
            Value::U32(v) => assert!(*v > 0),
            other => panic!("expected UL group length, got {other:?}"),
        }
    }

    #[test]
    fn roundtrip_string_elements() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_string(tag::PATIENT_NAME, Vr::PN, "SMITH^ALICE");
        ds.put_string(tag::PATIENT_ID, Vr::LO, "12345");
        ds.put_string(tag::MODALITY, Vr::CS, "DX");
        ds.put_string(tag::STUDY_DESCRIPTION, Vr::LO, "Baggage Scan");

        let rt = roundtrip(&ds);

        assert_eq!(rt.get_string(tag::PATIENT_NAME), Some("SMITH^ALICE"));
        assert_eq!(rt.get_string(tag::PATIENT_ID), Some("12345"));
        assert_eq!(rt.modality(), "DX");
        assert_eq!(rt.get_string(tag::STUDY_DESCRIPTION), Some("Baggage Scan"));
    }

    #[test]
    fn roundtrip_numeric_elements() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_u16(tag::ROWS, Vr::US, 512);
        ds.put_u16(tag::COLUMNS, Vr::US, 256);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
        ds.put_u16(tag::BITS_STORED, Vr::US, 12);
        ds.put_u16(tag::HIGH_BIT, Vr::US, 11);
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);

        let rt = roundtrip(&ds);

        assert_eq!(rt.rows(), Some(512));
        assert_eq!(rt.columns(), Some(256));
        assert_eq!(rt.bits_allocated(), Some(16));
        assert_eq!(rt.get_u16(tag::BITS_STORED), Some(12));
        assert_eq!(rt.pixel_representation(), Some(0));
    }

    #[test]
    fn streams_native_and_compressed_frames_without_a_volume_sized_write() {
        #[derive(Default)]
        struct Sink {
            bytes: Vec<u8>,
            largest: usize,
        }
        impl Write for Sink {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.largest = self.largest.max(data.len());
                self.bytes.extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 128);
        ds.put_u16(tag::COLUMNS, Vr::US, 128);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "3");
        for (bits, pixels, max_write) in [
            (8, PixelData::native(vec![vec![255; 16384]; 3]), 8192),
            (16, PixelData::native(vec![vec![65535; 16384]; 3]), 32768),
            (
                16,
                PixelData::encapsulated(vec![vec![1; 4096]; 3], vec![0, 4104, 8208]),
                4096,
            ),
        ] {
            ds.put_u16(tag::BITS_ALLOCATED, Vr::US, bits);
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OW,
                Value::PixelData(pixels),
            ));
            let mut sink = Sink::default();
            let count = write(&mut sink, &ds).unwrap();
            assert_eq!(count, sink.bytes.len() as u64);
            assert!(sink.largest <= max_write);
            let parsed = reader::parse(sink.bytes.as_slice()).unwrap();
            assert_eq!(parsed.pixel_data(), ds.pixel_data());
        }
    }

    #[test]
    fn roundtrip_native_pixel_data() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_u16(tag::ROWS, Vr::US, 2);
        ds.put_u16(tag::COLUMNS, Vr::US, 2);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);

        // Write pixel data as raw bytes (OW)
        let pixels: Vec<u16> = vec![100, 200, 300, 400];
        let mut pixel_bytes = Vec::new();
        for p in &pixels {
            pixel_bytes.extend_from_slice(&p.to_le_bytes());
        }
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::Bytes(pixel_bytes),
        ));

        let rt = roundtrip(&ds);

        assert_eq!(rt.rows(), Some(2));
        assert_eq!(rt.columns(), Some(2));
        // After roundtrip the reader normalizes raw OW bytes to PixelData::Native
        let pd = rt.pixel_data().expect("pixel_data() should return Some");
        let frames = pd.native_frames().expect("should be native pixel data");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0], vec![100u16, 200, 300, 400]);
    }

    #[test]
    fn roundtrip_encapsulated_pixel_data() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_u16(tag::ROWS, Vr::US, 4);
        ds.put_u16(tag::COLUMNS, Vr::US, 4);

        let compressed_frame = vec![0xFF, 0xD8, 0x00, 0x01, 0x02, 0x03];
        let pd = PixelData::encapsulated(vec![compressed_frame.clone()], vec![0]);
        ds.insert(Element::new(tag::PIXEL_DATA, Vr::OW, Value::PixelData(pd)));

        let rt = roundtrip(&ds);

        let pd_elem = rt.get(tag::PIXEL_DATA).expect("should have pixel data");
        match &pd_elem.value {
            Value::PixelData(pd) => {
                assert!(pd.is_compressed());
                assert_eq!(pd.num_frames(), 1);
                assert_eq!(pd.encapsulated_frame(0), Some(compressed_frame.as_slice()));
                assert_eq!(pd.offsets(), &[0]);
            }
            other => panic!("expected PixelData, got {other:?}"),
        }
    }

    #[test]
    fn roundtrip_signed_values() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.insert(Element::new(
            tag::RESCALE_INTERCEPT,
            Vr::DS,
            Value::Str("-1024".into()),
        ));

        let rt = roundtrip(&ds);

        let ri = rt
            .get(tag::RESCALE_INTERCEPT)
            .and_then(|e| e.value.as_f64());
        assert_eq!(ri, Some(-1024.0));
    }

    #[test]
    fn write_produces_valid_preamble_and_magic() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );

        let mut buf = Vec::new();
        write(&mut buf, &ds).expect("write should succeed");

        // First 128 bytes should be zero
        assert!(buf[..128].iter().all(|&b| b == 0));
        // Followed by DICM
        assert_eq!(&buf[128..132], b"DICM");
    }

    #[test]
    fn roundtrip_multiple_frames() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        );

        let pd = PixelData::encapsulated(
            vec![vec![0x01, 0x02, 0x03, 0x04], vec![0x05, 0x06, 0x07, 0x08]],
            vec![0, 12],
        );
        ds.insert(Element::new(tag::PIXEL_DATA, Vr::OW, Value::PixelData(pd)));

        let rt = roundtrip(&ds);
        let pd_elem = rt.get(tag::PIXEL_DATA).expect("should have pixel data");
        match &pd_elem.value {
            Value::PixelData(pd) => {
                assert_eq!(pd.num_frames(), 2);
                assert_eq!(
                    pd.encapsulated_frame(0),
                    Some(&[0x01, 0x02, 0x03, 0x04][..])
                );
                assert_eq!(
                    pd.encapsulated_frame(1),
                    Some(&[0x05, 0x06, 0x07, 0x08][..])
                );
            }
            other => panic!("expected PixelData, got {other:?}"),
        }
    }

    // --- Review findings 1–3 (and 5, which is needed for odd 8-bit writes) ---

    /// Finding 3: 8-bit native samples must not be widened to 16-bit on write.
    /// The review probe writes raw OB bytes, parses to Native, then writes again.
    #[test]
    fn roundtrip_8bit_native_pixels() {
        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 1);
        ds.put_u16(tag::COLUMNS, Vr::US, 2);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::Bytes(vec![10, 20]),
        ));

        let first = roundtrip(&ds);
        assert_eq!(
            first.pixel_data(),
            Some(&PixelData::Native {
                frames: vec![vec![10, 20]]
            })
        );
        assert_eq!(first.bits_allocated(), Some(8));

        let second = roundtrip(&first);
        assert_eq!(first.pixel_data(), second.pixel_data());
        assert_eq!(second.bits_allocated(), Some(8));
    }

    /// Finding 3: 16-bit Native frames still round-trip unchanged.
    #[test]
    fn roundtrip_16bit_native_pixel_data_enum() {
        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 2);
        ds.put_u16(tag::COLUMNS, Vr::US, 2);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::PixelData(PixelData::native(vec![vec![100, 200, 300, 400]])),
        ));

        let rt = roundtrip(&ds);
        assert_eq!(
            rt.pixel_data(),
            Some(&PixelData::Native {
                frames: vec![vec![100, 200, 300, 400]]
            })
        );
    }

    /// Finding 5: an odd-sized 8-bit image is padded on write; the pad is
    /// not treated as a voxel on the next parse.
    #[test]
    fn roundtrip_8bit_odd_length_strips_padding() {
        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 1);
        ds.put_u16(tag::COLUMNS, Vr::US, 1);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::Bytes(vec![10, 0]),
        ));

        let first = roundtrip(&ds);
        assert_eq!(
            first.pixel_data(),
            Some(&PixelData::Native {
                frames: vec![vec![10]]
            })
        );

        let second = roundtrip(&first);
        assert_eq!(first.pixel_data(), second.pixel_data());
    }

    #[test]
    fn write_8bit_rejects_samples_that_do_not_fit() {
        let mut ds = Dataset::new();
        ds.put_u16(tag::ROWS, Vr::US, 1);
        ds.put_u16(tag::COLUMNS, Vr::US, 1);
        ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 8);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::PixelData(PixelData::native(vec![vec![256]])),
        ));

        let mut buf = Vec::new();
        let err = write(&mut buf, &ds).expect_err("8-bit overflow should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("256") && msg.contains("8-bit"),
            "unexpected error: {msg}"
        );
    }

    /// Finding 2: writing a dataset tagged Implicit VR Little Endian must
    /// still produce a file the reader can parse. The UID is normalized to
    /// Explicit VR Little Endian, matching the missing-UID path.
    #[test]
    fn implicit_vr_write_normalizes_to_explicit_and_roundtrips() {
        let mut ds = Dataset::new();
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        );
        ds.put_u16(tag::ROWS, Vr::US, 1);

        let rt = roundtrip(&ds);
        assert_eq!(
            rt.get_string(tag::TRANSFER_SYNTAX_UID),
            Some(transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        );
        assert_eq!(rt.rows(), Some(1));
    }

    /// Finding 2: compressed UIDs describe the pixel data and must be kept.
    #[test]
    fn compressed_transfer_syntax_is_preserved() {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
        ds.put_u16(tag::ROWS, Vr::US, 1);

        let rt = roundtrip(&ds);
        assert_eq!(
            rt.get_string(tag::TRANSFER_SYNTAX_UID),
            Some(transfer::JPEG_LS_LOSSLESS)
        );
        assert_eq!(rt.rows(), Some(1));
    }

    /// Finding 1: after fragments have been assembled into frames, a stale
    /// BOT must not be copied on write. The review probe starts from
    /// frames `[[1,2,3,4],[5,6]]` with leftover offsets `[0, 20]`.
    #[test]
    fn multi_fragment_roundtrip_recomputes_bot() {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(
                vec![vec![1, 2, 3, 4], vec![5, 6]],
                vec![0, 20],
            )),
        ));

        let rt = roundtrip(&ds);
        match rt.pixel_data() {
            Some(PixelData::Encapsulated { frames, offsets }) => {
                assert_eq!(frames, &vec![vec![1, 2, 3, 4], vec![5, 6]]);
                // Frame 0 is 4 bytes, so the item is 8 (header) + 4 = 12.
                assert_eq!(offsets, &vec![0, 12]);
            }
            other => panic!("expected encapsulated pixel data, got {other:?}"),
        }

        // A second cycle must be stable.
        let again = roundtrip(&rt);
        assert_eq!(rt.pixel_data(), again.pixel_data());
    }

    /// Finding 1: odd-length fragments are padded, and that pad is included
    /// in the recomputed offsets so frames stay separate.
    #[test]
    fn encapsulated_odd_length_frame_pads_and_keeps_boundaries() {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(
                vec![vec![1, 2, 3], vec![4, 5]],
                vec![0, 99],
            )),
        ));

        let rt = roundtrip(&ds);
        match rt.pixel_data() {
            Some(PixelData::Encapsulated { frames, offsets }) => {
                // The odd first frame is padded; the even second frame is not.
                assert_eq!(frames, &vec![vec![1, 2, 3, 0], vec![4, 5]]);
                // Padded body is 4 bytes, so the item is 8 + 4 = 12.
                assert_eq!(offsets, &vec![0, 12]);
            }
            other => panic!("expected encapsulated pixel data, got {other:?}"),
        }
    }

    #[test]
    fn missing_frame_count_is_derived_for_native_and_empty_bot_data() {
        for (ts, pd) in [
            (
                transfer::EXPLICIT_VR_LITTLE_ENDIAN,
                PixelData::native(vec![vec![1, 2], vec![3, 4]]),
            ),
            (
                transfer::JPEG_LS_LOSSLESS,
                PixelData::encapsulated(vec![vec![1, 2], vec![3, 4]], vec![]),
            ),
        ] {
            let mut ds = Dataset::new();
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, ts);
            ds.put_u16(tag::ROWS, Vr::US, 1);
            ds.put_u16(tag::COLUMNS, Vr::US, 2);
            ds.put_u16(tag::BITS_ALLOCATED, Vr::US, 16);
            let vr = if pd.is_compressed() { Vr::OB } else { Vr::OW };
            ds.insert(Element::new(tag::PIXEL_DATA, vr, Value::PixelData(pd)));
            let rt = roundtrip(&ds);
            assert!(!ds.contains(tag::NUMBER_OF_FRAMES));
            assert_eq!(rt.number_of_frames(), 2);
            assert_eq!(rt.pixel_data(), ds.pixel_data());
        }
    }

    /// Rewriting an assembled single frame preserves the empty BOT.
    #[test]
    fn empty_bot_is_preserved_on_rewrite() {
        let mut ds = Dataset::new();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(
                vec![vec![1, 2], vec![3, 4]],
                vec![],
            )),
        ));

        let rt = roundtrip(&ds);
        match rt.pixel_data() {
            Some(PixelData::Encapsulated { frames, offsets }) => {
                assert_eq!(frames, &vec![vec![1, 2, 3, 4]]);
                assert!(offsets.is_empty(), "BOT must stay empty: {offsets:?}");
            }
            other => panic!("expected encapsulated pixel data, got {other:?}"),
        }
        let again = roundtrip(&rt);
        assert_eq!(rt.pixel_data(), again.pixel_data());
    }

    /// Binary samples and paired 32-bit words must each survive a rewrite.
    #[test]
    fn roundtrip_binary_and_32bit_allocation() {
        for (bits, values) in [(1u16, vec![1]), (32, vec![513, 1027])] {
            let mut ds = Dataset::new();
            ds.put_u16(tag::ROWS, Vr::US, 1);
            ds.put_u16(tag::COLUMNS, Vr::US, 1);
            ds.put_u16(tag::BITS_ALLOCATED, Vr::US, bits);
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OW,
                Value::PixelData(PixelData::native_single(values.clone())),
            ));

            let mut buf = Vec::new();
            write(&mut buf, &ds).unwrap_or_else(|e| panic!("BitsAllocated {bits}: {e}"));
            let buf_first = buf.clone();
            let rt = reader::parse(io::Cursor::new(buf)).expect("parse should succeed");
            assert_eq!(
                rt.pixel_data(),
                Some(&PixelData::native_single(values.clone())),
                "BitsAllocated {bits}: samples changed"
            );
            let mut out = Vec::new();
            write(&mut out, &rt).unwrap_or_else(|e| panic!("rewrite {bits}: {e}"));
            assert_eq!(
                out, buf_first,
                "BitsAllocated {bits}: bytes changed on rewrite"
            );
        }
    }

    /// A NUL-padded Implicit VR UID (as built in memory) is still normalized.
    #[test]
    fn implicit_vr_uid_with_nul_padding_is_normalized() {
        let mut ds = Dataset::new();
        ds.insert(Element::new(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            Value::Str(format!("{}\0", transfer::IMPLICIT_VR_LITTLE_ENDIAN)),
        ));
        ds.put_u16(tag::ROWS, Vr::US, 1);

        let rt = roundtrip(&ds);
        assert_eq!(
            rt.get_string(tag::TRANSFER_SYNTAX_UID),
            Some(transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        );
        assert_eq!(rt.rows(), Some(1));
    }
}
