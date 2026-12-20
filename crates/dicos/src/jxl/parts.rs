//! Reframe JPEG XL without decoding the codestream.
use super::{invalid, CodecError, LIMIT};
use crate::jxl_header::{box_lengths, container};

/// Split a raw or boxed codestream into numbered `jxlp` boxes. The nonzero
/// limit counts codestream bytes, excluding the four-byte part index.
/// Existing parts are split in place, preserving intervening metadata.
/// Raw input gets a Level 10 container. Only framing and magic are checked.
pub fn with_jpeg_xl_parts(data: &[u8], max_part_bytes: usize) -> Result<Vec<u8>, CodecError> {
    if max_part_bytes == 0 {
        return Err(CodecError::InvalidData("zero JPEG XL part size".into()));
    }
    reframe(data, Some(max_part_bytes))
}

/// Join a raw or boxed codestream into one `jxlc` box at the position of
/// the last part. Other boxes retain their bytes and relative order.
/// Raw input gets a Level 10 container. Only framing and magic are checked.
pub fn with_jpeg_xl_codestream_box(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    reframe(data, None)
}

enum Item<'a> {
    Other(&'a [u8]),
    Part(&'a [u8]),
}

// The container check validates part indices and the final flag. Walk the
// original slices so extended lengths and opaque metadata survive unchanged.
fn items(mut data: &[u8], raw: bool) -> impl Iterator<Item = Result<Item<'_>, CodecError>> {
    std::iter::from_fn(move || {
        if data.is_empty() {
            return None;
        }
        let rest = std::mem::take(&mut data);
        if raw {
            return Some(Ok(Item::Part(rest)));
        }
        let Some((header, len)) = box_lengths(rest) else {
            return Some(Err(invalid()));
        };
        let (item, tail) = rest.split_at(len);
        data = tail;
        Some(Ok(match &item[4..8] {
            b"jxlc" => Item::Part(&item[header..]),
            b"jxlp" => Item::Part(&item[header + 4..]),
            _ => Item::Other(item),
        }))
    })
}

fn reframe(data: &[u8], size: Option<usize>) -> Result<Vec<u8>, CodecError> {
    let oversized = || CodecError::InvalidData("oversized JPEG XL file".into());
    if data.len() > LIMIT {
        return Err(oversized());
    }
    let raw = data.starts_with(&[0xff, 0x0a]);
    if !raw {
        let mut magic = [0; 2];
        if container(data, &mut magic, false) != Some(2) || magic != [0xff, 0x0a] {
            return Err(invalid());
        }
    }
    let mut out = Vec::new();
    if raw {
        level10(&mut out, data.len())?;
        out.truncate(out.len() - 8);
    }

    // Count before allocation. A one-byte part limit can expand a stream
    // thirteenfold. Empty source parts also carry a sequence number.
    let mut total = out.len() + if size.is_none() { 8 } else { 0 };
    let mut parts = 0;
    let mut payload = 0;
    for item in items(data, raw) {
        match item? {
            Item::Other(bytes) => total += bytes.len(),
            Item::Part(bytes) => {
                parts += 1;
                payload += bytes.len();
                total += bytes.len();
                if let Some(size) = size {
                    total =
                        total.saturating_add(bytes.len().div_ceil(size).max(1).saturating_mul(12));
                }
            }
        }
        if total > LIMIT {
            return Err(oversized());
        }
    }
    out.try_reserve_exact(total - out.len())
        .map_err(|_| oversized())?;
    let mut index = 0u32;
    for item in items(data, raw) {
        let bytes = match item? {
            Item::Other(bytes) => {
                out.extend_from_slice(bytes);
                continue;
            }
            Item::Part(bytes) => bytes,
        };
        parts -= 1;
        if let Some(size) = size {
            let mut rest = bytes;
            loop {
                let (chunk, tail) = rest.split_at(rest.len().min(size));
                let last = parts == 0 && tail.is_empty();
                let id = index | (u32::from(last) << 31);
                super::plain_box(&mut out, b"jxlp", &id.to_be_bytes(), chunk)?;
                index += 1;
                if tail.is_empty() {
                    break;
                }
                rest = tail;
            }
        } else if parts == 0 {
            out.extend_from_slice(&((payload + 8) as u32).to_be_bytes());
            out.extend_from_slice(b"jxlc");
            for piece in items(data, raw) {
                if let Item::Part(chunk) = piece? {
                    out.extend_from_slice(chunk);
                }
            }
        }
    }
    debug_assert_eq!(out.len(), total);
    Ok(out)
}
// A Level 10 container signals wide Modular buffers and permits high frame rates.
pub(super) fn level10(out: &mut Vec<u8>, len: usize) -> Result<(), CodecError> {
    let len = u32::try_from(len)
        .ok()
        .and_then(|n| n.checked_add(8))
        .ok_or_else(|| {
            CodecError::Unsupported("JPEG XL codestream exceeds 32-bit box length".into())
        })?;
    out.extend_from_slice(
        b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl \0\0\0\x09jxll\x0a",
    );
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(b"jxlc");
    Ok(())
}
