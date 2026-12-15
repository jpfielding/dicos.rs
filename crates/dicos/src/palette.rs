//! RGB and alpha lookup tables (PS3.3 C.7.6.3, C.7.9.2, C.7.6.23 and C.11.27).
use crate::{
    color::MAX_RGB_PIXELS, modality::single, tag, Dataset, DicosError, Element, Value, Vr,
};

fn invalid(reason: &str) -> DicosError {
    DicosError::Validation(reason.into())
}

const ALPHA: (tag::Tag, tag::Tag, tag::Tag) = (
    tag::ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR,
    tag::ALPHA_PALETTE_COLOR_LUT_DATA,
    tag::SEGMENTED_ALPHA_PALETTE_COLOR_LUT_DATA,
);

const PALETTE: [(tag::Tag, tag::Tag, tag::Tag); 3] = [
    (
        tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR,
        tag::RED_PALETTE_COLOR_LUT_DATA,
        tag::SEGMENTED_RED_PALETTE_COLOR_LUT_DATA,
    ),
    (
        tag::GREEN_PALETTE_COLOR_LUT_DESCRIPTOR,
        tag::GREEN_PALETTE_COLOR_LUT_DATA,
        tag::SEGMENTED_GREEN_PALETTE_COLOR_LUT_DATA,
    ),
    (
        tag::BLUE_PALETTE_COLOR_LUT_DESCRIPTOR,
        tag::BLUE_PALETTE_COLOR_LUT_DATA,
        tag::SEGMENTED_BLUE_PALETTE_COLOR_LUT_DATA,
    ),
];

/// Direct RGB lookup table for unsigned PALETTE COLOR samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// Index corresponding to the first entry.
    pub first: u16,
    /// Bits per channel in the table (8 or 16), independent of index precision.
    pub bits: u16,
    /// One to 65,536 RGB triplets in increasing index order.
    pub entries: Vec<[u16; 3]>,
}

impl Palette {
    // Only called on a validated, nonempty table returned by Dataset::palette.
    pub(crate) fn lookup(&self, index: u16) -> [u16; 3] {
        self.entries[usize::from(index.saturating_sub(self.first)).min(self.entries.len() - 1)]
    }
}

fn validate_palette_frames(
    frames: &[crate::GrayImage<u16>],
    palette: &Palette,
) -> Result<(), DicosError> {
    palette.validate()?;
    if frames
        .first()
        .is_some_and(|f| f.num_pixels() > MAX_RGB_PIXELS)
    {
        return Err(invalid("palette frame too large"));
    }
    Ok(())
}

impl Dataset {
    /// Read a direct or segmented RGB palette, expanding segments into entries.
    pub fn palette(&self) -> Result<Palette, DicosError> {
        let descriptor = |key| {
            self.get(key)
                .and_then(|e| e.value.as_u16s())
                .and_then(|s| <[u16; 3]>::try_from(s).ok())
                .ok_or_else(|| invalid("missing palette descriptor"))
        };
        let desc = descriptor(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR)?;
        let [length, first, bits] = desc;
        let count = if length == 0 {
            65536
        } else {
            usize::from(length)
        };
        let mut entries = vec![[0; 3]; count];
        for (c, (key, plain, segmented)) in PALETTE.into_iter().enumerate() {
            if descriptor(key)? != desc {
                return Err(invalid("inconsistent palette descriptors"));
            }
            let channel = palette_channel(self, plain, segmented, count, bits)?;
            for (entry, sample) in entries.iter_mut().zip(channel) {
                entry[c] = sample;
            }
        }
        Ok(Palette {
            first,
            bits,
            entries,
        })
    }

