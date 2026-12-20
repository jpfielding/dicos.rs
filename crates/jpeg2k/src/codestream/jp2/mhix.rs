//! T.808 I.3.2.4.3 and I.3.2.4.5. Index length-bearing segments only.
use crate::{CodecError, TilePartInfo};

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG 2000 header index".into())
}

const LIMIT: usize = 32 * 1024 * 1024;

// OFF points to the length word, relative to SOC. NR=0 is always a
// valid lower bound, including for adjacent segments with the same code.
fn segments(
    out: &mut Vec<u8>,
    mut header: &[u8],
    mut offset: usize,
    budget: &mut usize,
) -> Result<(), CodecError> {
    while !header.is_empty() {
        let &[0xff, code, hi, lo, ..] = header else {
            return Err(invalid());
        };
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        if len < 2 {
            return Err(invalid());
        }
        header = header.get(2 + len..).ok_or_else(invalid)?;
        *budget = budget.checked_sub(14).ok_or_else(invalid)?;
        out.extend([0xff, code, 0, 0]);
        out.extend(((offset + 2) as u64).to_be_bytes());
        out.extend([hi, lo]);
        offset += 2 + len;
    }
    Ok(())
}

fn header_box(len: usize) -> Vec<u8> {
    let mut out = vec![0; 4];
    out.extend(b"mhix");
    out.extend((len as u64).to_be_bytes());
    out
}

fn finish(out: &mut [u8]) {
    // All boxes share the 32 MiB limit.
    let size = out.len() as u32;
    out[..4].copy_from_slice(&size.to_be_bytes());
}

pub(super) fn encode(
    data: &[u8],
    soc: usize,
    parts: &[TilePartInfo],
) -> Result<(Vec<u8>, Vec<u8>), CodecError> {
    let first = parts.first().ok_or_else(invalid)?.range.start;
    let main_header = data.get(soc..first).ok_or_else(invalid)?;
    let mut main = header_box(main_header.len());
    let count = usize::from(parts.iter().map(|p| p.tile).max().ok_or_else(invalid)?) + 1;
    // Main MHIX, THIX, MANF, then one manifest entry and MHIX per tile.
    let mut budget = LIMIT - 32 - count * 24;
    segments(
        &mut main,
        main_header.strip_prefix(&[255, 79]).ok_or_else(invalid)?,
        2,
        &mut budget,
    )?;
    finish(&mut main);
    let mut tiles = vec![Vec::new(); count];
    for p in parts {
        let header = data.get(p.range.start..p.header_end).ok_or_else(invalid)?;
        if !header.starts_with(&[255, 144, 0, 10]) || p.header_end > p.range.end {
            return Err(invalid());
        }
        let tile = &mut tiles[usize::from(p.tile)];
        if tile.is_empty() {
            if p.part != 0 {
                return Err(invalid());
            }
            *tile = header_box(header.len());
        }
        let markers = header.strip_suffix(&[255, 147]).ok_or_else(invalid)?;
        segments(
            tile,
            markers,
            p.range.start.checked_sub(soc).ok_or_else(invalid)?,
            &mut budget,
        )?;
    }
    let mut thix = b"\0\0\0\0thix\0\0\0\0manf".to_vec();
    for tile in &mut tiles {
        if tile.is_empty() {
            return Err(invalid());
        }
        finish(tile);
        thix.extend(&tile[..8]);
    }
    finish(&mut thix[8..]);
    for tile in tiles {
        thix.extend(tile);
    }
    finish(&mut thix);
    Ok((main, thix))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexes_all_parts_in_tile_order() {
        let mut data = vec![0, 0, 0, 255, 79, 255, 100, 0, 4, 255, 144];
        let mut parts = vec![];
        for (tile, part) in [(1, 0), (0, 0), (1, 1)] {
            let start = data.len();
            data.extend([255, 144, 0, 10, 0, tile, 0, 0, 0, 14, part, 0, 255, 147]);
            parts.push(TilePartInfo {
                tile: tile.into(),
                part,
                range: start..data.len(),
                header_end: data.len(),
            });
        }
        let (main, tiles) = encode(&data, 3, &parts).unwrap();
        assert_eq!(&main[..8], b"\0\0\0\x1emhix");
        assert_eq!(&main[8..16], &8u64.to_be_bytes());
        assert_eq!(&main[20..28], &4u64.to_be_bytes());
        assert_eq!(&main[28..], &4u16.to_be_bytes());
        assert_eq!(&tiles[8..32], b"\0\0\0\x18manf\0\0\0\x1emhix\0\0\0\x2cmhix");
        assert_eq!(&tiles[40..48], &14u64.to_be_bytes());
        for (pos, offset) in [(52, 24u64), (82, 10), (96, 38)] {
            assert_eq!(&tiles[pos..pos + 8], &offset.to_be_bytes());
        }
        data[8] = 5;
        assert!(encode(&data, 3, &parts).is_err());
    }
}
