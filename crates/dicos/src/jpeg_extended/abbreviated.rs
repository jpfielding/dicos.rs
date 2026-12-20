use super::{backend, hierarchy::dct::validate_dqt, CodecError};
use crate::jpeg_header::{marker, next, skip_fill};

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid abbreviated JPEG or table stream".into())
}

fn after_soi(data: &[u8]) -> Result<&[u8], CodecError> {
    skip_fill(data)
        .strip_prefix(&[255, 216])
        .ok_or_else(invalid)
}

// The backend accepts complete images and partial headers as table sources.
// Require a standalone, nonempty stream with no frame or trailing bytes.
fn visit_tables(tables: &[u8], mut visit: impl FnMut(&[u8])) -> Result<(), CodecError> {
    let mut rest = after_soi(tables)?;
    let mut has_table = false;
    loop {
        let segment = rest;
        let (code, body) = marker(&mut rest).ok_or_else(invalid)?;
        match (code, body) {
            (0xd9, _) if has_table && rest.is_empty() => {
                oxiarc_jpeg::TableSet::parse(tables).map_err(backend("JPEG tables"))?;
                return Ok(());
            }
            (0xdb, body) => validate_dqt(body)?,
            (0xc4 | 0xcc, body) if !body.is_empty() => (),
            (0xdd, [_, _]) => (),
            (0xe0..=0xef | 0xfe, _) => continue,
            _ => return Err(invalid()),
        }
        has_table |= code != 0xdd;
        visit(&segment[..segment.len() - rest.len()]);
    }
}

// Locate the end of leading metadata and visit only pre-scan definitions.
// Keep entropy data, marker fill and all later scan-local tables verbatim.
fn inspect(frame: &[u8], mut table: impl FnMut(usize, usize)) -> Result<usize, CodecError> {
    let header = crate::jpeg_markers::read_header(frame)?;
    if !matches!(header.marker, 0xc0..=0xc2 | 0xc9 | 0xca) {
        return Err(invalid());
    }
    let mut rest = after_soi(frame)?;
    let mut insertion = None;
    let mut sof = false;
    let mut scan = false;
    loop {
        let start = frame.len() - rest.len();
        let seg = next(&mut rest, false).ok_or_else(invalid)?;
        match seg.code {
            0xe0..=0xef | 0xfe => continue,
            0xc0..=0xc2 | 0xc9 | 0xca if !sof => sof = true,
            0xda if sof
                && matches!(seg.body.first(), Some(1..=4))
                && seg.body.len() == 4 + 2 * usize::from(seg.body[0]) =>
            {
                scan = true
            }
            0xc4 | 0xcc | 0xdb => {
                if !scan {
                    let end = frame.len() - rest.len();
                    table(end - seg.body.len() - 4, end);
                }
            }
            0xdd if seg.body.len() == 2 => (),
            0xdc if scan && seg.body.len() == 2 => (),
            0xd9 if scan && matches!(rest, [] | [0]) => return insertion.ok_or_else(invalid),
            _ => return Err(invalid()),
        }
        insertion.get_or_insert(start);
    }
}

/// Split a nonhierarchical DCT JPEG into (tables, abbreviated image).
/// Extract DQT, DHT and DAC segments preceding the first scan. Restart
/// intervals, metadata and later table changes stay with the image.
/// Checks marker framing and extracted tables without decoding pixels.
pub fn split_jpeg_tables(frame: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CodecError> {
    let mut tables = vec![255, 216];
    let mut image = Vec::new();
    let mut cursor = 0;
    inspect(frame, |start, end| {
        image.extend_from_slice(&frame[cursor..start]);
        tables.extend_from_slice(&frame[start..end]);
        cursor = end;
    })?;
    tables.extend_from_slice(&[255, 217]);
    visit_tables(&tables, |_| {})?;
    image.extend_from_slice(&frame[cursor..]);
    Ok((tables, image))
}

/// Insert a standalone SOI…EOI table stream after leading APP and COM
/// markers. Copies DQT, DHT, DAC and optional DRI, ignoring APP and COM
/// from the table stream. Image-local definitions
/// take precedence. Table coverage and entropy data are checked at decode.
pub fn join_jpeg_tables(tables: &[u8], image: &[u8]) -> Result<Vec<u8>, CodecError> {
    let offset = inspect(image, |_, _| {})?;
    let mut joined = Vec::with_capacity(image.len());
    joined.extend_from_slice(&image[..offset]);
    visit_tables(tables, |segment| joined.extend_from_slice(segment))?;
    joined.extend_from_slice(&image[offset..]);
    Ok(joined)
}