    /// Store index frames and a direct lookup table without quantizing or clipping indices.
    /// Use 16-bit palette entries for ordinary image IODs.
    pub fn set_palette_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        bits: u16,
        palette: &Palette,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.store_palette(frames, bits, palette, uid, false)
    }

    /// Store index frames with losslessly segmented RGB lookup tables.
    /// Use this only where the target IOD permits segmented palette data.
    /// The writer selects discrete entries and exact linear runs independently
    /// for each channel. It does not preserve the original segment boundaries.
    pub fn set_segmented_palette_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        bits: u16,
        palette: &Palette,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.store_palette(frames, bits, palette, uid, true)
    }

    /// Store palette indices with JPEG Lossless predictor and restart settings.
    /// A point transform may only discard bits that are already zero.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_palette_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        palette: &Palette,
        opts: &crate::JpegLosslessEncodeOptions,
    ) -> Result<(), DicosError> {
        validate_palette_frames(frames, palette)?;
        self.set_jpeg_lossless_gray_frames(frames, opts)?;
        self.install_palette(palette, false);
        Ok(())
    }

    /// Encode unsigned palette indices with lossless JPEG-LS options.
    /// The direct RGB palette is stored in the dataset, separate from the codestream.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_palette_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        palette: &Palette,
        opts: &crate::JpegLsEncodeOptions,
    ) -> Result<(), DicosError> {
        if !opts.is_lossless() {
            return Err(invalid("palette indices require lossless JPEG-LS"));
        }
        validate_palette_frames(frames, palette)?;
        self.set_jpegls_gray_frames(frames, opts)?;
        self.install_palette(palette, false);
        Ok(())
    }

    /// Encode unsigned palette indices with lossless JPEG 2000 or HTJ2K
    /// options, including shifted grids, tiles and progressive layers.
    /// The palette is stored as a direct DICOM lookup table.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_palette_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        palette: &Palette,
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        if opts.signed || opts.quantization.is_lossy() || !(1..=16).contains(&opts.precision) {
            return Err(invalid(
                "expected lossless unsigned 1–16 bit palette indices",
            ));
        }
        validate_palette_frames(frames, palette)?;
        self.set_jpeg2k_frames(frames, opts)?;
        self.install_palette(palette, false);
        Ok(())
    }

    fn store_palette(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        bits: u16,
        palette: &Palette,
        uid: &str,
        segmented: bool,
    ) -> Result<(), DicosError> {
        validate_palette_frames(frames, palette)?;
        self.set_integer_frames(frames, bits, crate::gray::SampleKind::Palette, uid)?;
        self.install_palette(palette, segmented);
        Ok(())
    }

    fn install_palette(&mut self, palette: &Palette, segmented: bool) {
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "PALETTE COLOR");
        self.store_rgb_palette(palette, segmented);
    }

    pub(crate) fn clear_palette(&mut self) {
        for (descriptor, plain, segmented) in PALETTE.into_iter().chain([ALPHA]) {
            self.remove(descriptor);
            self.remove(plain);
            self.remove(segmented);
        }
        self.remove(tag::PALETTE_COLOR_LUT_UID);
        self.remove(tag::RGB_LUT_TRANSFER_FUNCTION);
        self.remove(tag::ALPHA_LUT_TRANSFER_FUNCTION);
    }

    fn store_rgb_palette(&mut self, palette: &Palette, segmented: bool) {
        for (c, tags) in PALETTE.into_iter().enumerate() {
            self.store_channel(
                tags,
                Vr::US,
                palette.first,
                palette.bits,
                segmented,
                palette.entries.iter().map(|v| v[c]),
            );
        }
    }

    fn store_channel(
        &mut self,
        (descriptor, plain, segments): (tag::Tag, tag::Tag, tag::Tag),
        vr: Vr,
        first: u16,
        bits: u16,
        segmented: bool,
        channel: impl ExactSizeIterator<Item = u16>,
    ) {
        // A zero entry count encodes exactly 65,536 entries.
        self.insert(Element::new(
            descriptor,
            vr,
            Value::U16s(vec![channel.len() as u16, first, bits]),
        ));
        let mut bytes = Vec::with_capacity(channel.len() * usize::from(bits / 8));
        let emit = |word: u16| {
            if bits == 8 {
                bytes.push(word as u8);
            } else {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        };
        if segmented {
            encode_segments(&channel.collect::<Vec<_>>(), bits, emit);
        } else {
            channel.for_each(emit);
        }
        bytes.resize(bytes.len().next_multiple_of(2), 0);
        let data = if segmented { segments } else { plain };
        self.insert(Element::new(data, Vr::OW, Value::Bytes(bytes)));
    }
}

