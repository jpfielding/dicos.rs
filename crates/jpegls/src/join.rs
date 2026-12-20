//! Convert between abbreviated and self-contained JPEG-LS images.
use crate::{mapping, read_stream_info, spiff, CodecError, MappingTable, StreamFormat};

/// Insert only required external mapping tables after the image SOI, inside
/// any SPIFF directory wrapper. Embedded tables take precedence from their
/// point of definition. A self-contained image is returned unchanged.
///
/// Decodes the native planes under the default sample budget to check table
/// lengths and reconstructed indices. The encoded scan bytes are copied verbatim.
pub fn join_mapping_tables(image: &[u8], tables: &[MappingTable]) -> Result<Vec<u8>, CodecError> {
    let info = read_stream_info(image)?;
    if info.format == StreamFormat::AbbreviatedTableSpecification {
        return Err(CodecError::InvalidData(
            "expected JPEG-LS image data".into(),
        ));
    }
    let available = mapping::unique(tables.iter())?;
    crate::decode_mapped_image_with_options(image, &Default::default(), tables)?;
    if info.external_mapping_table_ids.is_empty() {
        return Ok(image.to_vec());
    }
    let inner = spiff::inspect(image)?.map_or(image, |(_, stream)| stream);
    let soi = inner
        .iter()
        .position(|&b| b != 0xff)
        .filter(|&i| i > 0 && inner[i] == 0xd8)
        .ok_or_else(|| CodecError::InvalidData("missing JPEG-LS SOI".into()))?;
    let (prefix, body) = image.split_at(image.len() - inner.len() + soi + 1);
    let mut out = Vec::with_capacity(image.len());
    out.extend_from_slice(prefix);
    for id in info.external_mapping_table_ids {
        available
            .get(&id)
            .ok_or_else(|| CodecError::InvalidData(format!("undefined mapping table {id}")))?
            .write(&mut out)?;
    }
    out.extend_from_slice(body);
    Ok(out)
}

/// Remove embedded mapping definitions from a self-contained JPEG-LS image.
/// Returns the remaining bytes verbatim and one table per ID in definition
/// order, including unused tables. Identical repetitions collapse to one
/// entry. Conflicting definitions cannot share an external ID and are rejected.
///
/// Validates the native planes under the default sample budget. An image with
/// no tables is returned unchanged with an empty table list.
pub fn split_mapping_tables(image: &[u8]) -> Result<(Vec<u8>, Vec<MappingTable>), CodecError> {
    let definitions = crate::decode::mapping_ranges(image)?;
    mapping::unique(definitions.iter().map(|(_, table)| table))?;
    let mut seen = [false; 256];
    let mut tables = Vec::new();
    let mut out = Vec::new();
    let mut start = 0;
    for (range, table) in definitions {
        out.extend_from_slice(&image[start..range.start]);
        start = range.end;
        let id = usize::from(table.id());
        if !seen[id] {
            seen[id] = true;
            tables.push(table);
        }
    }
    out.extend_from_slice(&image[start..]);
    Ok((out, tables))
}
