//! Borrow a local T.808 Annex I file index. Never follow external references.
use super::{malformed, next_box, CodecError, SIGNATURE};

/// Index boxes borrowed from a single-codestream JP2. Offsets in the
/// fragment tables are relative to the beginning of [Self::codestream].
#[derive(Clone, Copy, Debug)]
pub struct Jp2Index<'a> {
    stream: &'a [u8],
    main: &'a [u8],
    tiles: &'a [u8],
    packets: &'a [u8],
    headers: Option<&'a [u8]>,
}

impl<'a> Jp2Index<'a> {
    /// Raw codestream starting at SOC.
    pub fn codestream(&self) -> &'a [u8] {
        self.stream
    }
    /// Borrow the main header from SOC up to, but excluding, the first SOT.
    pub fn main_header(&self) -> &'a [u8] {
        self.main
    }

    /// Borrow the header from SOT through SOD for a zero-based tile and part.
    /// Works without THIX and returns None for absent tile-parts.
    pub fn tile_part_header(
        &self,
        tile: usize,
        part: usize,
    ) -> Result<Option<&'a [u8]>, CodecError> {
        self.tile_part(tile, part)?
            .map(|bytes| {
                let len = scan_header(bytes, 0, &mut &[][..])?;
                Ok(&bytes[..len])
            })
            .transpose()
    }

    /// Complete TPIX box, including its length and type.
    pub fn tile_index(&self) -> &'a [u8] {
        self.tiles
    }
    /// Complete PPIX box.
    pub fn packet_index(&self) -> &'a [u8] {
        self.packets
    }
    /// Complete PHIX box when present.
    pub fn packet_header_index(&self) -> Option<&'a [u8]> {
        self.headers
    }
}

#[derive(Clone, Copy)]
struct Item<'a> {
    kind: [u8; 4],
    full: &'a [u8],
    body: &'a [u8],
}
impl<'a> Item<'a> {
    fn take(rest: &mut &'a [u8]) -> Result<Self, CodecError> {
        let bytes = *rest;
        let (kind, body) = next_box(rest)?;
        Ok(Self {
            kind,
            full: &bytes[..bytes.len() - rest.len()],
            body,
        })
    }
    fn header(self) -> &'a [u8] {
        &self.full[..self.full.len() - self.body.len()]
    }
}

fn number(bytes: &[u8]) -> Result<usize, CodecError> {
    let n = bytes.iter().fold(0u64, |v, &b| (v << 8) | u64::from(b));
    usize::try_from(n).map_err(|_| malformed())
}

fn children<'a>(
    mut body: &'a [u8],
    mut visit: impl FnMut(Item<'a>) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    let (kind, mut manifest) = next_box(&mut body)?;
    if &kind != b"manf" {
        return Err(malformed());
    }
    while !body.is_empty() {
        let item = Item::take(&mut body)?;
        manifest = manifest.strip_prefix(item.header()).ok_or_else(malformed)?;
        visit(item)?;
    }
    if !manifest.is_empty() {
        return Err(malformed());
    }
    Ok(())
}

fn header_records(bytes: &[u8]) -> Result<(usize, &[u8]), CodecError> {
    let (size, records) = bytes.split_at_checked(8).ok_or_else(malformed)?;
    if records.len() % 14 != 0 {
        return Err(malformed());
    }
    Ok((number(size)?, records))
}

// Walk the actual segment lengths so marker-shaped bytes inside COM or
// packed packet headers can never satisfy an MHIX entry. A tile's records
// continue across its parts in order, even if other tiles intervene.
fn scan_header(bytes: &[u8], base: usize, records: &mut &[u8]) -> Result<usize, CodecError> {
    let main = bytes.starts_with(&[0xff, 0x4f]);
    let mut at = if main { 2 } else { 0 };
    loop {
        let &[0xff, code, ..] = bytes.get(at..).ok_or_else(malformed)? else {
            return Err(malformed());
        };
        if code == 0x90 && main {
            return Ok(at);
        }
        if code == 0x93 && !main {
            return Ok(at + 2);
        }
        if matches!(code, 0x4f | 0x93 | 0xd9) || (code == 0x90 && at != 0) {
            return Err(malformed());
        }
        let marker = bytes.get(at..at + 4).ok_or_else(malformed)?;
        let len = number(&marker[2..])?;
        if len < 2 {
            return Err(malformed());
        }
        at += 2;
        if let Some((record, rest)) = records.split_at_checked(14) {
            let off = number(&record[4..12])?;
            if off < base + at {
                return Err(malformed());
            }
            if off == base + at {
                if marker[..2] != record[..2] || marker[2..] != record[12..] {
                    return Err(malformed());
                }
                *records = rest;
            }
        }
        at = at.checked_add(len).ok_or_else(malformed)?;
    }
}

