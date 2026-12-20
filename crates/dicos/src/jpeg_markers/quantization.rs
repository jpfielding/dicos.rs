use super::{invalid, marker, skip_fill, CodecError};

// T.81 Figure A.6. Marker inspection also works without the optional JPEG backend.
const NATURAL: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Read the four JPEG quantization slots in natural 8×8 row-major order.
/// Returns the last 8- or 16-bit definition per slot before the first SOS,
/// or EOI for a tables-only stream. Missing slots remain absent. Entropy
/// data and process-specific restrictions are not checked.
pub fn read_quantization_tables(frame: &[u8]) -> Result<[Option<[u16; 64]>; 4], CodecError> {
    let mut tables = [None; 4];
    inspect(frame, true, |_, table| {
        tables[usize::from(table.slot)] = Some(table.values)
    })?;
    Ok(tables)
}

/// One DQT definition in natural 8×8 row-major order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuantizationTable {
    pub slot: u8,
    /// Encoded precision in bits (8 or 16).
    pub precision: u8,
    pub values: [u16; 64],
}

/// Visit every DQT definition through EOI, including replacements and
/// tables-only streams. The first argument counts preceding SOS markers.
/// A later framing or table error may follow successful callbacks.
/// Does not decode entropy data or check process-specific restrictions.
pub fn visit_quantization_tables(
    frame: &[u8],
    visit: impl FnMut(usize, QuantizationTable),
) -> Result<(), CodecError> {
    inspect(frame, false, visit)
}

fn inspect(
    frame: &[u8],
    header_only: bool,
    mut visit: impl FnMut(usize, QuantizationTable),
) -> Result<(), CodecError> {
    let malformed = || invalid("invalid JPEG quantization header");
    let mut rest = skip_fill(frame)
        .strip_prefix(&[255, 216])
        .ok_or_else(malformed)?;
    let mut defined = false;
    let mut scans = 0;
    let mut sof = false;
    loop {
        let (code, mut body) = if header_only {
            marker(&mut rest).ok_or_else(malformed)?
        } else {
            let seg = super::next(&mut rest, false).ok_or_else(malformed)?;
            (seg.code, seg.body)
        };
        match code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf if body.len() >= 9 => sof = true,
            0xda if sof && body.len() >= 6 => {
                if header_only {
                    return Ok(());
                }
                scans += 1;
            }
            0xd9 if (scans > 0 || (!sof && defined))
                && (header_only || matches!(rest, [] | [0])) =>
            {
                return Ok(())
            }
            0xdc if scans > 0 && body.len() == 2 => (),
            0xc4 | 0xcc | 0xdd..=0xef | 0xfe => (),
            0xdb if !body.is_empty() => {
                while let Some((&tag, values)) = body.split_first() {
                    let bytes = match tag >> 4 {
                        0 => 1,
                        1 => 2,
                        _ => return Err(malformed()),
                    };
                    let slot = tag & 15;
                    if slot > 3 {
                        return Err(malformed());
                    }
                    let (raw, tail) = values.split_at_checked(64 * bytes).ok_or_else(malformed)?;
                    let mut table = [0; 64];
                    for (index, entry) in NATURAL.into_iter().zip(raw.chunks_exact(bytes)) {
                        let value = if bytes == 1 {
                            u16::from(entry[0])
                        } else {
                            u16::from_be_bytes([entry[0], entry[1]])
                        };
                        if value == 0 {
                            return Err(malformed());
                        }
                        table[index] = value;
                    }
                    visit(
                        scans,
                        QuantizationTable {
                            slot,
                            precision: if bytes == 1 { 8 } else { 16 },
                            values: table,
                        },
                    );
                    defined = true;
                    body = tail;
                }
            }
            _ => return Err(malformed()),
        }
    }
}
