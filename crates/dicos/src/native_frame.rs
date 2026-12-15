//! Encapsulated frames with native sample layout (PS3.5 A.4.11 and A.4.13).
use std::borrow::Cow;
use std::io::Write;

use crate::{
    deflate,
    modality::{invalid, single},
    tag, transfer, CodecError, Dataset, DicosError, Element, PixelData, Value, Vr,
};

pub(crate) fn encode_bytes(uid: &str, bytes: &[u8], out: &mut dyn Write) -> Result<(), DicosError> {
    match uid {
        transfer::ENCAPSULATED_UNCOMPRESSED => out.write_all(bytes)?,
        transfer::DEFLATED_IMAGE_FRAME => deflate::encode_frame(bytes, out)?,
        _ => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
    }
    Ok(())
}

/// Pack a single frame, starting at bit zero even if the previous frame
/// ended on a partial byte. Whole-dataset native packing happens in the writer.
pub(crate) fn encode_bits(
    uid: &str,
    samples: impl ExactSizeIterator<Item = u16>,
    out: &mut dyn Write,
) -> Result<(), DicosError> {
    let mut packed = vec![0; samples.len().div_ceil(8)];
    for (i, value) in samples.enumerate() {
        packed[i / 8] |= (value as u8 & 1) << (i % 8);
    }
    encode_bytes(uid, &packed, out)
}

pub(crate) fn encode_words(
    uid: &str,
    words: &[u16],
    bits: u16,
    mut out: &mut dyn Write,
) -> Result<(), DicosError> {
    match uid {
        transfer::ENCAPSULATED_UNCOMPRESSED => {
            crate::writer::write_words(&mut out, words, bits == 8)
        }
        transfer::DEFLATED_IMAGE_FRAME => deflate::encode_words(words, bits, out),
        _ => Err(DicosError::UnsupportedTransferSyntax(uid.into())),
    }
}

// The extended table already identifies each unpadded length. The total
// length alone identifies only the final item's unpadded length.
pub(crate) fn remove_item_padding(ds: &mut Dataset) -> Result<(), DicosError> {
    let Some(len) = raw_length(ds)? else {
        return Ok(());
    };
    let extended = ds.contains(tag::EXTENDED_OFFSET_TABLE);
    let has_total = ds.contains(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH);
    let Some(Element {
        value: Value::PixelData(PixelData::Encapsulated { frames, .. }),
        ..
    }) = ds.get_mut(tag::PIXEL_DATA)
    else {
        return Err(DicosError::Validation(
            "expected encapsulated pixel data".into(),
        ));
    };
    let count = frames.len();
    for (i, frame) in frames.iter_mut().enumerate() {
        let length_known = extended || (has_total && i + 1 == count);
        if !length_known && frame.len() == len.next_multiple_of(2) {
            frame.truncate(len);
        }
        exact(frame, len)?;
    }
    Ok(())
}

fn exact(data: &[u8], expected: usize) -> Result<&[u8], CodecError> {
    if data.len() == expected {
        Ok(data)
    } else {
        Err(CodecError::InvalidData(
            "wrong uncompressed fragment length".into(),
        ))
    }
}

pub(crate) fn decode<'a>(
    uid: &str,
    data: &'a [u8],
    expected: usize,
) -> Result<Cow<'a, [u8]>, DicosError> {
    match uid {
        transfer::ENCAPSULATED_UNCOMPRESSED => Ok(Cow::Borrowed(exact(data, expected)?)),
        transfer::DEFLATED_IMAGE_FRAME => Ok(Cow::Owned(deflate::decode_frame(data, expected)?)),
        _ => Err(DicosError::UnsupportedTransferSyntax(uid.into())),
    }
}

// The codec trait carries no Bits Allocated. A padded single 8-bit pixel is
// indistinguishable from a 16-bit word, so the raw adapter always uses u16.
pub(crate) fn decode_gray16(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let n = u64::from(width) * u64::from(height);
    if !(1..=1 << 28).contains(&n) {
        return Err(CodecError::InvalidData(
            "invalid uncompressed frame dimensions".into(),
        ));
    }
    Ok((unpack_words(exact(data, n as usize * 2)?), width, height))
}

