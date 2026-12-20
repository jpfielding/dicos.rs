use crate::{decode::read_marker, error::CodecError};

/// Visit APP0–APP15 and COM in file order, including between scans and
/// before EOI. The callback receives the code without FF and borrowed
/// payload without the length. A later framing error can follow callbacks.
/// Checks marker framing only, without validating tables or decoding samples.
pub fn visit_markers<'a>(
    frame: &'a [u8],
    visit: impl FnMut(u8, &'a [u8]),
) -> Result<(), CodecError> {
    walk(frame, visit).map(|_| ())
}

/// Append one APP0–APP15 or COM segment after leading metadata without
/// recompressing the image. Use a code without FF and at most 65533 bytes.
#[cfg(feature = "encode")]
pub fn write_marker(frame: &[u8], code: u8, payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let offset = walk(frame, |_, _| {})?;
    let mut out = Vec::with_capacity(frame.len() + payload.len().min(65533) + 4);
    out.extend_from_slice(&frame[..offset]);
    append_marker(&mut out, code, payload)?;
    out.extend_from_slice(&frame[offset..]);
    Ok(out)
}

pub(crate) fn append_marker(out: &mut Vec<u8>, code: u8, payload: &[u8]) -> Result<(), CodecError> {
    if !matches!(code, 0xe0..=0xef | 0xfe) || payload.len() > 65533 {
        return Err(CodecError::InvalidData("invalid APP or COM segment".into()));
    }
    out.extend_from_slice(&[255, code]);
    out.extend_from_slice(&(payload.len() as u16 + 2).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

/// Adobe APP14 metadata. Transform 0 leaves the color model unspecified,
/// 1 indicates YCbCr, and 2 indicates YCCK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdobeHeader {
    pub version: u16,
    pub flags0: u16,
    pub flags1: u16,
    pub transform: u8,
}

impl Default for AdobeHeader {
    fn default() -> Self {
        Self {
            version: 100,
            flags0: 0,
            flags1: 0,
            transform: 0,
        }
    }
}

impl AdobeHeader {
    pub(crate) fn payload(self) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[..5].copy_from_slice(b"Adobe");
        bytes[5..7].copy_from_slice(&self.version.to_be_bytes());
        bytes[7..9].copy_from_slice(&self.flags0.to_be_bytes());
        bytes[9..11].copy_from_slice(&self.flags1.to_be_bytes());
        bytes[11] = self.transform;
        bytes
    }
}

/// Read a single Adobe APP14 through EOI, preserving unknown transform values.
/// Unrelated APP14 segments are ignored.
pub fn read_adobe_header(frame: &[u8]) -> Result<Option<AdobeHeader>, CodecError> {
    let mut header = None;
    let mut invalid = false;
    visit_markers(frame, |code, body| {
        if code == 0xee && body.starts_with(b"Adobe") {
            if header.is_some() || body.len() != 12 {
                invalid = true;
                return;
            }
            header = Some(AdobeHeader {
                version: u16::from_be_bytes([body[5], body[6]]),
                flags0: u16::from_be_bytes([body[7], body[8]]),
                flags1: u16::from_be_bytes([body[9], body[10]]),
                transform: body[11],
            });
        }
    })?;
    if invalid {
        return Err(CodecError::InvalidData(
            "duplicate or malformed Adobe APP14".into(),
        ));
    }
    Ok(header)
}

/// JFIF APP0 metadata. Density units are 0 for aspect ratio, 1 for dots
/// per inch and 2 for dots per centimetre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JfifHeader {
    pub version: (u8, u8),
    pub density_unit: u8,
    pub x_density: u16,
    pub y_density: u16,
}

impl Default for JfifHeader {
    fn default() -> Self {
        Self {
            version: (1, 1),
            density_unit: 0,
            x_density: 1,
            y_density: 1,
        }
    }
}

impl JfifHeader {
    pub(crate) fn payload(self) -> Result<[u8; 14], CodecError> {
        if self.density_unit > 2 || self.x_density == 0 || self.y_density == 0 {
            return Err(CodecError::InvalidData("invalid JFIF density".into()));
        }
        let mut bytes = [0; 14];
        bytes[..5].copy_from_slice(b"JFIF\0");
        bytes[5..8].copy_from_slice(&[self.version.0, self.version.1, self.density_unit]);
        bytes[8..10].copy_from_slice(&self.x_density.to_be_bytes());
        bytes[10..12].copy_from_slice(&self.y_density.to_be_bytes());
        Ok(bytes)
    }
}

