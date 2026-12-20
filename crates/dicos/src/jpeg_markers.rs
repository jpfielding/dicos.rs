//! Read and write metadata in classic JPEG frames without decoding pixels.
//! Marker framing follows libjpeg-turbo's jcmarker.c and jcicc.c.
mod arithmetic;
mod density;
mod huffman;
mod quantization;
mod scans;
pub use crate::jpeg_header::read_icc_profile;
use crate::{
    jpeg_header::{marker, next, skip_fill, Segment},
    CodecError,
};
pub use arithmetic::{
    read_arithmetic_tables, visit_arithmetic_tables, ArithmeticTable, ArithmeticTables,
};
pub use density::{read_jfif_density, write_jfif_density, DensityUnit, JfifDensity};
pub use huffman::{read_huffman_tables, visit_huffman_tables, HuffmanTable, HuffmanTables};
pub use quantization::{read_quantization_tables, visit_quantization_tables, QuantizationTable};
pub use scans::{visit_scans, Scan, ScanComponent};

const MAX_BODY: usize = 65533;
const ICC: &[u8] = b"ICC_PROFILE\0";
const CHUNK: usize = MAX_BODY - ICC.len() - 2;

fn invalid(message: &str) -> CodecError {
    CodecError::InvalidData(message.into())
}

/// Component parameters in frame or hierarchy declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Component {
    pub id: u8,
    pub horizontal_sampling: u8,
    pub vertical_sampling: u8,
    pub quantization_table: u8,
}

/// Image geometry declared by the first SOF or DHP marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Marker code without its FF prefix. DHP (0xDE) describes the final grid.
    pub marker: u8,
    pub width: u16,
    /// A zero height awaits definition in the subsequent image data.
    pub height: u16,
    pub precision: u8,
    pub components: Vec<Component>,
}

/// Inspect a classic JPEG prefix through its first frame declaration.
/// Scan headers, entropy data and EOI are not required. This reports the
/// declared geometry without validating process-specific coding parameters.
pub fn read_header(frame: &[u8]) -> Result<Header, CodecError> {
    let malformed = || invalid("invalid classic JPEG header");
    let mut rest = skip_fill(frame)
        .strip_prefix(&[255, 216])
        .ok_or_else(malformed)?;
    loop {
        let (code, body) = marker(&mut rest).ok_or_else(malformed)?;
        match code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xde => (),
            0xc4 | 0xcc | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => continue,
            _ => return Err(malformed()),
        }
        let &[precision, yh, yl, xh, xl, count, ref entries @ ..] = body else {
            return Err(malformed());
        };
        let width = u16::from_be_bytes([xh, xl]);
        if width == 0 || count == 0 || entries.len() != usize::from(count) * 3 {
            return Err(malformed());
        }
        let mut components = Vec::with_capacity(usize::from(count));
        let mut seen = [false; 256];
        for entry in entries.chunks_exact(3) {
            let id = entry[0];
            let horizontal_sampling = entry[1] >> 4;
            let vertical_sampling = entry[1] & 15;
            if std::mem::replace(&mut seen[usize::from(id)], true)
                || !(1..=4).contains(&horizontal_sampling)
                || !(1..=4).contains(&vertical_sampling)
            {
                return Err(malformed());
            }
            components.push(Component {
                id,
                horizontal_sampling,
                vertical_sampling,
                quantization_table: entry[2],
            });
        }
        return Ok(Header {
            marker: code,
            width,
            height: u16::from_be_bytes([yh, yl]),
            precision,
            components,
        });
    }
}

// Keep JFIF/Adobe and previous metadata in order. Check framing through EOI,
// including later scans, without interpreting coding tables or entropy data.
fn walk<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(Segment<'a>) -> Result<(), CodecError>,
) -> Result<usize, CodecError> {
    walk_ranges(frame, |seg, _| visit(seg))
}