/// Check raw frame lengths when the Image Pixel metadata is available.
/// Partial datasets can still be inspected without inferring a sample width.
pub(crate) fn raw_length(ds: &Dataset) -> Result<Option<usize>, DicosError> {
    let Some(pixel) = ds.get(tag::PIXEL_DATA) else {
        return Ok(None);
    };
    if pixel.vr != Vr::OB {
        return Err(DicosError::Validation(
            "encapsulated uncompressed pixels require OB".into(),
        ));
    }
    let Some((count, bits)) = frame_layout(ds)? else {
        return Ok(None);
    };
    let n = (count * u64::from(bits)).div_ceil(8);
    if n == 0 || n >= u64::from(u32::MAX) || (bits != 1 && bits % 8 != 0) {
        return Err(DicosError::Validation(
            "invalid uncompressed fragment dimensions".into(),
        ));
    }
    Ok(Some(n as usize))
}

// Stored sample count and bits per sample. Four u16 factors fit in u64.
fn frame_layout(ds: &Dataset) -> Result<Option<(u64, u16)>, DicosError> {
    let (Some(rows), Some(cols), Some(bits), Some(samples)) = (
        ds.rows(),
        ds.columns(),
        ds.bits_allocated(),
        ds.get_u16(tag::SAMPLES_PER_PIXEL),
    ) else {
        return Ok(None);
    };
    let samples = if ds.get_string(tag::PHOTOMETRIC_INTERPRETATION) == Some("YBR_FULL_422") {
        if cols % 2 != 0 || samples != 3 {
            return Err(DicosError::Validation(
                "invalid packed YBR_FULL_422 frame".into(),
            ));
        }
        2
    } else {
        samples
    };
    Ok(Some((
        u64::from(rows) * u64::from(cols) * u64::from(samples),
        bits,
    )))
}

// PS3.5 §8.2. Check before the recovery reader normalizes native Pixel Data to OW.
pub(crate) fn validate_pixel_vr(ds: &Dataset) -> Result<(), DicosError> {
    let Some(elem) = ds.get(tag::PIXEL_DATA) else {
        return Ok(());
    };
    let valid = if ds.pixel_data().is_some_and(PixelData::is_compressed) {
        elem.vr == Vr::OB
    } else {
        elem.vr == Vr::OW || (elem.vr == Vr::OB && matches!(ds.bits_allocated(), Some(1 | 8)))
    };
    if !valid {
        return Err(invalid(
            tag::PIXEL_DATA,
            "invalid Pixel Data VR for storage layout",
        ));
    }
    Ok(())
}