// Locate the seven editable fields. Leave thumbnail dimensions and bytes intact.
fn jfif_offset(frame: &[u8]) -> Result<Option<usize>, CodecError> {
    let mut offset = None;
    let mut invalid = false;
    inspect(
        frame,
        |code, body, range| {
            if code == 0xe0 && body.starts_with(b"JFIF\0") {
                invalid |= offset.is_some()
                    || body.len() < 14
                    || body.len() != 14 + 3 * usize::from(body[12]) * usize::from(body[13]);
                offset = Some(range.end - body.len() + 5);
            }
        },
        |_, _| {},
    )?;
    if invalid {
        return Err(CodecError::InvalidData(
            "duplicate or malformed JFIF APP0".into(),
        ));
    }
    Ok(offset)
}

/// Read a single JFIF APP0 without decoding pixels. Returns raw field values,
/// including unrecognized units. Checks marker framing through EOI.
pub fn read_jfif_header(frame: &[u8]) -> Result<Option<JfifHeader>, CodecError> {
    Ok(jfif_offset(frame)?.map(|start| {
        let b = &frame[start..];
        JfifHeader {
            version: (b[0], b[1]),
            density_unit: b[2],
            x_density: u16::from_be_bytes([b[3], b[4]]),
            y_density: u16::from_be_bytes([b[5], b[6]]),
        }
    }))
}

/// Update JFIF metadata or insert a thumbnail-free APP0 immediately after SOI.
/// Choose this only for grayscale or YCbCr data. No color conversion is performed.
#[cfg(feature = "encode")]
pub fn write_jfif_header(frame: &[u8], header: JfifHeader) -> Result<Vec<u8>, CodecError> {
    let payload = header.payload()?;
    if let Some(start) = jfif_offset(frame)? {
        let mut out = frame.to_vec();
        out[start..start + 7].copy_from_slice(&payload[5..12]);
        return Ok(out);
    }
    let mut rest = frame;
    read_marker(&mut rest)?;
    let pos = frame.len() - rest.len();
    let mut out = Vec::with_capacity(frame.len() + 18);
    out.extend_from_slice(&frame[..pos]);
    out.extend_from_slice(&[0xff, 0xe0, 0, 16]);
    out.extend_from_slice(&payload);
    out.extend_from_slice(rest);
    Ok(out)
}

/// Split a lossless JPEG into (standalone tables, abbreviated image).
/// Moves all DHT segments before the first SOS, including their marker fill.
/// Validates the first header and marker framing without decoding samples.
/// Later table replacements, metadata and entropy bytes stay in the image.
pub fn split_jpeg_tables(frame: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CodecError> {
    crate::read_header(frame)?;
    let mut tables = vec![255, 216];
    let mut image = Vec::new();
    let mut cursor = 0;
    inspect(
        frame,
        |_, _, _| {},
        |start, end| {
            image.extend_from_slice(&frame[cursor..start]);
            tables.extend_from_slice(&frame[start..end]);
            cursor = end;
        },
    )?;
    tables.extend_from_slice(&[255, 217]);
    let mut installed = crate::HuffmanTables::default();
    installed.install(&tables)?;
    if installed.dc.iter().all(Option::is_none) {
        return Err(CodecError::InvalidData("missing initial DC tables".into()));
    }
    image.extend_from_slice(&frame[cursor..]);
    Ok((tables, image))
}

pub(crate) fn walk<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8]),
) -> Result<usize, CodecError> {
    inspect(frame, |code, body, _| visit(code, body), |_, _| {})
}

fn inspect<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8], std::ops::Range<usize>),
    mut initial_dht: impl FnMut(usize, usize),
) -> Result<usize, CodecError> {
    let invalid = || CodecError::InvalidData("invalid lossless JPEG marker sequence".into());
    let mut rest = frame;
    if read_marker(&mut rest)? != 0xffd8 {
        return Err(invalid());
    }
    let mut insertion = None;
    let mut sof = false;
    let mut entropy = false;
    let mut scanned = false;
    loop {
        if entropy {
            let pos = rest.iter().position(|&v| v == 255).ok_or_else(invalid)?;
            rest = &rest[pos..];
        }
        let start = frame.len() - rest.len();
        let code = read_marker(&mut rest)? as u8;
        match code {
            0 | 0xd0..=0xd7 if entropy => continue,
            0xd9 if scanned && matches!(rest, [] | [0]) => return insertion.ok_or_else(invalid),
            0xe0..=0xef | 0xfe => (),
            0xc3 | 0xc4 | 0xda..=0xdd => {
                insertion.get_or_insert(start);
            }
            _ => return Err(invalid()),
        }
        let &[hi, lo, ..] = rest else {
            return Err(invalid());
        };
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        let body = rest.get(2..len).ok_or_else(invalid)?;
        rest = &rest[len..];
        match code {
            0xc3 if sof || body.len() < 9 => return Err(invalid()),
            0xc3 => sof = true,
            0xc4 if !scanned => initial_dht(start, frame.len() - rest.len()),
            0xda if !sof || body.len() < 6 => return Err(invalid()),
            0xda => scanned = true,
            0xdc if !entropy || body.len() != 2 => return Err(invalid()),
            0xe0..=0xef | 0xfe => visit(code, body, start..frame.len() - rest.len()),
            _ => (),
        }
        entropy = code == 0xda;
    }
}