fn walk_ranges<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(Segment<'a>, std::ops::Range<usize>) -> Result<(), CodecError>,
) -> Result<usize, CodecError> {
    let malformed = || invalid("invalid classic JPEG frame");
    let mut rest = skip_fill(frame)
        .strip_prefix(&[255, 216])
        .ok_or_else(malformed)?;
    let mut offset = None;
    let mut sof = false;
    let mut scan = false;
    loop {
        let start = frame.len() - rest.len();
        let seg = next(&mut rest, false).ok_or_else(malformed)?;
        match seg.code {
            0xe0..=0xef | 0xfe => {
                visit(seg, start..frame.len() - rest.len())?;
                continue;
            }
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf if seg.body.len() >= 9 => {
                sof = true
            }
            0xda if sof && seg.body.len() >= 6 => scan = true,
            0xd9 if scan && matches!(rest, [] | [0]) => return offset.ok_or_else(malformed),
            0xc4 | 0xcc | 0xdb..=0xdf => (),
            _ => return Err(malformed()),
        }
        visit(seg, start..frame.len() - rest.len())?;
        offset.get_or_insert(start);
    }
}

/// Visit APP0–APP15 and COM markers in file order, including between scans.
/// The callback receives the marker code and a borrowed payload without the
/// length field. Earlier callbacks can run before a later framing error.
/// Coding tables and entropy data are not decoded.
pub fn visit_markers<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8]),
) -> Result<(), CodecError> {
    walk(frame, |seg| {
        if matches!(seg.code, 0xe0..=0xef | 0xfe) {
            visit(seg.code, seg.body);
        }
        Ok(())
    })?;
    Ok(())
}

fn header(out: &mut Vec<u8>, code: u8, size: usize) {
    out.extend([255, code]);
    out.extend(((size + 2) as u16).to_be_bytes());
}

/// Ordered APP and comment segments to emit when encoding JPEG frames.
/// Adding metadata never converts samples or changes the encoder's color model.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Metadata {
    segments: Vec<(u8, Vec<u8>)>,
    has_icc: bool,
    density: Option<JfifDensity>,
}

impl Metadata {
    /// Start with no additional markers.
    pub const fn new() -> Self {
        Self {
            segments: Vec::new(),
            has_icc: false,
            density: None,
        }
    }

    /// Request a JFIF density for grayscale or YCbCr encoding.
    /// The encoder writes this in its leading APP0 rather than queuing a segment.
    pub fn set_density(&mut self, density: JfifDensity) -> Result<(), CodecError> {
        density.validate()?;
        self.density = Some(density);
        Ok(())
    }

    /// The requested JFIF density, if set.
    pub fn density(&self) -> Option<JfifDensity> {
        self.density
    }

    #[cfg(feature = "jpeg-extended")]
    pub(crate) fn jfif_header(&self) -> [u8; 14] {
        let mut body = *b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0";
        if let Some(d) = self.density {
            d.write_fields(&mut body[7..12]);
        }
        body
    }

    /// Add a COM (0xfe) or APP0–APP15 (0xe0–0xef) payload of up to 65,533 bytes.
    /// JFIF and Adobe signatures are reserved. Use [Self::add_icc_profile] for ICC.
    pub fn add_marker(&mut self, code: u8, payload: &[u8]) -> Result<(), CodecError> {
        validate_marker(code, payload)?;
        if (code == 0xe0 && payload.starts_with(b"JFIF\0"))
            || (code == 0xee && payload.starts_with(b"Adobe"))
        {
            return Err(invalid("reserved JPEG color metadata"));
        }
        self.segments.push((code, payload.to_vec()));
        Ok(())
    }

    /// Add one nonempty ICC profile as up to 255 numbered APP2 segments.
    pub fn add_icc_profile(&mut self, profile: &[u8]) -> Result<(), CodecError> {
        if self.has_icc {
            return Err(invalid("JPEG already contains an ICC profile"));
        }
        validate_icc(profile)?;
        let count = profile.len().div_ceil(CHUNK);
        for (index, part) in profile.chunks(CHUNK).enumerate() {
            let mut body = Vec::with_capacity(ICC.len() + 2 + part.len());
            append_icc_body(&mut body, index, count, part);
            self.segments.push((0xe2, body));
        }
        self.has_icc = true;
        Ok(())
    }

