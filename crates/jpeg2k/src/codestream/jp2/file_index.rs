//! T.808 Annex I. File offsets point to boxes, codestream offsets to SOC.
use super::{malformed, mhix, next_box, tpix, CodecError, DecodeOptions, SIGNATURE};
use crate::{read_header, PacketInfo};

const LIMIT: usize = 64 * 1024 * 1024;

fn too_large() -> CodecError {
    CodecError::Unsupported("JPIP index exceeds 64 MiB".into())
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Result<Vec<u8>, CodecError> {
    let size = body
        .len()
        .checked_add(8)
        .filter(|&n| n <= LIMIT)
        .ok_or_else(too_large)?;
    let mut out = Vec::with_capacity(size);
    out.extend((size as u32).to_be_bytes());
    out.extend(kind);
    out.extend(body);
    Ok(out)
}

fn manifest(boxes: &[Vec<u8>]) -> Result<Vec<u8>, CodecError> {
    let mut headers = Vec::with_capacity(boxes.len() * 8);
    for b in boxes {
        headers.extend(&b[..8]);
    }
    boxed(b"manf", &headers)
}

// Each component has its own matrix. Packet progression on the wire does
// not affect the (resolution, raster precinct, layer) order within a row.
fn packet_table(
    packets: &[PacketInfo],
    soc: usize,
    tiles: usize,
    components: usize,
    headers: bool,
) -> Result<Vec<u8>, CodecError> {
    let mut arrays = Vec::with_capacity(components);
    let mut remaining = packets;
    let mut budget = LIMIT;
    for c in 0..components {
        let (group, rest) =
            remaining.split_at(remaining.partition_point(|p| usize::from(p.component) == c));
        remaining = rest;
        let columns = group
            .chunk_by(|a, b| a.tile == b.tile)
            .map(<[_]>::len)
            .max()
            .unwrap_or(1);
        let wide = group.iter().any(|p| p.range.end - soc > u32::MAX as usize);
        let width = if wide { 8 } else { 4 };
        let size = tiles
            .checked_mul(columns)
            .and_then(|n| n.checked_add(1))
            .and_then(|n| n.checked_mul(width * 2))
            .and_then(|n| n.checked_add(1))
            .ok_or_else(too_large)?;
        budget = budget.checked_sub(size + 16).ok_or_else(too_large)?;
        let mut body = vec![0; size];
        body[0] = u8::from(wide);
        let mut pair = |i: usize, a: usize, b: usize| {
            let pos = 1 + 2 * width * i;
            for (dst, value) in body[pos..].chunks_exact_mut(width).zip([a, b]) {
                dst.copy_from_slice(&(value as u64).to_be_bytes()[8 - width..]);
            }
        };
        pair(0, columns, tiles);
        for row in group.chunk_by(|a, b| a.tile == b.tile) {
            for (j, p) in row.iter().enumerate() {
                // T.808 I.3.2.4.6: PPIX points only to the body when
                // headers are packed. SOP is outside that body.
                let range = match (&p.packed_header, headers) {
                    (Some(header), true) => header.clone(),
                    (Some(_), false) => p.header_end..p.range.end,
                    (None, true) => p.range.start..p.header_end,
                    (None, false) => p.range.clone(),
                };
                pair(
                    1 + usize::from(p.tile) * columns + j,
                    range.start - soc,
                    range.len(),
                );
            }
        }
        arrays.push(boxed(b"faix", &body)?);
    }
    let mut body = manifest(&arrays)?;
    for array in arrays {
        body.extend(array);
    }
    boxed(if headers { b"phix" } else { b"ppix" }, &body)
}

/// Add a root file index and a codestream index to a single-codestream JP2.
/// The compressed bytes and ancillary payloads are preserved. Requires a
/// tile-part for every tile. Supports inline, PPM and PPT headers. Existing indexes are rejected.
/// The generated CIDX is limited to 64 MiB, including padded fragment arrays.
pub fn index_jp2(data: &[u8], opts: DecodeOptions) -> Result<Vec<u8>, CodecError> {
    let mut rest = data.strip_prefix(SIGNATURE).ok_or_else(malformed)?;
    let mut stream = None;
    let mut open_end = None;
    let mut header = false;
    while !rest.is_empty() {
        let at = data.len() - rest.len();
        let (kind, body) = next_box(&mut rest)?;
        if data[at..at + 4] == [0; 4] {
            open_end = Some(at);
        }
        match &kind {
            b"ftyp" if at == SIGNATURE.len() && body.starts_with(b"jp2 ") => (),
            b"ftyp" | b"iptr" | b"cidx" | b"fidx" => return Err(malformed()),
            _ if at == SIGNATURE.len() => return Err(malformed()),
            b"jp2h" => header = true,
            b"jp2c" if header && stream.is_none() => {
                stream = Some((at, data.len() - rest.len() - body.len(), body.len()));
            }
            b"jp2c" => return Err(malformed()),
            _ => (),
        }
    }
    let (at, soc, len) = stream.ok_or_else(malformed)?;
    let info = read_header(data)?;
    let (parts, mut packets) = super::super::packet_index::index_parts(data, opts)?;
    packets.sort_unstable_by_key(|p| (p.component, p.tile, p.resolution, p.precinct, p.layer));
    let tiles = (info.tiles_x * info.tiles_y) as usize;
    if parts.iter().map(|p| usize::from(p.tile)).max() != tiles.checked_sub(1) {
        return Err(CodecError::Unsupported(
            "JPIP file index requires every tile".into(),
        ));
    }
    let components = info.components.len();
    let (main, tile_headers) = mhix::encode(data, soc, &parts)?;
    let indexes = [
        main,
        tpix::encode(&parts, soc)?,
        tile_headers,
        packet_table(&packets, soc, tiles, components, false)?,
        packet_table(&packets, soc, tiles, components, true)?,
    ];
    let mut finder = vec![0; 4];
    finder.extend((soc as u64 + 24).to_be_bytes());
    finder.extend((len as u64).to_be_bytes());
    let mut body = boxed(b"cptr", &finder)?;
    body.extend(manifest(&indexes)?);
    for index in indexes {
        if body.len() + index.len() > LIMIT {
            return Err(too_large());
        }
        body.extend(index);
    }
    let cidx = boxed(b"cidx", &body)?;
    let mut out = data.to_vec();
    if let Some(pos) = open_end {
        let size = u32::try_from(data.len() - pos).map_err(|_| malformed())?;
        out[pos..pos + 4].copy_from_slice(&size.to_be_bytes());
    }
    // IPTR is exactly 24 bytes. PRXY copies the complete original box
    // header, including XLBox when present.
    let cidx_at = data.len() as u64 + 24;
    let mut proxy = (at as u64 + 24).to_be_bytes().to_vec();
    proxy.extend(&out[at..soc]);
    proxy.push(1);
    proxy.extend(cidx_at.to_be_bytes());
    proxy.extend(&cidx[..8]);
    let fidx = boxed(b"fidx", &boxed(b"prxy", &proxy)?)?;
    let mut pointer = (cidx_at + cidx.len() as u64).to_be_bytes().to_vec();
    pointer.extend((fidx.len() as u64).to_be_bytes());
    out.splice(at..at, boxed(b"iptr", &pointer)?);
    out.extend(cidx);
    out.extend(fidx);
    Ok(out)
}
