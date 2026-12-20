//! TPIX contains one fragment array, indexed by tile then tile-part.
//! Omit optional resolution hints because a part can split any progression.
use crate::{CodecError, TilePartInfo};

pub(super) fn encode(parts: &[TilePartInfo], soc: usize) -> Result<Vec<u8>, CodecError> {
    let invalid = || CodecError::InvalidData("invalid JPEG 2000 tile-part index".into());
    let rows = usize::from(parts.iter().map(|p| p.tile).max().ok_or_else(invalid)?) + 1;
    let cols = usize::from(parts.iter().map(|p| p.part).max().ok_or_else(invalid)?) + 1;
    let mut counts = vec![0usize; rows];
    let mut end = soc;
    for p in parts {
        let count = &mut counts[usize::from(p.tile)];
        if usize::from(p.part) != *count || p.range.start < end || p.range.is_empty() {
            return Err(invalid());
        }
        *count += 1;
        end = p.range.end;
    }
    if counts.contains(&0) {
        return Err(invalid());
    }
    let wide = end - soc > u32::MAX as usize;
    let width = if wide { 8 } else { 4 };
    // Rows and columns are bounded by the u16 tile and u8 part fields.
    // Charge for zero padding too, even if only one tile has many parts.
    let size = 17 + 2 * width * (1 + rows * cols);
    if size > 32 * 1024 * 1024 {
        return Err(CodecError::Unsupported(
            "tile-part index exceeds 32 MiB".into(),
        ));
    }
    let mut out = vec![0; size];
    out[..4].copy_from_slice(&(size as u32).to_be_bytes());
    out[4..8].copy_from_slice(b"tpix");
    out[8..12].copy_from_slice(&((size - 8) as u32).to_be_bytes());
    out[12..16].copy_from_slice(b"faix");
    out[16] = u8::from(wide);
    let mut pair = |index: usize, a: usize, b: usize| {
        let start = 17 + 2 * width * index;
        for (dest, value) in out[start..].chunks_exact_mut(width).zip([a, b]) {
            dest.copy_from_slice(&(value as u64).to_be_bytes()[8 - width..]);
        }
    };
    pair(0, cols, rows);
    for p in parts {
        let index = usize::from(p.tile) * cols + usize::from(p.part);
        pair(index + 1, p.range.start - soc, p.range.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(tile: u16, part: u8, start: usize) -> TilePartInfo {
        TilePartInfo {
            tile,
            part,
            range: start..start + 20,
            header_end: start + 14,
        }
    }

    #[test]
    fn interleaved_parts_use_relative_offsets_and_zero_padding() {
        let data = encode(&[part(1, 0, 150), part(0, 0, 170), part(1, 1, 190)], 100).unwrap();
        assert_eq!(&data[..17], b"\0\0\0\x39tpix\0\0\0\x31faix\0");
        let words: Vec<_> = data[17..]
            .chunks_exact(4)
            .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
            .collect();
        assert_eq!(words, [2, 2, 70, 20, 0, 0, 50, 20, 90, 20]);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn wide_offsets() {
        let start = 1usize << 32;
        let data = encode(&[part(0, 0, start)], 0).unwrap();
        assert_eq!(data[16], 1);
        assert_eq!(&data[33..41], &start.to_be_bytes());
        assert_eq!(&data[41..], &20u64.to_be_bytes());
    }

    #[test]
    fn invalid_and_sparse_tables_are_rejected() {
        assert!(encode(&[], 0).is_err());
        assert!(encode(&[part(0, 0, 10)], 20).is_err());
        assert!(encode(&[part(0, 1, 20)], 0).is_err());
        assert!(encode(&[part(1, 0, 20)], 0).is_err());
        assert!(encode(&[part(0, 0, 20), part(0, 1, 30)], 0).is_err());
        let mut sparse: Vec<_> = (0..20000)
            .map(|t| part(t, 0, 20 * usize::from(t)))
            .collect();
        sparse.extend((1..=254).map(|p| part(0, p, 400000 + 20 * usize::from(p))));
        assert!(matches!(
            encode(&sparse, 0),
            Err(CodecError::Unsupported(_))
        ));
    }
}