    /// Remove all additional markers, the ICC profile and the density request.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.has_icc = false;
        self.density = None;
    }

    /// Iterate over queued marker codes and payloads in emission order.
    pub fn segments(&self) -> impl Iterator<Item = (u8, &[u8])> {
        self.segments
            .iter()
            .map(|(code, body)| (*code, body.as_slice()))
    }
}

fn validate_marker(code: u8, payload: &[u8]) -> Result<(), CodecError> {
    if !matches!(code, 0xe0..=0xef | 0xfe) || payload.len() > MAX_BODY {
        return Err(invalid("invalid JPEG metadata marker or length"));
    }
    if code == 0xe2 && payload.starts_with(ICC) {
        return Err(invalid("reserved JPEG ICC metadata"));
    }
    Ok(())
}

fn validate_icc(profile: &[u8]) -> Result<(), CodecError> {
    if profile.is_empty() || profile.len() > 255 * CHUNK {
        return Err(invalid("invalid JPEG ICC profile length"));
    }
    Ok(())
}

fn append_icc_body(out: &mut Vec<u8>, index: usize, count: usize, part: &[u8]) {
    out.extend_from_slice(ICC);
    out.extend([(index + 1) as u8, count as u8]);
    out.extend_from_slice(part);
}

/// Append a COM (0xfe) or APP0–APP15 (0xe0–0xef) segment to the leading
/// metadata. The payload excludes marker and length and may contain up to
/// 65,533 bytes. Use [`write_icc_profile`] for ICC APP2 segments.
pub fn write_marker(frame: &[u8], code: u8, payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    validate_marker(code, payload)?;
    let at = walk(frame, |_| Ok(()))?;
    let mut out = Vec::with_capacity(frame.len() + 4 + payload.len());
    out.extend_from_slice(&frame[..at]);
    header(&mut out, code, payload.len());
    out.extend_from_slice(payload);
    out.extend_from_slice(&frame[at..]);
    Ok(out)
}

/// Embed opaque ICC bytes in one to 255 numbered APP2 segments. Rejects
/// empty profiles, profiles over 16,707,345 bytes and existing ICC segments.
pub fn write_icc_profile(frame: &[u8], profile: &[u8]) -> Result<Vec<u8>, CodecError> {
    edit_icc(frame, Some(profile), false)
}

/// Replace all ICC APP2 segments, including those between scans, or remove
/// them with `None`. A new profile is inserted even if none was present.
/// Existing chunks need only be correctly framed, so an incomplete profile
/// can be repaired. No color conversion or entropy coding is performed.
pub fn replace_icc_profile(frame: &[u8], profile: Option<&[u8]>) -> Result<Vec<u8>, CodecError> {
    edit_icc(frame, profile, true)
}