impl Palette {
    fn validate(&self) -> Result<(), DicosError> {
        if !(1..=65536).contains(&self.entries.len())
            || !matches!(self.bits, 8 | 16)
            || (self.bits == 8 && self.entries.iter().flatten().any(|&v| v > 255))
        {
            return Err(invalid("invalid palette size, precision or sample value"));
        }
        Ok(())
    }
}

/// RGB mapping in an enhanced palette or classification component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RgbLut {
    /// Use the input for each of red, green and blue.
    EqualRgb,
    /// A zero-based RGB lookup table.
    Table(Palette),
}

/// Alpha mapping in an enhanced palette or classification component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlphaLut {
    /// The explicit DICOM NONE function (fully opaque).
    Opaque,
    /// Pass through the input value.
    Identity,
    /// Zero-based 8-bit alpha values.
    Table(Vec<u8>),
}

/// Transfer functions in one palette item, independent of the image pixels.
/// An absent alpha function is distinct from an explicit [`AlphaLut::Opaque`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteTransform {
    /// RGB output function.
    pub rgb: RgbLut,
    /// Optional in a single classification component.
    pub alpha: Option<AlphaLut>,
}

/// Enhanced Palette Color LUT Sequence (PS3.3 C.7.6.23). At least one path
/// is required. The paths are identified by Data Path ID, independent of order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnhancedPalettes {
    pub primary: Option<PaletteTransform>,
    pub secondary: Option<PaletteTransform>,
}

impl Dataset {
    /// Read enhanced palette paths. Returns `None` for an absent sequence.
    /// Frame assignments and blending weights are outside this sequence.
    pub fn enhanced_palettes(&self) -> Result<Option<EnhancedPalettes>, DicosError> {
        let Some(items) =
            crate::dimensions::sequence(self, tag::ENHANCED_PALETTE_COLOR_LUT_SEQUENCE)?
        else {
            return Ok(None);
        };
        if !(1..=2).contains(&items.len()) {
            return Err(invalid("expected one or two enhanced palette items"));
        }
        let mut paths = EnhancedPalettes {
            primary: None,
            secondary: None,
        };
        for item in items {
            let target = match single(item, tag::DATA_PATH_ID, Vr::CS)? {
                "PRIMARY" => &mut paths.primary,
                "SECONDARY" => &mut paths.secondary,
                _ => return Err(invalid("unknown palette data path")),
            };
            if target.is_some() {
                return Err(invalid("duplicate palette data path"));
            }
            *target = Some(item.palette_transform()?);
        }
        Ok(Some(paths))
    }

    /// Replace the Enhanced Palette Color LUT Sequence with direct tables.
    /// Leaves pixel data, frame assignments and blending weights unchanged.
    pub fn set_enhanced_palettes(&mut self, paths: &EnhancedPalettes) -> Result<(), DicosError> {
        let mut items = Vec::new();
        for (id, path) in [("PRIMARY", &paths.primary), ("SECONDARY", &paths.secondary)] {
            if let Some(transform) = path {
                let mut item = Dataset::new();
                item.put_string(tag::DATA_PATH_ID, Vr::CS, id);
                item.set_palette_transform(transform)?;
                items.push(item);
            }
        }
        if items.is_empty() {
            return Err(invalid("expected at least one enhanced palette path"));
        }
        self.put_sequence(tag::ENHANCED_PALETTE_COLOR_LUT_SEQUENCE, items);
        Ok(())
    }
}

