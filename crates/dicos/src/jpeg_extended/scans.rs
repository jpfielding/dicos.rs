//! T.81 B.2.3 and Annex G scan validation for non-hierarchical frames.
use crate::jpeg_header::{lossless_scan, next, skip_fill};

/// Return whether any scan uses successive approximation. A spectral-only
/// prefix cannot identify the process until all scans have been checked.
pub(super) fn validate(data: &[u8], sof: u8) -> Option<bool> {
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
                let &[bits, _, _, _, _, n, ref components @ ..] = seg.body else {
                    return None;
                };
                if !(2..=16).contains(&bits)
                    || (!lossless && !matches!(bits, 8 | 12))
                    || n == 0
                    || components.len() != 3 * usize::from(n)
                {
                    return None;
                }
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
            }
            0xd9 => {
                return (!history.is_empty() && history.iter().all(|h| h[0] != u8::MAX))
                    .then_some(successive)
            }
            0xc0..=0xc3 | 0xc5..=0xcb | 0xcd..=0xcf | 0xde | 0xf7 | 0xd0..=0xd8 | 0 => return None,
            _ => {}
        }
    }
}
