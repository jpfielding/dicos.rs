//! T.81 B.2.3 and Annex G scan validation for non-hierarchical frames.
use crate::jpeg_header::{lossless_scan, next, skip_fill};

/// Return whether any scan uses successive approximation. A spectral-only
/// prefix cannot identify the process until all scans have been checked.
pub(super) fn validate(data: &[u8], sof: u8) -> Option<bool> {
    validate_with_limit(data, sof, 0)
}

pub(super) fn validate_with_limit(data: &[u8], sof: u8, max_scans: u32) -> Option<bool> {
    inspect(data, sof, max_scans, None).map(|(successive, _)| successive)
}

/// Extract the first `scans` complete scans of a progressive Huffman or
/// arithmetic JPEG as a standalone JPEG. All components must have initial
/// DC data. The input may end after the marker code delimiting the last
/// requested scan. For deferred height, include the complete DNL segment.
///
/// Copies the prefix and appends EOI without recompressing. Metadata after
/// the selected scan is omitted. Scan history is checked, but the entropy
/// data and any later scans are not decoded or validated.
pub fn progressive_preview(data: &[u8], scans: usize) -> Result<Vec<u8>, crate::CodecError> {
    let header = crate::jpeg_markers::read_header(data)?;
    if !matches!(header.marker, 0xc2 | 0xca) {
        return Err(crate::CodecError::Unsupported(
            "expected progressive JPEG".into(),
        ));
    }
    let invalid = || crate::CodecError::InvalidData("invalid or incomplete JPEG preview".into());
    if scans == 0 {
        return Err(invalid());
    }
    let (_, end) = inspect(data, header.marker, 0, Some(scans)).ok_or_else(invalid)?;
    let mut preview = Vec::with_capacity(end + 2);
    preview.extend_from_slice(&data[..end]);
    preview.extend([0xff, 0xd9]);
    Ok(preview)
}

fn inspect(data: &[u8], sof: u8, max_scans: u32, stop: Option<usize>) -> Option<(bool, usize)> {
    let mut count = 0usize;
    let mut needs_height = false;
    let mut rest = skip_fill(data).strip_prefix(&[0xff, 0xd8])?;
    let lossless = matches!(sof, 0xc3 | 0xcb);
    let mut precision = None;
    let mut ids = [None; 256];
    let mut history = Vec::new();
    let mut successive = false;
    loop {
        let seg = next(&mut rest, false)?;
        match seg.code {
            code if code == sof && precision.is_none() => {
                let &[bits, yh, yl, _, _, n, ref components @ ..] = seg.body else {
                    return None;
                };
                if !(2..=16).contains(&bits)
                    || (!lossless && !matches!(bits, 8 | 12))
                    || n == 0
                    || components.len() != 3 * usize::from(n)
                {
                    return None;
                }
                needs_height = yh == 0 && yl == 0;
                precision = Some(bits);
                for c in components.chunks_exact(3) {
                    if ids[usize::from(c[0])].replace(history.len()).is_some()
                        || (lossless && c[2] != 0)
                    {
                        return None;
                    }
                    history.push([u8::MAX; 64]);
                }
            }
            0xda => {
                count += 1;
                if max_scans != 0 && count > max_scans as usize {
                    return None;
                }
                let bits = precision?;
                let &[n, ref selectors @ .., start, end, shift] = seg.body else {
                    return None;
                };
                if !(1..=4).contains(&n) || selectors.len() != 2 * usize::from(n) {
                    return None;
                }
                let (high, low) = (shift >> 4, shift & 15);
                if lossless {
                    if !lossless_scan(selectors, start, end, shift, bits.into()) {
                        return None;
                    }
                } else {
                    if start > end
                        || end > 63
                        || (start == 0 && end != 0)
                        || (start != 0 && n != 1)
                        || high > 13
                        || low > 13
                        || (high != 0 && high != low + 1)
                    {
                        return None;
                    }
                    successive |= shift != 0;
                }
                for c in selectors.chunks_exact(2) {
                    let prev = &mut history[ids[usize::from(c[0])]?];
                    if lossless {
                        if prev[0] != u8::MAX {
                            return None;
                        }
                        prev[0] = low;
                        continue;
                    }
                    if c[1] & 0xcc != 0 || (start != 0 && prev[0] == u8::MAX) {
                        return None;
                    }
                    // Refinements may split or combine earlier bands.
                    let expected = if high == 0 { u8::MAX } else { high };
                    for value in &mut prev[usize::from(start)..=usize::from(end)] {
                        if *value != expected {
                            return None;
                        }
                        *value = low;
                    }
                }
                if stop.is_some() && count == 1 && needs_height {
                    let dnl = next(&mut rest, false)?;
                    if dnl.code != 0xdc || dnl.body.len() != 2 || dnl.body == [0, 0] {
                        return None;
                    }
                }
                if stop == Some(count) {
                    break;
                }
            }
            0xd9 if stop.is_none() => break,
            0xd9 => return None,
            0xc0..=0xc3 | 0xc5..=0xcb | 0xcd..=0xcf | 0xde | 0xf7 | 0xd0..=0xd8 | 0 => return None,
            _ => {}
        }
    }
    (!history.is_empty() && history.iter().all(|h| h[0] != u8::MAX))
        .then_some((successive, data.len() - rest.len()))
}

#[cfg(all(test, feature = "jpeg-extended"))]
mod tests {
    use super::progressive_preview;
    use crate::jpeg_extended::{DctDecodeOptions, DctOptions};
    use crate::{transfer::JPEG_FULL_PROGRESSION, GrayImage};

    #[test]
    fn preview_needs_scan_boundary_and_deferred_height() {
        let image = GrayImage::new(17, 9, 135);
        let encoded = DctOptions::new(8, 90)
            .encode_gray(&image, JPEG_FULL_PROGRESSION)
            .unwrap();
        let preview = progressive_preview(&encoded, 1).unwrap();
        let end = preview.len() - 2;
        assert!(progressive_preview(&encoded[..end + 1], 1).is_err());
        assert_eq!(
            progressive_preview(&encoded[..end + 2], 1).unwrap(),
            preview
        );
        assert!(progressive_preview(&encoded[..end + 2], 2).is_err());

        let mut prefix = encoded[..end].to_vec();
        let sof = prefix.windows(2).position(|w| w == [255, 194]).unwrap();
        prefix[sof + 5..sof + 7].fill(0);
        prefix.extend([255, 220, 0, 4, 0, 9]);
        for len in end..prefix.len() {
            assert!(progressive_preview(&prefix[..len], 1).is_err());
        }
        let deferred = progressive_preview(&prefix, 1).unwrap();
        assert!(deferred.starts_with(&prefix));
        let options = DctDecodeOptions::default();
        assert_eq!(
            options.decode_gray(&deferred, 17, 9).unwrap(),
            options.decode_gray(&preview, 17, 9).unwrap()
        );
        *prefix.last_mut().unwrap() = 0;
        assert!(progressive_preview(&prefix, 1).is_err());
    }
}