impl PaletteTransform {
    fn validate(&self, enhanced: bool, segmented: bool) -> Result<(), DicosError> {
        if enhanced && (self.alpha.is_none() || segmented) {
            return Err(invalid(
                "enhanced palette requires an alpha function and direct encoding",
            ));
        }
        if let RgbLut::Table(p) = &self.rgb {
            p.validate()?;
            if p.first != 0 {
                return Err(invalid("RGB transfer table must start at zero"));
            }
        }
        if let Some(AlphaLut::Table(a)) = &self.alpha {
            if !(1..=65536).contains(&a.len()) {
                return Err(invalid("invalid alpha table length"));
            }
            if matches!(&self.rgb, RgbLut::Table(p) if p.entries.len() != a.len()) {
                return Err(invalid("RGB and alpha table lengths disagree"));
            }
        }
        Ok(())
    }
}

impl Dataset {
    /// Read the transfer functions of one Enhanced Palette Color LUT or
    /// Presentation State Classification Component Sequence item.
    /// Does not select a data path or perform blending.
    pub fn palette_transform(&self) -> Result<PaletteTransform, DicosError> {
        let rgb = match single(self, tag::RGB_LUT_TRANSFER_FUNCTION, Vr::CS)? {
            "EQUAL_RGB" => RgbLut::EqualRgb,
            "TABLE" => RgbLut::Table(self.palette()?),
            _ => return Err(invalid("unknown RGB LUT transfer function")),
        };
        let key = tag::ALPHA_LUT_TRANSFER_FUNCTION;
        let alpha = if self.contains(key) {
            Some(match single(self, key, Vr::CS)? {
                "NONE" => AlphaLut::Opaque,
                "IDENTITY" => AlphaLut::Identity,
                "TABLE" => {
                    let (descriptor, plain, segmented) = ALPHA;
                    let Some([length, 0, 8]) = self
                        .get(descriptor)
                        .filter(|e| e.vr == Vr::US)
                        .and_then(|e| e.value.as_u16s())
                    else {
                        return Err(invalid("expected zero-based 8-bit alpha descriptor"));
                    };
                    let count = if *length == 0 {
                        65536
                    } else {
                        usize::from(*length)
                    };
                    let entries = palette_channel(self, plain, segmented, count, 8)?;
                    AlphaLut::Table(entries.into_iter().map(|v| v as u8).collect())
                }
                _ => return Err(invalid("unknown alpha LUT transfer function")),
            })
        } else {
            None
        };
        let rgb_segmented = self.contains(tag::SEGMENTED_RED_PALETTE_COLOR_LUT_DATA);
        for tags in PALETTE {
            self.check_channel(tags, matches!(rgb, RgbLut::Table(_)), rgb_segmented)?;
        }
        self.check_channel(
            ALPHA,
            matches!(alpha, Some(AlphaLut::Table(_))),
            self.contains(ALPHA.2),
        )?;
        let transform = PaletteTransform { rgb, alpha };
        transform.validate(
            self.contains(tag::DATA_PATH_ID),
            rgb_segmented || self.contains(ALPHA.2),
        )?;
        Ok(transform)
    }

    fn check_channel(
        &self,
        (descriptor, direct, segments): (tag::Tag, tag::Tag, tag::Tag),
        table: bool,
        segmented: bool,
    ) -> Result<(), DicosError> {
        if table {
            let (active, other) = if segmented {
                (segments, direct)
            } else {
                (direct, segments)
            };
            if self.get(descriptor).map(|e| e.vr) != Some(Vr::US)
                || self.get(active).map(|e| e.vr) != Some(Vr::OW)
                || self.contains(other)
            {
                return Err(invalid("inconsistent palette descriptor or table encoding"));
            }
        } else if self.contains(descriptor) || self.contains(direct) || self.contains(segments) {
            return Err(invalid("palette data without TABLE function"));
        }
        Ok(())
    }

    /// Replace the item's RGB and alpha transfer functions using direct tables.
    /// Enhanced Palette Color LUT Sequence items require an alpha function.
    pub fn set_palette_transform(
        &mut self,
        transform: &PaletteTransform,
    ) -> Result<(), DicosError> {
        self.store_transform(transform, false)
    }

