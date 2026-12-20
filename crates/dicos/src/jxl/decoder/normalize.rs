//! Reframe mixed full-canvas blends without touching compressed group data.
use super::{super::invalid, backend, header, LIMIT};
use crate::CodecError;
use jxl_bitstream::Bitstream;
use jxl_frame::{Frame, FrameContext};
use jxl_oxide::{AllocTracker, ImageHeader, JxlThreadPool};
use jxl_oxide_common::Bundle;
use std::sync::Arc;

type Normalized = (Vec<u8>, Vec<Vec<jxl_frame::header::BlendingInfo>>);

/// Consume the frame header, TOC and all groups. A rewritten prefix ends
/// immediately before the byte-aligned group lengths. Grow its lookahead
/// only on EOF so many small frames do not copy the entire remaining input.
pub(super) fn frame_extent(
    input: &[u8],
    mut prefix: Vec<u8>,
    image: &Arc<ImageHeader>,
    tracker: &AllocTracker,
) -> Result<(usize, bool), CodecError> {
    let replaced = prefix.len();
    // jxl-frame limits the TOC to 65536 entries of at most 32 bits each.
    let max_sizes = input.len().min(65536 * 4);
    let mut lookahead = 16.min(max_sizes);
    loop {
        let bytes = if replaced == 0 {
            input
        } else {
            if replaced > LIMIT - lookahead {
                return Err(invalid());
            }
            prefix.extend_from_slice(&input[prefix.len() - replaced..lookahead]);
            &prefix
        };
        let mut bits = Bitstream::new(bytes);
        let ctx = FrameContext {
            image_header: image.clone(),
            tracker: Some(tracker),
            pool: JxlThreadPool::none(),
        };
        let frame = match Frame::parse(&mut bits, ctx) {
            Ok(frame) => frame,
            Err(e) if replaced != 0 && e.unexpected_eof() && lookahead < max_sizes => {
                lookahead = (lookahead * 2).min(max_sizes);
                continue;
            }
            Err(e) => return Err(backend(Box::new(e))),
        };
        let extent = (bits.num_read_bits() / 8)
            .checked_sub(replaced)
            .and_then(|n| n.checked_add(frame.toc().total_byte_size()))
            .filter(|&n| n <= input.len())
            .ok_or_else(invalid)?;
        return Ok((extent, frame.header().is_last));
    }
}

pub(super) fn normalize(
    stream: &[u8],
    incremental: bool,
) -> Result<Option<Normalized>, CodecError> {
    if stream.len() > LIMIT {
        return Err(invalid());
    }
    let mut bits = Bitstream::new(stream);
    let image = Arc::new(ImageHeader::parse(&mut bits, ()).map_err(|e| backend(Box::new(e)))?);
    if image.metadata.ec_info.is_empty() {
        return Ok(None);
    }
    if image.metadata.colour_encoding.want_icc() {
        jxl_color::icc::read_icc(&mut bits).map_err(|e| backend(Box::new(e)))?;
    }
    bits.zero_pad_to_byte().map_err(|e| backend(Box::new(e)))?;
    let tracker = AllocTracker::with_limit(LIMIT);
    let mut offset = bits.num_read_bits() / 8;
    if image.metadata.preview.is_some() {
        offset += frame_extent(&stream[offset..], Vec::new(), &image, &tracker)?.0;
    }
    let mut out = Vec::new();
    let mut sources = Vec::new();
    let mut copied = 0;
    let mut remaining = LIMIT;
    loop {
        let input = &stream[offset..];
        // An all-default frame is final and cannot mix blend modes.
        if copied == 0 && input.first().is_some_and(|b| b & 1 != 0) {
            return Ok(None);
        }
        // A prefix can end inside a later frame. Keep only the last
        // complete frame boundary when replaying an incremental input.
        let checkpoint = out.len();
        let mut next = || -> Result<_, CodecError> {
            if let Some((prefix, old_len, slots)) = header::normalize(input, &image)? {
                let tail = input.get(old_len..).ok_or_else(invalid)?;
                if prefix.is_empty()
                    || old_len == 0
                    || slots.len() != image.metadata.ec_info.len() + 1
                {
                    return Err(invalid());
                }
                let after_frame = remaining
                    .checked_sub(offset - copied)
                    .and_then(|n| n.checked_sub(prefix.len()))
                    .and_then(|n| n.checked_sub(size_of_val(slots.as_slice())))
                    .ok_or_else(invalid)?;
                out.extend_from_slice(&stream[copied..offset]);
                out.extend_from_slice(&prefix);
                let (length, last) = frame_extent(tail, prefix, &image, &tracker)?;
                remaining = after_frame;
                copied = offset + old_len;
                Ok((old_len + length, last, slots))
            } else {
                let (length, last) = frame_extent(input, Vec::new(), &image, &tracker)?;
                Ok((length, last, Vec::new()))
            }
        };
        let (extent, last, slots) = match next() {
            Ok(frame) => frame,
            Err(_) if incremental && copied != 0 => {
                out.truncate(checkpoint);
                break;
            }
            Err(e) => return Err(e),
        };
        remaining = remaining
            .checked_sub(size_of::<Vec<jxl_frame::header::BlendingInfo>>())
            .ok_or_else(invalid)?;
        sources.push(slots);
        offset += extent;
        if last {
            break;
        }
    }
    if copied == 0 {
        return Ok(None);
    }
    let stream = if incremental {
        &stream[..offset]
    } else {
        stream
    };
    if stream.len() - copied > remaining || !matches!(&stream[offset..], [] | [0]) {
        return Err(invalid());
    }
    out.extend_from_slice(&stream[copied..]);
    Ok(Some((out, sources)))
}

#[cfg(all(test, feature = "jpeg-xl"))]
mod tests {
    use super::*;

    #[test]
    fn rewritten_prefix_reads_large_toc_and_checks_payload_length() {
        let image = crate::GrayImage::new(4097, 3, [27u8, 19]);
        let data = crate::encode_jpeg_xl_gray_alpha(&image, 8).unwrap();
        let mut bits = Bitstream::new(&data);
        let header = Arc::new(ImageHeader::parse(&mut bits, ()).unwrap());
        bits.zero_pad_to_byte().unwrap();
        let start = bits.num_read_bits() / 8;
        let frame = jxl_frame::FrameHeader::parse(&mut bits, &header).unwrap();
        assert!(frame.num_groups() > 12);
        assert!(!bits.read_bool().unwrap());
        bits.zero_pad_to_byte().unwrap();
        let (prefix, tail) = data[start..].split_at(bits.num_read_bits() / 8 - start);
        let tracker = AllocTracker::with_limit(LIMIT);
        let extent = |tail: &[u8]| frame_extent(tail, prefix.to_vec(), &header, &tracker);
        assert_eq!(extent(tail).unwrap(), (tail.len(), true));
        assert!(extent(&tail[..16]).is_err());
        assert!(extent(&tail[..tail.len() - 1]).is_err());
        assert!(normalize(&data, false).unwrap().is_none());
    }
}