fn edit_icc(frame: &[u8], profile: Option<&[u8]>, replace: bool) -> Result<Vec<u8>, CodecError> {
    if let Some(bytes) = profile {
        validate_icc(bytes)?;
    }
    let mut out = Vec::new();
    let mut from = 0;
    let mut pending = profile;
    walk_ranges(frame, |seg, range| {
        if seg.code == 0xe2 && seg.body.starts_with(ICC) {
            if !replace {
                return Err(invalid("JPEG already contains an ICC profile"));
            }
            out.extend_from_slice(&frame[from..range.start]);
            from = range.end;
        } else if !matches!(seg.code, 0xe0..=0xef | 0xfe) {
            if let Some(bytes) = pending.take() {
                out.extend_from_slice(&frame[from..range.start]);
                from = range.start;
                let count = bytes.len().div_ceil(CHUNK);
                for (index, part) in bytes.chunks(CHUNK).enumerate() {
                    header(&mut out, 0xe2, ICC.len() + 2 + part.len());
                    append_icc_body(&mut out, index, count, part);
                }
            }
        }
        Ok(())
    })?;
    out.extend_from_slice(&frame[from..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tag, transfer, Dataset, Element, PixelData, Value, Vr};

    const FRAME: &[u8] = &[
        255, 216, 255, 224, 0, 3, 42, 255, 192, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0, 255, 218, 0, 8,
        1, 1, 0, 0, 63, 0, 255, 0, 255, 208, 3, 255, 217,
    ];

    #[test]
    fn ordered_encoder_metadata() {
        const EMPTY: Metadata = Metadata::new();
        let mut metadata = EMPTY;
        for (code, payload) in [
            (0xe0, &b"JFIF\0"[..]),
            (0xee, b"Adobe"),
            (0xe2, ICC),
            (0xda, b""),
        ] {
            assert!(metadata.add_marker(code, payload).is_err());
        }
        assert!(metadata.add_icc_profile(&[]).is_err());
        assert_eq!(metadata, Metadata::default());
        metadata.add_marker(0xfe, b"first").unwrap();
        let profile = vec![7; CHUNK + 1];
        metadata.add_icc_profile(&profile).unwrap();
        assert!(metadata.add_icc_profile(&profile).is_err());
        let mut bytes = Vec::new();
        for (code, payload) in metadata.segments() {
            header(&mut bytes, code, payload.len());
            bytes.extend_from_slice(payload);
        }
        let frame = write_marker(FRAME, 0xfe, b"first").unwrap();
        let frame = write_icc_profile(&frame, &profile).unwrap();
        assert_eq!(bytes, frame[7..7 + bytes.len()]);
        metadata.clear();
        assert_eq!(metadata, EMPTY);
        metadata.add_icc_profile(&profile).unwrap();
    }

    #[test]
    fn prefix_geometry_and_deferred_height() {
        for n in 0..20 {
            assert!(read_header(&FRAME[..n]).is_err());
        }
        let h = read_header(&FRAME[..20]).unwrap();
        assert_eq!((h.marker, h.precision, h.width, h.height), (0xc0, 8, 1, 1));
        assert_eq!(h.components[0].id, 1);
        let mut hierarchy = vec![
            255, 216, 255, 222, 0, 14, 12, 0, 0, 1, 2, 2, 1, 0x21, 0, 2, 0x11, 0,
        ];
        let h = read_header(&hierarchy).unwrap();
        assert_eq!((h.marker, h.width, h.height), (0xde, 258, 0));
        assert_eq!(h.components[0].horizontal_sampling, 2);
        hierarchy[15] = 1;
        assert!(read_header(&hierarchy).is_err());
    }

    #[test]
    fn ordered_binary_metadata() {
        let frame = write_marker(FRAME, 254, &[255, 0]).unwrap();
        let frame = write_marker(&frame, 239, &[]).unwrap();
        assert_eq!(&frame[..7], &FRAME[..7]);
        assert_eq!(&frame[7..17], &[255, 254, 0, 4, 255, 0, 255, 239, 0, 2]);
        assert_eq!(&frame[17..], &FRAME[7..]);
        assert_eq!(
            &write_marker(FRAME, 224, &vec![0; MAX_BODY]).unwrap()[9..11],
            &[255, 255]
        );
    }

    #[test]
    fn metadata_between_scans_borrows_payloads() {
        let mut frame = FRAME[..FRAME.len() - 2].to_vec();
        frame.extend([255, 254, 0, 4, 255, 217, 255, 239, 0, 2]);
        frame.extend_from_slice(&FRAME[20..]);
        let mut markers = Vec::new();
        visit_markers(&frame, |code, body| markers.push((code, body))).unwrap();
        assert_eq!(markers, [(224, &[42][..]), (254, &[255, 217]), (239, &[])]);
        assert_eq!(markers[0].1.as_ptr(), frame[6..].as_ptr());
        assert!(read_icc_profile(&frame).unwrap().is_none());
        frame.pop();
        assert!(visit_markers(&frame, |_, _| {}).is_err());
    }

    #[test]
    fn replace_inter_scan_icc_preserves_other_segments_and_entropy() {
        let mut frame = write_marker(FRAME, 0xe2, b"MPF\0other").unwrap();
        let split = frame.len() - 2;
        let sos = frame.windows(2).position(|w| w == [255, 218]).unwrap();
        frame.truncate(split);
        frame.extend_from_within(sos..);
        frame.extend([255, 217, 0]);
        let mut broken = frame.clone();
        let mut chunk = vec![255, 255, 226, 0, 17];
        chunk.extend(b"ICC_PROFILE\0\x02\x03x");
        broken.splice(split..split, chunk);
        assert!(read_icc_profile(&broken).is_err());
        assert_eq!(replace_icc_profile(&broken, None).unwrap(), frame);
        let profile = vec![0x3f; CHUNK + 1];
        let repaired = replace_icc_profile(&broken, Some(&profile)).unwrap();
        assert_eq!(
            read_icc_profile(&repaired).unwrap().unwrap().as_ref(),
            profile
        );
        assert_eq!(replace_icc_profile(&repaired, None).unwrap(), frame);
        assert!(replace_icc_profile(&broken, Some(&[])).is_err());
        assert!(replace_icc_profile(&broken[..broken.len() - 3], None).is_err());
    }

    #[test]
    fn icc_chunk_order_and_validation() {
        let frame = |parts: &[&[u8]]| {
            let mut out = FRAME[..7].to_vec();
            for part in parts {
                header(&mut out, 0xe2, ICC.len() + part.len());
                out.extend_from_slice(ICC);
                out.extend_from_slice(part);
            }
            out.extend_from_slice(&FRAME[7..]);
            out
        };
        let reordered = frame(&[&[2, 2, 42], &[1, 2, 255, 217]]);
        assert_eq!(
            read_icc_profile(&reordered).unwrap().unwrap().as_ref(),
            [255, 217, 42]
        );
        for bad in [
            frame(&[&[1]]),
            frame(&[&[1, 1]]),
            frame(&[&[0, 1, 9]]),
            frame(&[&[2, 1, 9]]),
            frame(&[&[1, 2, 9]]),
            frame(&[&[1, 2, 9], &[1, 2, 8]]),
            frame(&[&[1, 2, 9], &[2, 3, 8]]),
        ] {
            assert!(read_icc_profile(&bad).is_err());
        }
    }

    #[test]
    fn reader_round_trip() {
        for (uid, sof, size) in [
            (transfer::JPEG_BASELINE, 192, CHUNK),
            (transfer::JPEG_LOSSLESS, 195, CHUNK + 1),
        ] {
            let mut frame = FRAME.to_vec();
            frame[8] = sof;
            if sof == 195 {
                frame[27..30].copy_from_slice(&[1, 0, 0]);
            }
            let mut profile = vec![42; size];
            profile[size - 1] = 7;
            let encoded = write_icc_profile(&frame, &profile).unwrap();
            let read = read_icc_profile(&encoded).unwrap().unwrap();
            assert_eq!(read.as_ref(), profile);
            assert_eq!(matches!(read, std::borrow::Cow::Borrowed(_)), size == CHUNK);
            assert_eq!(&encoded[7..11], &[255, 226, 255, 255]);
            assert!(write_icc_profile(&encoded, &profile).is_err());
            let mut ds = Dataset::default();
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(PixelData::encapsulated(vec![encoded], vec![])),
            ));
            assert_eq!(ds.jpeg_icc_profile(0).unwrap().unwrap().as_ref(), profile);
        }
    }

    #[test]
    fn rejects_invalid_input() {
        for end in 0..FRAME.len() {
            assert!(write_marker(&FRAME[..end], 254, &[]).is_err());
        }
        assert!(write_marker(FRAME, 218, &[]).is_err());
        assert!(write_marker(FRAME, 226, ICC).is_err());
        assert!(write_marker(FRAME, 254, &vec![0; MAX_BODY + 1]).is_err());
        assert!(write_icc_profile(FRAME, &[]).is_err());
        assert!(write_icc_profile(FRAME, &vec![0; 255 * CHUNK + 1]).is_err());
    }
}