    /// Like [`Self::set_palette_transform`] using segmented tables for presentation
    /// state classification items (PS3.3 C.11.27.5).
    pub fn set_segmented_palette_transform(
        &mut self,
        transform: &PaletteTransform,
    ) -> Result<(), DicosError> {
        self.store_transform(transform, true)
    }

    fn store_transform(
        &mut self,
        transform: &PaletteTransform,
        segmented: bool,
    ) -> Result<(), DicosError> {
        transform.validate(self.contains(tag::DATA_PATH_ID), segmented)?;
        self.clear_palette();
        let rgb = match &transform.rgb {
            RgbLut::EqualRgb => "EQUAL_RGB",
            RgbLut::Table(palette) => {
                self.store_rgb_palette(palette, segmented);
                "TABLE"
            }
        };
        self.put_string(tag::RGB_LUT_TRANSFER_FUNCTION, Vr::CS, rgb);
        if let Some(alpha) = &transform.alpha {
            let function = match alpha {
                AlphaLut::Opaque => "NONE",
                AlphaLut::Identity => "IDENTITY",
                AlphaLut::Table(entries) => {
                    self.store_channel(
                        ALPHA,
                        Vr::US,
                        0,
                        8,
                        segmented,
                        entries.iter().copied().map(u16::from),
                    );
                    "TABLE"
                }
            };
            self.put_string(tag::ALPHA_LUT_TRANSFER_FUNCTION, Vr::CS, function);
        }
        Ok(())
    }
}

// Use a discrete first entry. A linear run replaces at least five entries
// because splitting a discrete segment costs two additional header values.
// Integer steps keep the result independent of decoder rounding conventions.
fn encode_segments(channel: &[u16], bits: u16, mut emit: impl FnMut(u16)) {
    let limit = if bits == 8 { 255 } else { 65535 };
    fn discrete(values: &[u16], limit: usize, emit: &mut impl FnMut(u16)) {
        for chunk in values.chunks(limit) {
            emit(0);
            emit(chunk.len() as u16);
            for &word in chunk {
                emit(word);
            }
        }
    }
    let mut start = 0;
    let mut i = 1;
    while i < channel.len() {
        let step = i32::from(channel[i]) - i32::from(channel[i - 1]);
        let mut end = i + 1;
        while end < channel.len()
            && end - i < limit
            && i32::from(channel[end]) - i32::from(channel[end - 1]) == step
        {
            end += 1;
        }
        if end - i >= 5 {
            discrete(&channel[start..i], limit, &mut emit);
            emit(1);
            emit((end - i) as u16);
            emit(channel[end - 1]);
            start = end;
        }
        i = end;
    }
    discrete(&channel[start..], limit, &mut emit);
}

fn palette_channel(
    ds: &Dataset,
    plain: tag::Tag,
    segmented: tag::Tag,
    count: usize,
    bits: u16,
) -> Result<Vec<u16>, DicosError> {
    let bytes = |key| ds.get(key).and_then(|e| e.value.as_bytes());
    if let Some(raw) = bytes(plain) {
        return match bits {
            8 if raw.len() == count + count % 2 => {
                Ok(raw[..count].iter().copied().map(u16::from).collect())
            }
            // PS3.3 C.7.6.3.1.5 notes legacy 8-bit LUTs stored in words.
            // Require zero high bytes so a bad descriptor never discards color.
            8 if raw.len() == 2 * count && raw.chunks_exact(2).all(|v| v[1] == 0) => {
                Ok(raw.chunks_exact(2).map(|v| u16::from(v[0])).collect())
            }
            16 if raw.len() == 2 * count => Ok(raw
                .chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]))
                .collect()),
            _ => Err(invalid("invalid palette length or precision")),
        };
    }
    let raw = bytes(segmented).ok_or_else(|| invalid("missing palette data"))?;
    if !matches!(bits, 8 | 16) || raw.len() % 2 != 0 {
        return Err(invalid("invalid segmented palette precision or length"));
    }
    expand_segments(raw, count, usize::from(bits / 8))
}