// PS3.3 C.7.6.3.3. Validate the actual scalar types rather than relying on
// the coercions available to recovery callers through Dataset::get_u16.
fn validate_image_pixel(ds: &Dataset, encapsulated: bool) -> Result<(), DicosError> {
    let us = |key| match ds.get(key) {
        Some(Element {
            vr: Vr::US,
            value: Value::U16(v),
            ..
        }) => Ok(*v),
        Some(Element {
            vr: Vr::US,
            value: Value::U16s(v),
            ..
        }) if v.len() == 1 => Ok(v[0]),
        _ => Err(invalid(key, "expected one US value")),
    };
    for key in [tag::ROWS, tag::COLUMNS, tag::SAMPLES_PER_PIXEL] {
        if us(key)? == 0 {
            return Err(invalid(key, "expected a positive value"));
        }
    }
    let allocated = us(tag::BITS_ALLOCATED)?;
    if allocated != 1 && (allocated == 0 || allocated % 8 != 0) {
        return Err(invalid(
            tag::BITS_ALLOCATED,
            "expected one bit or a positive multiple of eight",
        ));
    }
    if ds.contains(tag::NUMBER_OF_FRAMES) {
        let count = single(ds, tag::NUMBER_OF_FRAMES, Vr::IS)?;
        if count.len() > 12 || !matches!(count.parse::<i32>(), Ok(n) if n > 0) {
            return Err(invalid(
                tag::NUMBER_OF_FRAMES,
                "expected one positive IS value",
            ));
        }
    }
    let photo = single(ds, tag::PHOTOMETRIC_INTERPRETATION, Vr::CS)?;
    if photo.is_empty() || !crate::attributes::valid_text(Vr::CS, photo) {
        return Err(invalid(
            tag::PHOTOMETRIC_INTERPRETATION,
            "expected a nonempty CS value",
        ));
    }
    if !ds.contains(tag::PIXEL_DATA) {
        // Float and double float have their own layout checks in validate_pixel_storage.
        return Ok(());
    }
    let stored = us(tag::BITS_STORED)?;
    if !(1..=allocated).contains(&stored) {
        return Err(invalid(
            tag::BITS_STORED,
            "expected 1 through Bits Allocated",
        ));
    }
    if us(tag::HIGH_BIT)? != stored - 1 {
        return Err(invalid(tag::HIGH_BIT, "expected Bits Stored minus one"));
    }
    if us(tag::PIXEL_REPRESENTATION)? > 1 {
        return Err(invalid(tag::PIXEL_REPRESENTATION, "expected 0 or 1"));
    }
    let samples = us(tag::SAMPLES_PER_PIXEL)?;
    let compressed_color = matches!(
        photo,
        "YBR_PARTIAL_422" | "YBR_PARTIAL_420" | "YBR_ICT" | "YBR_RCT" | "XYB"
    );
    let interleaved = compressed_color || photo == "YBR_FULL_422";
    let expected = match photo {
        "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR" => 1,
        "RGB" | "YBR_FULL" => 3,
        _ if interleaved => 3,
        _ => samples, // Other defined terms may be supplied by the IOD.
    };
    if samples != expected {
        return Err(invalid(
            tag::SAMPLES_PER_PIXEL,
            "inconsistent with Photometric Interpretation",
        ));
    }
    if samples == 1 {
        if ds.contains(tag::PLANAR_CONFIGURATION) {
            return Err(invalid(
                tag::PLANAR_CONFIGURATION,
                "unexpected for single-channel pixels",
            ));
        }
    } else {
        let planar = us(tag::PLANAR_CONFIGURATION)?;
        if planar > 1 || (planar != 0 && interleaved) {
            return Err(invalid(
                tag::PLANAR_CONFIGURATION,
                "invalid color plane layout",
            ));
        }
    }
    // PS3.5 A.4.11 requires native pixel layout inside each uncompressed item.
    if compressed_color
        && (!encapsulated || ds.transfer_syntax().uid() == transfer::ENCAPSULATED_UNCOMPRESSED)
    {
        return Err(invalid(
            tag::PHOTOMETRIC_INTERPRETATION,
            "requires a compressed color encoding",
        ));
    }
    Ok(())
}