pub(crate) const ICC: &[u8] = b"ICC_PROFILE\0";
const CHUNK: usize = 65533 - ICC.len() - 2;

/// Read opaque ICC APP2 chunks in sequence order, borrowing single-chunk profiles.
/// Reject duplicate, missing, inconsistent or empty chunks.
pub fn read_icc_profile(frame: &[u8]) -> Result<Option<std::borrow::Cow<'_, [u8]>>, CodecError> {
    use std::borrow::Cow;
    let mut parts = Vec::new();
    let mut invalid = false;
    visit_markers(frame, |code, body| {
        if code != 0xe2 || !body.starts_with(ICC) {
            return;
        }
        let &[index, count, ref bytes @ ..] = &body[ICC.len()..] else {
            invalid = true;
            return;
        };
        if parts.is_empty() {
            parts.resize(count as usize, &[][..]);
        }
        if index == 0 || index > count || count as usize != parts.len() || bytes.is_empty() {
            invalid = true;
            return;
        }
        let slot = &mut parts[index as usize - 1];
        invalid |= !slot.is_empty();
        *slot = bytes;
    })?;
    if invalid || parts.iter().any(|p| p.is_empty()) {
        return Err(CodecError::InvalidData("invalid JPEG ICC chunks".into()));
    }
    Ok(match parts.as_slice() {
        [] => None,
        [only] => Some(Cow::Borrowed(*only)),
        _ => Some(Cow::Owned(parts.concat())),
    })
}

/// Add a nonempty ICC profile in up to 255 APP2 chunks. Reject existing profiles.
#[cfg(feature = "encode")]
pub fn write_icc_profile(frame: &[u8], profile: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut existing = false;
    let at = walk(frame, |code, body| {
        existing |= code == 0xe2 && body.starts_with(ICC)
    })?;
    if existing {
        return Err(CodecError::InvalidData(
            "JPEG already contains an ICC profile".into(),
        ));
    }
    let count = icc_chunk_count(profile)?;
    let mut out = Vec::with_capacity(frame.len() + profile.len() + 18 * count);
    out.extend_from_slice(&frame[..at]);
    append_icc(&mut out, profile)?;
    out.extend_from_slice(&frame[at..]);
    Ok(out)
}

fn icc_chunk_count(profile: &[u8]) -> Result<usize, CodecError> {
    let count = profile.len().div_ceil(CHUNK);
    if !(1..=255).contains(&count) {
        return Err(CodecError::InvalidData(
            "invalid JPEG ICC profile length".into(),
        ));
    }
    Ok(count)
}

pub(crate) fn append_icc(out: &mut Vec<u8>, profile: &[u8]) -> Result<(), CodecError> {
    let count = icc_chunk_count(profile)?;
    for (i, part) in profile.chunks(CHUNK).enumerate() {
        out.extend([255, 226]);
        out.extend(((part.len() + ICC.len() + 4) as u16).to_be_bytes());
        out.extend_from_slice(ICC);
        out.extend([(i + 1) as u8, count as u8]);
        out.extend_from_slice(part);
    }
    Ok(())
}

/// Remove all ICC chunks and optionally install a replacement, preserving
/// other metadata and entropy data. This does not convert pixel values.
#[cfg(feature = "encode")]
pub fn replace_icc_profile(frame: &[u8], profile: Option<&[u8]>) -> Result<Vec<u8>, CodecError> {
    let mut clean = Vec::new();
    let mut from = 0;
    inspect(
        frame,
        |code, body, range| {
            if code == 0xe2 && body.starts_with(ICC) {
                clean.extend_from_slice(&frame[from..range.start]);
                from = range.end;
            }
        },
        |_, _| {},
    )?;
    clean.extend_from_slice(&frame[from..]);
    match profile {
        Some(bytes) => write_icc_profile(&clean, bytes),
        None => Ok(clean),
    }
}

#[test]
fn invalid_metadata_leaves_prefix_unchanged() {
    let mut out = vec![0xff, 0xd8];
    assert!(append_marker(&mut out, 0xda, &[]).is_err());
    assert!(append_marker(&mut out, 0xfe, &vec![0; 65534]).is_err());
    assert!(append_icc(&mut out, &[]).is_err());
    assert!(append_icc(&mut out, &vec![0; 255 * CHUNK + 1]).is_err());
    assert_eq!(out, [0xff, 0xd8]);
}