// PS3.3 C.7.9.2.3 permits forward references but forbids copying indirect
// segments. Index the segment boundaries first, then expand without recursion.
fn expand_segments(raw: &[u8], count: usize, width: usize) -> Result<Vec<u16>, DicosError> {
    let value = |bytes: &[u8]| {
        if width == 1 {
            u16::from(bytes[0])
        } else {
            u16::from_le_bytes([bytes[0], bytes[1]])
        }
    };
    let truncated = || invalid("truncated palette segment");
    let mut segments = Vec::new();
    let mut offset = 0;
    while offset < raw.len() {
        if width == 1 && raw[offset..] == [0] {
            break; // OW padding after an odd number of bytes
        }
        let data = offset + 2 * width;
        let header = raw.get(offset..data).ok_or_else(truncated)?;
        let op = value(header);
        let n = usize::from(value(&header[width..]));
        if n == 0 || n > count || segments.len() == count {
            return Err(invalid("invalid palette segment length"));
        }
        let size = match op {
            0 => width * n,
            1 => width,
            2 => 4,
            _ => return Err(invalid("unknown palette segment opcode")),
        };
        let end = data + size;
        let payload = raw.get(data..end).ok_or_else(truncated)?;
        segments.push((offset, op, n, payload));
        offset = end;
    }

    let mut lut = Vec::with_capacity(count);
    for (i, &(_, op, n, data)) in segments.iter().enumerate() {
        let selected = if op == 2 {
            let target = u32::from_le_bytes(data.try_into().unwrap()) as usize;
            let start = segments
                .binary_search_by_key(&target, |s| s.0)
                .map_err(|_| invalid("invalid indirect palette offset"))?;
            segments.get(start..start + n).ok_or_else(truncated)?
        } else {
            &segments[i..=i]
        };
        for &(_, op, n, data) in selected {
            if n > count - lut.len() {
                return Err(invalid("palette exceeds descriptor length"));
            }
            match op {
                0 => lut.extend(data.chunks_exact(width).map(value)),
                1 => {
                    let start = i64::from(
                        *lut.last()
                            .ok_or_else(|| invalid("linear segment needs a preceding color"))?,
                    );
                    let end = i64::from(value(data));
                    let n = n as i64;
                    for i in 1..=n {
                        // Match pydicom's nearest-even rounding at exact half steps.
                        let sum = start * (n - i) + end * i;
                        let (q, r) = (sum / n, sum % n);
                        let up = 2 * r > n || (2 * r == n && q % 2 == 1);
                        lut.push(q as u16 + u16::from(up));
                    }
                }
                _ => return Err(invalid("nested indirect palette segment")),
            }
        }
    }
    if lut.len() != count {
        return Err(truncated());
    }
    Ok(lut)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_segments_use_byte_offsets_and_validate_padding() {
        // An odd offset to a discrete segment, followed by its indirect copy.
        let raw = [0, 1, 8, 0, 2, 3, 4, 2, 1, 3, 0, 0, 0, 0];
        assert_eq!(expand_segments(&raw, 5, 1).unwrap(), [8, 3, 4, 3, 4]);
        for (i, bad) in [
            (0, 1),
            (1, 0),
            (7, 3),
            (8, 2),
            (9, 4),
            (9, 7),
            (12, 1),
            (13, 1),
        ] {
            let mut broken = raw;
            broken[i] = bad;
            assert!(expand_segments(&broken, 5, 1).is_err(), "{i}");
        }
        for len in 0..raw.len() - 1 {
            assert!(expand_segments(&raw[..len], 5, 1).is_err());
        }
        // Halfway samples round to even in both directions.
        assert_eq!(
            expand_segments(&[0, 1, 0, 1, 4, 2, 1, 4, 0, 0], 9, 1).unwrap(),
            [0, 0, 1, 2, 2, 2, 1, 0, 0]
        );
    }

    #[test]
    fn indirect_palette_offsets_are_bytes_and_must_start_a_segment() {
        let expand = |words: &[u16]| {
            let data: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
            expand_segments(&data, 6, 2)
        };
        let expected = [10, 15, 20, 10, 15, 20];
        assert_eq!(expand(&[0, 1, 10, 1, 2, 20, 2, 2, 0, 0]).unwrap(), expected);
        assert_eq!(expand(&[2, 2, 8, 0, 0, 1, 10, 1, 2, 20]).unwrap(), expected);
        for offset in [0, 1, 2, 4, 7, 15, 65535] {
            assert!(expand(&[2, 2, offset, 0, 0, 1, 10, 1, 2, 20]).is_err());
        }
        assert!(expand(&[2, 2, 8, 0, 0, 1, 10, 2, 1, 8, 0]).is_err());
    }
}

