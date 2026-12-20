use super::{next_box, ByteReader, CodecError};

/// Recover tile numbers in codestream order from a complete, trusted TPIX box.
/// Use with [crate::reassemble_jpt_with_order] or [crate::decode_jpp_planar64_with_order].
/// The caller must verify target identity. This checks the fragment layout,
/// not the contents or coverage of the referenced codestream.
pub fn tpix_tile_order(mut data: &[u8]) -> Result<Vec<u16>, CodecError> {
    let invalid = || CodecError::InvalidData("invalid JPIP tile-part index".into());
    let (kind, mut content) = next_box(&mut data)?;
    if kind != *b"tpix" || !data.is_empty() {
        return Err(invalid());
    }
    let (kind, array) = next_box(&mut content)?;
    if kind != *b"faix" || !content.is_empty() || array.len() > 32 * 1024 * 1024 {
        return Err(invalid());
    }
    let mut reader = ByteReader::new(array);
    let version = reader.read_u8()?;
    if version > 3 {
        return Err(invalid());
    }
    let wide = version & 1 != 0;
    let aux = version & 2 != 0;
    let field = |r: &mut ByteReader<'_>| -> Result<u64, CodecError> {
        let high = if wide {
            u64::from(r.read_u32()?) << 32
        } else {
            0
        };
        Ok(high | u64::from(r.read_u32()?))
    };
    let columns = field(&mut reader)?;
    let rows = field(&mut reader)?;
    let stride = if wide { 16 } else { 8 } + if aux { 4 } else { 0 };
    if !(1..=256).contains(&columns)
        || !(1..=65535).contains(&rows)
        || rows * columns * stride != reader.remaining() as u64
    {
        return Err(invalid());
    }
    let mut entries = Vec::new();
    for tile in 0..rows {
        let mut previous_end = 0;
        let mut padding = false;
        for part in 0..columns {
            let start = field(&mut reader)?;
            let len = field(&mut reader)?;
            let hint = if aux { reader.read_u32()? } else { 0 };
            if start == 0 && len == 0 && hint == 0 && part != 0 {
                padding = true;
                continue;
            }
            if padding || len < 14 || start < 2 || start < previous_end {
                return Err(invalid());
            }
            previous_end = start.checked_add(len).ok_or_else(invalid)?;
            entries.push((start, previous_end, tile as u16));
        }
    }
    entries.sort_unstable_by_key(|e| e.0);
    if entries.windows(2).any(|p| p[0].1 != p[1].0) {
        return Err(invalid());
    }
    Ok(entries.into_iter().map(|e| e.2).collect())
}