fn check_tiles(
    body: &[u8],
    stream: &[u8],
    tiles: usize,
    mut at: usize,
    thix: Option<Item<'_>>,
) -> Result<(), CodecError> {
    let array = super::fragments::Array::tile_parts(body)?;
    if array.rows != tiles {
        return Err(malformed());
    }
    let mut headers = Vec::new();
    if let Some(thix) = thix {
        children(thix.body, |item| {
            if item.kind != *b"mhix" || headers.len() == tiles {
                return Err(malformed());
            }
            headers.push(header_records(item.body)?);
            Ok(())
        })?;
        if headers.len() != tiles {
            return Err(malformed());
        }
    }
    let mut counts = vec![0usize; tiles];
    while let Some(sot) = stream
        .get(at..)
        .and_then(|s| s.strip_prefix(&[255, 144, 0, 10]))
    {
        let fields = sot.get(..8).ok_or_else(malformed)?;
        let tile = number(&fields[..2])?;
        let count = counts.get_mut(tile).ok_or_else(malformed)?;
        if *count != usize::from(fields[6]) {
            return Err(malformed());
        }
        let range = array
            .entry(tile, *count, stream.len())?
            .ok_or_else(malformed)?;
        let psot = number(&fields[2..6])?;
        if range.start != at || range.len() < 14 || (psot != 0 && psot != range.len()) {
            return Err(malformed());
        }
        if let Some((size, records)) = headers.get_mut(tile) {
            let len = scan_header(&stream[range.clone()], at, records)?;
            if *count == 0 && len != *size {
                return Err(malformed());
            }
        } else {
            scan_header(&stream[range.clone()], at, &mut &[][..])?;
        }
        at = range.end;
        *count += 1;
    }
    if stream.get(at..) != Some(&[255, 217][..]) || headers.iter().any(|(_, rest)| !rest.is_empty())
    {
        return Err(malformed());
    }
    for (tile, count) in counts.into_iter().enumerate() {
        if count == 0 {
            return Err(malformed());
        }
        for part in count..array.columns {
            if array.entry(tile, part, stream.len())?.is_some() {
                return Err(malformed());
            }
        }
    }
    Ok(())
}

/// Read a local JP2 with one root proxy and one indexed codestream.
/// Checks box references, manifests, tile-part placement and fragment
/// bounds. Packet contents are not decoded or authenticated.
pub fn read_jp2_index(data: &[u8]) -> Result<Jp2Index<'_>, CodecError> {
    let mut rest = data.strip_prefix(SIGNATURE).ok_or_else(malformed)?;
    let (kind, brand) = next_box(&mut rest)?;
    if kind != *b"ftyp" || !brand.starts_with(b"jp2 ") {
        return Err(malformed());
    }
    let (mut pointer, mut root, mut stream, mut index) = (None, None, None, None);
    let mut header = false;
    while !rest.is_empty() {
        let at = data.len() - rest.len();
        let item = Item::take(&mut rest)?;
        let slot = match &item.kind {
            b"iptr" => &mut pointer,
            b"fidx" => &mut root,
            b"jp2c" if header => &mut stream,
            b"cidx" => &mut index,
            b"jp2h" if !header => {
                header = true;
                continue;
            }
            b"jp2c" | b"jp2h" | b"ftyp" => return Err(malformed()),
            _ => continue,
        };
        if slot.replace((at, item)).is_some() {
            return Err(malformed());
        }
    }
    let (_, pointer) = pointer.ok_or_else(malformed)?;
    let (root_at, root) = root.ok_or_else(malformed)?;
    let (stream_at, stream) = stream.ok_or_else(malformed)?;
    let (index_at, index) = index.ok_or_else(malformed)?;
    if pointer.body.len() != 16
        || number(&pointer.body[..8])? != root_at
        || number(&pointer.body[8..])? != root.full.len()
    {
        return Err(malformed());
    }
    let mut body = root.body;
    let (kind, proxy) = next_box(&mut body)?;
    if kind != *b"prxy" || !body.is_empty() {
        return Err(malformed());
    }
    let mut proxy = proxy
        .strip_prefix(&(stream_at as u64).to_be_bytes())
        .and_then(|p| p.strip_prefix(stream.header()))
        .and_then(|p| p.strip_prefix(&[1]))
        .ok_or_else(malformed)?;
    proxy = proxy
        .strip_prefix(&(index_at as u64).to_be_bytes())
        .ok_or_else(malformed)?;
    if proxy != index.header() {
        return Err(malformed());
    }
    let mut body = index.body;
    let (kind, finder) = next_box(&mut body)?;
    if kind != *b"cptr"
        || finder.len() != 20
        || finder[..4] != [0; 4]
        || number(&finder[4..12])? != stream_at + stream.header().len()
        || number(&finder[12..])? != stream.body.len()
    {
        return Err(malformed());
    }
    let info = crate::read_header(data)?;
    let tiles = (info.tiles_x * info.tiles_y) as usize;
    let (mut main, mut tile, mut packet, mut headers, mut thix) = (None, None, None, None, None);
    children(body, |item| {
        let slot = match &item.kind {
            b"mhix" => &mut main,
            b"tpix" => &mut tile,
            b"ppix" => &mut packet,
            b"phix" => &mut headers,
            b"thix" => &mut thix,
            _ => return Ok(()),
        };
        if slot.replace(item).is_some() {
            return Err(malformed());
        }
        Ok(())
    })?;
    let (start, mut records) = header_records(main.ok_or_else(malformed)?.body)?;
    if scan_header(stream.body, 0, &mut records)? != start || !records.is_empty() {
        return Err(malformed());
    }
    let tile = tile.ok_or_else(malformed)?;
    check_tiles(tile.body, stream.body, tiles, start, thix)?;
    let index = Jp2Index {
        main: &stream.body[..start],
        stream: stream.body,
        tiles: tile.full,
        packets: packet.ok_or_else(malformed)?.full,
        headers: headers.map(|h| h.full),
    };
    super::fragments::validate(&index, info.components.len(), tiles)?;
    Ok(index)
}