/// Direct 16-bit RGB mapping above a stored-value threshold (PS3.3 C.7.6.19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplementalPalette {
    /// First stored value mapped to color. Lower values remain grayscale.
    pub first: i32,
    /// One to 65,536 RGB triplets, with the final entry repeated above the table.
    pub entries: Vec<[u16; 3]>,
}

impl Dataset {
    fn supplemental_layout(&self) -> Result<bool, DicosError> {
        if single(self, tag::PHOTOMETRIC_INTERPRETATION, Vr::CS)? != "MONOCHROME2"
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(1)
            || self.has_lossy_compression()? == Some(true)
            || self.transfer_syntax().is_jpeg_dct()
            || self.transfer_syntax().uid() == crate::transfer::JPEG_XL_JPEG_RECOMPRESSION
        {
            return Err(invalid(
                "supplemental palettes require lossless MONOCHROME2 pixels",
            ));
        }
        crate::modality::signed_pixels(self)
    }

    /// Read the direct RGB table independently of the presentation selected for a frame.
    pub fn supplemental_palette(&self) -> Result<SupplementalPalette, DicosError> {
        let signed = self.supplemental_layout()?;
        let vr = if signed { Vr::SS } else { Vr::US };
        for (descriptor, data, segmented) in PALETTE {
            if self.get(descriptor).map(|e| e.vr) != Some(vr)
                || self.get(data).map(|e| e.vr) != Some(Vr::OW)
                || self.contains(segmented)
            {
                return Err(invalid("invalid supplemental palette descriptor or data"));
            }
        }
        let palette = self.palette()?;
        if palette.bits != 16 {
            return Err(invalid("expected 16-bit supplemental palette entries"));
        }
        Ok(SupplementalPalette {
            first: if signed {
                i32::from(palette.first as i16)
            } else {
                i32::from(palette.first)
            },
            entries: palette.entries,
        })
    }

    fn frame_color(&self, frame: usize) -> Result<Option<bool>, DicosError> {
        let ct = self.functional_group(frame, tag::CT_IMAGE_FRAME_TYPE_SEQUENCE)?;
        let mr = self.functional_group(frame, tag::MR_IMAGE_FRAME_TYPE_SEQUENCE)?;
        let item = match (ct, mr) {
            (None, None) => return Ok(None),
            (Some([item]), None) | (None, Some([item])) => item,
            _ => return Err(invalid("ambiguous CT/MR frame type")),
        };
        match single(item, tag::PIXEL_PRESENTATION, Vr::CS)? {
            "COLOR" => Ok(Some(true)),
            "MONOCHROME" => Ok(Some(false)),
            _ => Err(invalid("invalid frame pixel presentation")),
        }
    }