// PS3.5 8.2.1–4, 8.2.14–15. Apply the standard pixel tables only to
// checked file I/O. Recovery and frame access also support legacy layouts.
pub(crate) fn validate_checked_frames(ds: &Dataset, encapsulated: bool) -> Result<(), DicosError> {
    use transfer::*;
    validate_file_frames(ds, encapsulated)?;
    let lossy = ds.has_lossy_compression()?;
    if !encapsulated {
        return Ok(());
    }
    let syntax = ds.transfer_syntax();
    let uid = syntax.uid();
    if lossy == Some(false) && (syntax.is_jpeg_dct() || uid == JPEG_XL_JPEG_RECOMPRESSION) {
        return Err(invalid(
            tag::LOSSY_IMAGE_COMPRESSION,
            "00 contradicts lossy JPEG pixels",
        ));
    }
    let photo = single(ds, tag::PHOTOMETRIC_INTERPRETATION, Vr::CS)?;
    let mono = matches!(photo, "MONOCHROME1" | "MONOCHROME2");
    let palette = photo == "PALETTE COLOR";
    let color = matches!(photo, "RGB" | "YBR_FULL");
    let allocated = ds.bits_allocated().unwrap_or_default();
    let stored = ds.get_u16(tag::BITS_STORED).unwrap_or_default();
    let byte_or_word = matches!(allocated, 8 | 16);
    let eight = (allocated, stored) == (8, 8);
    let valid = match uid {
        JPEG_BASELINE => eight && (mono || matches!(photo, "RGB" | "YBR_FULL_422")),
        JPEG_EXTENDED => mono && (eight || (allocated, stored) == (16, 12)),
        JPEG_LOSSLESS | JPEG_LOSSLESS_FIRST_ORDER => byte_or_word && (mono || palette || color),
        RLE_LOSSLESS => (mono && allocated == 1) || (byte_or_word && (mono || palette || color)),
        JPEG_LS_LOSSLESS | JPEG_LS_NEAR_LOSSLESS => {
            byte_or_word && stored >= 2 && (mono || color || (palette && uid == JPEG_LS_LOSSLESS))
        }
        JPEG_2000_LOSSLESS
        | JPEG_2000
        | JPEG_2000_MC_LOSSLESS
        | JPEG_2000_MC
        | HTJ2K_LOSSLESS
        | HTJ2K_LOSSLESS_RPCL
        | HTJ2K => {
            let lossless = !matches!(uid, JPEG_2000 | JPEG_2000_MC | HTJ2K);
            if palette {
                lossless && byte_or_word
            } else if allocated == 1 {
                mono && syntax.is_jpeg_2000()
            } else {
                allocated <= 40
                    && stored <= 38
                    && (mono || color || photo == "YBR_RCT" || (!lossless && photo == "YBR_ICT"))
            }
        }
        JPEG_XL_JPEG_RECOMPRESSION => {
            eight && matches!(photo, "MONOCHROME2" | "YBR_FULL_422" | "XYB" | "RGB")
        }
        JPEG_XL_LOSSLESS | JPEG_XL => {
            allocated <= 24 && (mono || (stored >= 8 && matches!(photo, "RGB" | "XYB" | "YBR_RCT")))
        }
        _ => return Ok(()),
    };
    if !valid {
        return Err(invalid(
            tag::PHOTOMETRIC_INTERPRETATION,
            &format!("{photo} with {stored} bits stored in {allocated} is invalid for {uid}"),
        ));
    }
    if (!mono
        || matches!(
            uid,
            JPEG_BASELINE | JPEG_EXTENDED | JPEG_XL_JPEG_RECOMPRESSION
        ))
        && ds.pixel_representation() != Some(0)
    {
        return Err(invalid(
            tag::PIXEL_REPRESENTATION,
            "codec requires unsigned samples for this image",
        ));
    }
    if uid != RLE_LOSSLESS && ds.get_u16(tag::PLANAR_CONFIGURATION) == Some(1) {
        return Err(invalid(
            tag::PLANAR_CONFIGURATION,
            "codec requires Planar Configuration 0",
        ));
    }
    if syntax.is_jpeg_2000() || syntax.is_htj2k() {
        crate::jpeg2k_header::validate(ds, &syntax, stored, photo)?;
    } else if syntax.is_jpeg_ls() || syntax.is_jpeg_dct() || syntax.is_jpeg_lossless() {
        crate::jpeg_header::validate(ds, uid, stored)?;
    } else if uid == RLE_LOSSLESS {
        crate::rle_header::validate(ds, allocated)?;
    } else if syntax.is_jpeg_xl() {
        crate::jxl_header::validate(ds, uid, stored)?;
    }
    Ok(())
}

pub(crate) fn validate_file_frames(ds: &Dataset, encapsulated: bool) -> Result<(), DicosError> {
    validate_frame_layout(ds, encapsulated)?;
    validate_pixel_vr(ds)
}

