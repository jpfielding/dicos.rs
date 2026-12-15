//! PS3.5 Annex G checks for file I/O without expanding the byte planes.
use crate::{modality::invalid, tag, Dataset, DicosError, PixelData};

pub(crate) fn validate(ds: &Dataset, allocated: u16) -> Result<(), DicosError> {
    let frames = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing RLE frames"))?;
    let planes = usize::from(ds.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default())
        * usize::from(allocated.div_ceil(8));
    let width = usize::from(ds.columns().unwrap_or_default());
    let height = usize::from(ds.rows().unwrap_or_default());
    for (index, frame) in frames.iter().enumerate() {
        let offsets = offsets(frame, planes).ok_or_else(|| {
            invalid(
                tag::PIXEL_DATA,
                &format!("invalid RLE header in frame {index}"),
            )
        })?;
        for (plane, pair) in offsets[..=planes].windows(2).enumerate() {
            let segment = &frame[pair[0]..pair[1]];
            if check_segment(segment, width, height, allocated == 1).is_none() {
                return Err(invalid(
                    tag::PIXEL_DATA,
                    &format!("invalid RLE runs or padding in frame {index}, segment {plane}"),
                ));
            }
        }
    }
    Ok(())
}

// Include the end of the last segment so every range is checked identically.
fn offsets(frame: &[u8], planes: usize) -> Option<[usize; 16]> {
    let mut words = [0; 16];
    for (word, bytes) in words.iter_mut().zip(frame.get(..64)?.chunks_exact(4)) {
        *word = u32::from_le_bytes(bytes.try_into().ok()?) as usize;
    }
    if !(1..=15).contains(&planes)
        || words[0] != planes
        || words[1] != 64
        || words[planes + 1..].iter().any(|&x| x != 0)
    {
        return None;
    }
    words.copy_within(1..=planes, 0);
    words[planes] = frame.len();
    words[..=planes]
        .windows(2)
        .all(|p| p[0] < p[1] && p[1] % 2 == 0)
        .then_some(words)
}

fn check_segment(mut data: &[u8], width: usize, height: usize, binary: bool) -> Option<()> {
    for _ in 0..height {
        let mut left = width;
        while left > 0 {
            let (&control, rest) = data.split_first()?;
            data = rest;
            let n = control as i8;
            if n == -128 {
                continue; // PackBits no-op
            }
            let count = usize::from(n.unsigned_abs()) + 1;
            left = left.checked_sub(count)?;
            let (values, rest) = data.split_at_checked(if n < 0 { 1 } else { count })?;
            if binary && values.iter().any(|&v| v > 1) {
                return None;
            }
            data = rest;
        }
    }
    matches!(data, [] | [0]).then_some(())
}
