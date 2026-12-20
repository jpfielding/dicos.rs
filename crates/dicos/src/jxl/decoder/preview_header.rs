//! jxl-image 0.13 reads a preview width even when the aspect ratio implies it.
use jxl_bitstream::{Bitstream, U};
use jxl_oxide::{image::SizeHeader, ImageHeader};
use jxl_oxide_common::Bundle;

pub(super) fn present(data: &[u8]) -> bool {
    if data.starts_with(&[255, 10]) {
        return preview_bits(data).is_some();
    }
    // Signature, two SizeHeaders and preview dimensions fit in 32 bytes.
    let mut prefix = [0; 32];
    crate::jxl_header::container(data, &mut prefix, false)
        .is_some_and(|n| preview_bits(&prefix[..n]).is_some())
}

fn preview_bits(data: &[u8]) -> Option<Bitstream<'_>> {
    let mut bits = Bitstream::new(data.strip_prefix(&[255, 10])?);
    SizeHeader::parse(&mut bits, ()).ok()?;
    if bits.read_bits(2).ok()? != 2 {
        return None;
    }
    bits.read_bits(3).ok()?;
    if bits.read_bool().ok()? {
        SizeHeader::parse(&mut bits, ()).ok()?;
    }
    if !bits.read_bool().ok()? {
        return None;
    }
    Some(bits)
}

fn fields(data: &[u8]) -> Option<(usize, usize, u32)> {
    let mut bits = preview_bits(data)?;
    let div8 = bits.read_bool().ok()?;
    let h = if div8 {
        bits.read_u32(16, 32, 1 + U(5), 33 + U(9)).ok()? * 8
    } else {
        bits.read_u32(1 + U(6), 65 + U(8), 321 + U(10), 1345 + U(12))
            .ok()?
    };
    let ratio = bits.read_bits(3).ok()?;
    let at = 16 + bits.num_read_bits();
    if ratio == 0 {
        return None;
    }
    // In div8 mode the backend still computes width from the ratio.
    if div8 {
        return Some((at, 2, 0));
    }
    let width = match ratio {
        1 => h,
        2 => h * 12 / 10,
        3 => h * 4 / 3,
        4 => h * 3 / 2,
        5 => h * 16 / 9,
        6 => h * 5 / 4,
        _ => h * 2,
    };
    let (n, base, tag) = match width {
        1..=64 => (8, 1, 0),
        65..=320 => (10, 65, 1),
        321..=1344 => (12, 321, 2),
        1345..=5440 => (14, 1345, 3),
        _ => return None,
    };
    Some((at, n, ((width - base) << 2) | tag))
}

pub(super) fn normalize(data: &[u8]) -> Option<Vec<u8>> {
    let explicit = explicit_width(data);
    let stream = explicit.as_deref().unwrap_or(data);
    normalize_skip(stream).or(explicit)
}

// jxl-oxide skips the preview with the main canvas group count. Parse its
// real length using the preview size. Only in the private decoder input,
// substitute an all-default frame with empty groups for the backend to skip.
// Preview decoding itself always uses the original bytes.
fn normalize_skip(stream: &[u8]) -> Option<Vec<u8>> {
    let mut bits = Bitstream::new(stream);
    let image = ImageHeader::parse(&mut bits, ()).ok()?;
    let preview = image.metadata.preview.as_ref()?;
    let (w, h) = (image.size.width, image.size.height);
    if (w, h) == (preview.width, preview.height) {
        return None;
    }
    if image.metadata.colour_encoding.want_icc() {
        jxl_color::icc::read_icc(&mut bits).ok()?;
    }
    bits.zero_pad_to_byte().ok()?;
    let start = bits.num_read_bits() / 8;
    let tracker = jxl_oxide::AllocTracker::with_limit(super::LIMIT);
    let extent = |header| {
        super::normalize::frame_extent(&stream[start..], Vec::new(), &header, &tracker)
            .ok()
            .map(|v| v.0)
    };
    let (pw, ph) = (preview.width, preview.height);
    let mut image = std::sync::Arc::new(image);
    let original = extent(image.clone());
    let header = std::sync::Arc::get_mut(&mut image)?;
    header.size.width = pw;
    header.size.height = ph;
    let actual = extent(image)?;
    if original == Some(actual) {
        return None;
    }
    // Default VarDCT uses 256px groups, 2048px LF groups and one pass.
    let groups = |size| u64::from(w.div_ceil(size)) * u64::from(h.div_ceil(size));
    let count = if groups(256) == 1 {
        1
    } else {
        groups(256) + groups(2048) + 2
    };
    if count > 65536 {
        return None;
    }
    let padding = 1 + (count as usize * 12).div_ceil(8);
    let end = start.checked_add(actual)?;
    let len = (stream.len() - actual).checked_add(padding)?;
    if len > super::LIMIT {
        return None;
    }
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&stream[..start]);
    out.push(1); // all_default, no TOC permutation, zero alignment bits
    out.resize(start + padding, 0);
    out.extend_from_slice(&stream[end..]);
    Some(out)
}

fn explicit_width(data: &[u8]) -> Option<Vec<u8>> {
    let (at, n, width) = fields(data)?;
    // Only shift header bytes for ordinary images. Long ICC profiles
    // may require additional lookahead.
    let mut len = data.len().min(4096);
    let (mut out, end) = loop {
        if let Some(parsed) = rewrite(&data[..len], at, n, width) {
            break parsed;
        }
        if len == data.len() {
            return None;
        }
        len = (len * 2).min(data.len());
    };
    let old = end.checked_sub(n)?;
    if old % 8 != 0 && data.get(old / 8)? >> (old % 8) != 0 {
        return None;
    }
    out.truncate(end.div_ceil(8));
    if end % 8 != 0 {
        *out.last_mut()? &= (1 << (end % 8)) - 1;
    }
    out.extend_from_slice(data.get(old.div_ceil(8)..)?);
    Some(out)
}

fn rewrite(data: &[u8], at: usize, n: usize, width: u32) -> Option<(Vec<u8>, usize)> {
    let end = data.len().checked_mul(8)?;
    end.checked_add(n)?;
    let mut out = vec![0; data.len() + n.div_ceil(8)];
    super::header::copy_bits(data, 0, at, &mut out, 0);
    super::header::copy_bits(&width.to_le_bytes(), 0, n, &mut out, at);
    super::header::copy_bits(data, at, end, &mut out, at + n);
    let mut bits = Bitstream::new(&out);
    let image = ImageHeader::parse(&mut bits, ()).ok()?;
    if image.metadata.colour_encoding.want_icc() {
        jxl_color::icc::read_icc(&mut bits).ok()?;
    }
    let end = bits.num_read_bits();
    Some((out, end))
}