pub(crate) fn validate_frame_layout(ds: &Dataset, encapsulated: bool) -> Result<(), DicosError> {
    ds.validate_functional_groups()?;
    if ds.contains(tag::PIXEL_DATA)
        || ds.contains(tag::FLOAT_PIXEL_DATA)
        || ds.contains(tag::DOUBLE_FLOAT_PIXEL_DATA)
    {
        validate_image_pixel(ds, encapsulated)?;
        ds.pixel_padding()?;
    }
    if !ds.contains(tag::PIXEL_DATA) {
        if encapsulated {
            return Err(invalid(
                tag::PIXEL_DATA,
                "encapsulated syntax requires top-level Pixel Data",
            ));
        }
        return Ok(());
    }
    let pixels = ds
        .pixel_data()
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "expected image frames"))?;
    if encapsulated != pixels.is_compressed() {
        return Err(invalid(
            tag::PIXEL_DATA,
            "storage disagrees with transfer syntax",
        ));
    }
    if ds.transfer_syntax().is_jpeg_2000_mc() {
        ds.collection_boundaries()?;
        return Ok(());
    }
    let count = pixels.num_frames();
    if count == 0
        || ds
            .get(tag::NUMBER_OF_FRAMES)
            .is_some_and(|e| e.value.as_u32().map(|n| n as usize) != Some(count))
    {
        return Err(invalid(tag::NUMBER_OF_FRAMES, "invalid frame count"));
    }
    match pixels {
        PixelData::Encapsulated { frames, .. } => {
            if frames.iter().any(Vec::is_empty) {
                return Err(invalid(tag::PIXEL_DATA, "empty encapsulated frame"));
            }
            if ds.transfer_syntax().uid() == transfer::ENCAPSULATED_UNCOMPRESSED {
                let len = raw_length(ds)?
                    .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing frame layout"))?;
                if frames.iter().any(|f| f.len() != len) {
                    return Err(invalid(tag::PIXEL_DATA, "wrong uncompressed frame length"));
                }
            }
        }
        PixelData::Native { frames } => {
            let Some((samples, bits @ (1 | 8 | 16 | 24 | 32 | 40 | 48 | 56 | 64))) =
                frame_layout(ds)?
            else {
                return Err(invalid(
                    tag::PIXEL_DATA,
                    "missing or unsupported native frame layout",
                ));
            };
            if bits <= 8 && frames.iter().flatten().any(|&v| v >= 1 << bits) {
                return Err(invalid(tag::PIXEL_DATA, "sample exceeds native cell width"));
            }
            if matches!(bits, 24 | 40 | 56) {
                validate_packed_words(frames, bits)?;
            }
            let words = samples * u64::from(bits.div_ceil(16));
            if words == 0 || frames.iter().any(|f| f.len() as u64 != words) {
                return Err(invalid(
                    tag::PIXEL_DATA,
                    "native frame length disagrees with image dimensions",
                ));
            }
        }
    }
    Ok(())
}

/// Odd byte widths leave a spare byte in each sample's last in-memory word.
pub(crate) fn validate_packed_words(frames: &[Vec<u16>], bits: u16) -> Result<(), DicosError> {
    let words = usize::from(bits.div_ceil(16));
    if frames.iter().any(|frame| {
        frame.len() % words != 0
            || frame
                .iter()
                .skip(words - 1)
                .step_by(words)
                .any(|&hi| hi > 255)
    }) {
        return Err(DicosError::Validation(format!(
            "invalid native {bits}-bit pixel data"
        )));
    }
    Ok(())
}

/// Expand an exact-length binary frame, ignoring the unused high bits.
pub(crate) fn unpack_bits(bytes: &[u8], count: usize) -> Vec<u16> {
    (0..count)
        .map(|i| u16::from((bytes[i / 8] >> (i % 8)) & 1))
        .collect()
}

pub(crate) fn unpack_words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// Each cell starts on a word boundary in memory, even when packed on disk.
pub(crate) fn unpack_cells(bytes: &[u8], width: usize) -> Vec<u16> {
    if width % 2 == 0 {
        return unpack_words(bytes);
    }
    let mut words = Vec::with_capacity(bytes.len() / width * width.div_ceil(2));
    for cell in bytes.chunks_exact(width) {
        words.extend(
            cell.chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]])),
        );
        words.push(u16::from(cell[width - 1]));
    }
    words
}

pub(crate) fn encode_cells(
    uid: &str,
    width: usize,
    frames: impl Iterator<Item = impl Iterator<Item = u64>>,
) -> Result<PixelData, DicosError> {
    match uid {
        transfer::EXPLICIT_VR_LITTLE_ENDIAN | transfer::DEFLATED_EXPLICIT_VR => {
            Ok(PixelData::native(
                frames
                    .map(|frame| {
                        frame
                            .flat_map(|v| {
                                (0..width.div_ceil(2)).map(move |i| (v >> (16 * i)) as u16)
                            })
                            .collect()
                    })
                    .collect(),
            ))
        }
        transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED => {
            let mut items = Vec::new();
            for frame in frames {
                let bytes: Vec<_> = frame
                    .flat_map(|v| v.to_le_bytes().into_iter().take(width))
                    .collect();
                if uid == transfer::DEFLATED_IMAGE_FRAME {
                    let mut out = Vec::new();
                    encode_bytes(uid, &bytes, &mut out)?;
                    items.push(out);
                } else {
                    items.push(bytes);
                }
            }
            Ok(PixelData::encapsulated(items, vec![]))
        }
        _ => Err(DicosError::UnsupportedTransferSyntax(uid.into())),
    }
}

