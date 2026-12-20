use super::{invalid, marker, skip_fill, walk, CodecError};

/// One canonical JPEG Huffman table borrowed from a DHT segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HuffmanTable<'a> {
    /// True for AC coefficients, false for DC coefficients or lossless differences.
    pub ac: bool,
    /// Destination index within the DC or AC table set.
    pub slot: u8,
    /// Numbers of codes of lengths 1 through 16.
    pub counts: &'a [u8; 16],
    /// Symbols in increasing code length and code order.
    pub symbols: &'a [u8],
}

/// Active DHT definitions. Slots not defined by the stream are absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HuffmanTables<'a> {
    pub dc: [Option<HuffmanTable<'a>>; 4],
    pub ac: [Option<HuffmanTable<'a>>; 4],
}

fn definitions<'a>(
    mut body: &'a [u8],
    mut visit: impl FnMut(HuffmanTable<'a>),
) -> Result<(), CodecError> {
    let malformed = || invalid("invalid JPEG Huffman table");
    loop {
        let (&tag, rest) = body.split_first().ok_or_else(malformed)?;
        let (counts, rest) = rest.split_first_chunk::<16>().ok_or_else(malformed)?;
        let slot = tag & 15;
        if tag >> 4 > 1 || slot > 3 {
            return Err(malformed());
        }
        let mut free = 1u32;
        let mut total = 0usize;
        for &count in counts {
            // T.81 Annex C reserves the all-ones code for padding.
            free *= 2;
            if free <= u32::from(count) {
                return Err(malformed());
            }
            free -= u32::from(count);
            total += usize::from(count);
        }
        if !(1..=256).contains(&total) {
            return Err(malformed());
        }
        let (symbols, tail) = rest.split_at_checked(total).ok_or_else(malformed)?;
        let ac = tag >> 4 == 1;
        if !ac && symbols.iter().any(|&s| s > 16) {
            return Err(malformed());
        }
        visit(HuffmanTable {
            ac,
            slot,
            counts,
            symbols,
        });
        if tail.is_empty() {
            return Ok(());
        }
        body = tail;
    }
}

/// Read the last DC and AC definitions per slot before the first SOS or
/// tables-only EOI. Checks code lengths and DC categories without applying
/// process-specific restrictions. No entropy bytes are required.
pub fn read_huffman_tables(frame: &[u8]) -> Result<HuffmanTables<'_>, CodecError> {
    let malformed = || invalid("invalid JPEG Huffman header");
    let mut rest = skip_fill(frame)
        .strip_prefix(&[255, 216])
        .ok_or_else(malformed)?;
    let mut tables = HuffmanTables::default();
    let mut sof = false;
    let mut defined = false;
    loop {
        let (code, body) = marker(&mut rest).ok_or_else(malformed)?;
        match code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf if body.len() >= 9 => sof = true,
            0xda if sof && body.len() >= 6 => return Ok(tables),
            0xd9 if !sof && defined => return Ok(tables),
            0xcc | 0xdb | 0xdd..=0xef | 0xfe => (),
            0xc4 => definitions(body, |table| {
                let slots = if table.ac {
                    &mut tables.ac
                } else {
                    &mut tables.dc
                };
                slots[usize::from(table.slot)] = Some(table);
                defined = true;
            })?,
            _ => return Err(malformed()),
        }
    }
}

/// Visit every DHT definition in a classic JPEG image through EOI, including
/// redefinitions. The first callback argument counts preceding SOS markers.
/// A later framing or table error may follow earlier callbacks. For a
/// tables-only stream use [read_huffman_tables].
pub fn visit_huffman_tables<'a>(
    frame: &'a [u8],
    mut visit: impl FnMut(usize, HuffmanTable<'a>),
) -> Result<(), CodecError> {
    let mut scans = 0;
    walk(frame, |seg| {
        match seg.code {
            0xda => scans += 1,
            0xc4 => definitions(seg.body, |table| visit(scans, table))?,
            _ => (),
        }
        Ok(())
    })?;
    Ok(())
}