    /// Install a supplemental table without changing pixel values. Existing CT/MR
    /// frame type groups select the color frames. Without groups all frames use color.
    pub fn set_supplemental_palette(
        &mut self,
        palette: &SupplementalPalette,
    ) -> Result<(), DicosError> {
        let signed = self.supplemental_layout()?;
        let first = if signed {
            i16::try_from(palette.first).map(|v| v as u16)
        } else {
            u16::try_from(palette.first)
        }
        .map_err(|_| invalid("supplemental palette threshold outside descriptor range"))?;
        if !(1..=65536).contains(&palette.entries.len()) {
            return Err(invalid("invalid supplemental palette length"));
        }
        let mut color = false;
        let mut gray = false;
        let mut absent = false;
        let count = if self.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) {
            self.frame_count_for_groups()?
        } else {
            1
        };
        for i in 0..count {
            match self.frame_color(i)? {
                Some(true) => color = true,
                Some(false) => gray = true,
                None => absent = true,
            }
        }
        if (absent && (color || gray)) || (gray && !color) {
            return Err(invalid("incomplete or monochrome-only frame presentation"));
        }
        self.clear_palette();
        for (c, tags) in PALETTE.into_iter().enumerate() {
            self.store_channel(
                tags,
                if signed { Vr::SS } else { Vr::US },
                first,
                16,
                false,
                palette.entries.iter().map(|p| p[c]),
            );
        }
        self.put_string(
            tag::PIXEL_PRESENTATION,
            Vr::CS,
            if gray { "MIXED" } else { "COLOR" },
        );
        Ok(())
    }

    /// Render 16-bit RGB using the frame's Pixel Presentation (PS3.3 C.8.16.2).
    /// The threshold compares stored values before modality, VOI and presentation
    /// processing. Only the grayscale branch uses these transforms.
    pub fn supplemental_rgb_frame(
        &self,
        frame: usize,
        voi: Option<&crate::VoiTransform>,
    ) -> Result<crate::RgbImage, DicosError> {
        self.supplemental_layout()?;
        let color = match (
            single(self, tag::PIXEL_PRESENTATION, Vr::CS)?,
            self.frame_color(frame)?,
        ) {
            ("COLOR", None | Some(true)) => true,
            ("MONOCHROME", None | Some(false)) => false,
            ("MIXED", Some(color)) => color,
            _ => return Err(invalid("inconsistent pixel presentation")),
        };
        if usize::from(self.rows().unwrap_or(0)) * usize::from(self.columns().unwrap_or(0))
            > MAX_RGB_PIXELS
        {
            return Err(invalid("supplemental palette frame too large"));
        }
        if !color {
            let gray = self.presentation_frame(frame, voi)?;
            let pixels = gray
                .data()
                .iter()
                .map(|&v| [(v * 65535.).round_ties_even() as u16; 3])
                .collect();
            return crate::RgbImage::from_data(gray.width(), gray.height(), pixels)
                .ok_or_else(|| invalid("invalid supplemental frame dimensions"));
        }
        let palette = self.supplemental_palette()?;
        let mut gray = self.map_modality_frame(frame, &crate::ModalityTransform::Identity)?;
        let mut pixels = vec![[0; 3]; gray.num_pixels()];
        // Integer samples are finite. VOI and presentation both preserve NaNs,
        // so mark the color positions in place without a second frame decode.
        let threshold = f64::from(palette.first);
        for (v, pixel) in gray.data_mut().iter_mut().zip(&mut pixels) {
            if *v >= threshold {
                *pixel =
                    palette.entries[((*v - threshold) as usize).min(palette.entries.len() - 1)];
                *v = f64::NAN;
            }
        }
        if gray.data().iter().any(|v| !v.is_nan()) {
            let modality = self.modality_transform(frame)?;
            for v in gray.data_mut().iter_mut().filter(|v| !v.is_nan()) {
                *v = modality.map_sample(*v as i64)?;
            }
            if let Some(voi) = voi {
                voi.apply(gray.data_mut())?;
            } else {
                self.normalize_modality(&modality, gray.data_mut())?;
            }
            self.presentation_transform()?.apply(gray.data_mut())?;
            for (&v, pixel) in gray.data().iter().zip(&mut pixels) {
                if !v.is_nan() {
                    *pixel = [(v * 65535.).round_ties_even() as u16; 3];
                }
            }
        }
        crate::RgbImage::from_data(gray.width(), gray.height(), pixels)
            .ok_or_else(|| invalid("invalid supplemental frame dimensions"))
    }
}