// PS3.3 C.7.6.3.1.2 stores each horizontal pair as Y1, Y2, Cb, Cr.
pub(crate) fn packed_422_cell(pixel: usize, channel: usize) -> usize {
    4 * (pixel / 2) + if channel == 0 { pixel % 2 } else { 1 + channel }
}

fn invalid_wide() -> DicosError {
    DicosError::Validation("invalid wide integer frame, precision or sample layout".into())
}

impl Dataset {
    /// Store unsigned 64-bit monochrome frames in native, encapsulated
    /// uncompressed, whole-dataset or per-frame DEFLATE storage.
    pub fn set_gray64_frames(
        &mut self,
        frames: &[crate::GrayImage<u64>],
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_gray64_frames_with_precision(frames, 64, uid)
    }

    /// Store 33–64 unsigned bits per sample, allocating whole bytes.
    /// With `jpeg2k`, Part 2 supports reversible 33–38 bit samples.
    /// At 38 bits the lowest centered value (-2^37) exceeds the 37 magnitude planes.
    pub fn set_gray64_frames_with_precision(
        &mut self,
        frames: &[crate::GrayImage<u64>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_wide_gray(frames, bits, false, uid)
    }

    /// Like [Self::set_gray64_frames] for signed samples.
    pub fn set_signed_gray64_frames(
        &mut self,
        frames: &[crate::GrayImage<i64>],
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_signed_gray64_frames_with_precision(frames, 64, uid)
    }

    /// Store 33–64 signed bits per sample, allocating whole bytes.
    /// With `jpeg2k`, Part 2 supports reversible 33–38 bit samples.
    /// At 38 bits the lowest centered value (-2^37) exceeds the 37 magnitude planes.
    pub fn set_signed_gray64_frames_with_precision(
        &mut self,
        frames: &[crate::GrayImage<i64>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_wide_gray(frames, bits, true, uid)
    }

    fn set_wide_gray<T: Copy + Into<i128>>(
        &mut self,
        frames: &[crate::GrayImage<T>],
        bits: u16,
        signed: bool,
        uid: &str,
    ) -> Result<(), DicosError> {
        let first = frames.first().ok_or_else(invalid_wide)?;
        let (w, h) = (first.width(), first.height());
        if !(33..=64).contains(&bits)
            || !(1..=65535).contains(&w)
            || !(1..=65535).contains(&h)
            || frames.len() > u32::MAX as usize
            || first.num_pixels() > 1 << 26
        {
            return Err(invalid_wide());
        }
        let limit = 1i128 << (bits - u16::from(signed));
        let range = if signed { -limit..limit } else { 0..limit };
        if frames.iter().any(|f| {
            (f.width(), f.height()) != (w, h)
                || f.data().iter().any(|&v| !range.contains(&v.into()))
        }) {
            return Err(invalid_wide());
        }
        #[cfg(feature = "jpeg2k")]
        if bits <= 38 && transfer::TransferSyntax::from(uid).is_jpeg_2000_mc() {
            return self.set_component_frames(
                (w, h),
                bits,
                signed,
                uid,
                (frames.len(), 1),
                |i, _| frames[i].data().iter().map(|&v| v.into() as i64).collect(),
            );
        }
        let mask = u64::MAX >> (64 - bits);
        let pd = encode_cells(
            uid,
            usize::from(bits.div_ceil(8)),
            frames
                .iter()
                .map(|f| f.data().iter().map(|&v| v.into() as u64 & mask)),
        )?;
        self.install_gray(w, h, bits, signed, uid, pd);
        Ok(())
    }

    /// Store RGB frames with 64 bits per channel using the same layouts
    /// as [Self::set_gray64_frames].
    pub fn set_rgb64_frames(
        &mut self,
        frames: &[crate::RgbImage64],
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_rgb64_frames_with_precision(frames, 64, uid)
    }

    /// Store 33–64 unsigned bits per RGB channel, allocating whole bytes.
    /// With `jpeg2k`, Part 2 supports reversible 33–38 bit samples.
    /// At 38 bits the lowest centered value (-2^37) exceeds the 37 magnitude planes.
    pub fn set_rgb64_frames_with_precision(
        &mut self,
        frames: &[crate::RgbImage64],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        let (w, h) = crate::color::validate_rgb(frames, bits)?;
        #[cfg(feature = "jpeg2k")]
        if bits <= 38 && transfer::TransferSyntax::from(uid).is_jpeg_2000_mc() {
            return self.set_component_frames(
                (w, h),
                bits,
                false,
                uid,
                (frames.len(), 3),
                |i, c| frames[i].data().iter().map(|p| p[c] as i64).collect(),
            );
        }
        let pd = encode_cells(
            uid,
            usize::from(bits.div_ceil(8)),
            frames.iter().map(|f| f.data().iter().flatten().copied()),
        )?;
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    pub(crate) fn native_wide_frame<const C: usize>(
        &self,
        index: usize,
    ) -> Result<crate::img::Image<[u64; C]>, DicosError> {
        let (samples, bits) = frame_layout(self)?.ok_or_else(invalid_wide)?;
        let stored = self.get_u16(tag::BITS_STORED).ok_or_else(invalid_wide)?;
        let high = self.get_u16(tag::HIGH_BIT).ok_or_else(invalid_wide)?;
        let signed = self.pixel_representation();
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        let planar = self.get_u16(tag::PLANAR_CONFIGURATION);
        let packed = photo == Some("YBR_FULL_422") && planar == Some(0);
        let layout = match C {
            1 => {
                matches!(photo, Some("MONOCHROME1" | "MONOCHROME2"))
                    && matches!(signed, Some(0 | 1))
                    && !self.contains(tag::PLANAR_CONFIGURATION)
            }
            3 => {
                (packed || matches!(photo, Some("RGB" | "YBR_FULL")))
                    && signed == Some(0)
                    && matches!(planar, Some(0 | 1))
            }
            _ => false,
        };
        let pd = self.pixel_data().ok_or_else(invalid_wide)?;
        let ts = self.transfer_syntax();
        if !layout
            || !matches!(bits, 40 | 48 | 56 | 64)
            || high >= bits
            || stored == 0
            || stored > high + 1
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(C as u16)
            || !(1..=1 << 26).contains(&samples)
            || pd.is_compressed() != ts.is_encapsulated()
            || pd.num_frames() != self.number_of_frames() as usize
            || index >= pd.num_frames()
        {
            return Err(invalid_wide());
        }
        let n = samples as usize / if packed { 2 } else { C };
        if n > (1 << 26) / C {
            return Err(invalid_wide());
        }
        let width = usize::from(bits / 8);
        let words = width.div_ceil(2);
        let data = if let Some(raw) = pd.native_frame(index) {
            Cow::Borrowed(raw)
        } else {
            let frame = pd.encapsulated_frame(index).ok_or_else(invalid_wide)?;
            let bytes = decode(ts.uid(), frame, samples as usize * width)?;
            Cow::Owned(unpack_cells(&bytes, width))
        };
        if data.len() != samples as usize * words {
            return Err(invalid_wide());
        }
        let pixels = (0..n)
            .map(|i| {
                std::array::from_fn(|c| {
                    let cell = if packed {
                        packed_422_cell(i, c)
                    } else if planar == Some(1) {
                        c * n + i
                    } else {
                        i * C + c
                    };
                    let start = cell * words;
                    let v = data[start..start + words]
                        .iter()
                        .rev()
                        .fold(0u64, |a, &v| (a << 16) | u64::from(v));
                    let aligned = v << (63 - high);
                    if signed == Some(1) {
                        ((aligned as i64) >> (64 - stored)) as u64
                    } else {
                        aligned >> (64 - stored)
                    }
                })
            })
            .collect();
        crate::img::Image::from_data(
            u32::from(self.columns().unwrap()),
            u32::from(self.rows().unwrap()),
            pixels,
        )
        .ok_or_else(invalid_wide)
    }
}
