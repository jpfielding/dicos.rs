use super::{invalid, marker, skip_fill, walk, CodecError};

/// One explicit arithmetic conditioning definition from a DAC marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithmeticTable {
    /// DC conditioning exponents L and U, with L ≤ U ≤ 15.
    Dc { slot: u8, lower: u8, upper: u8 },
    /// AC conditioning threshold Kx in 0 through 63.
    Ac { slot: u8, k: u8 },
}

/// Explicit DAC slots. Absent definitions remain None, even when a decoder
/// would supply implicit defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArithmeticTables {
    /// DC exponents in (lower, upper) order.
    pub dc: [Option<(u8, u8)>; 4],
    /// AC spectral thresholds.
    pub ac: [Option<u8>; 4],
}

fn definitions(body: &[u8], mut visit: impl FnMut(ArithmeticTable)) -> Result<(), CodecError> {
    let malformed = || invalid("invalid JPEG arithmetic conditioning table");
    if body.is_empty() || body.len() % 2 != 0 {
        return Err(malformed());
    }
    for pair in body.chunks_exact(2) {
        let slot = pair[0] & 15;
        let value = pair[1];
        let lower = value & 15;
        let upper = value >> 4;
        visit(match pair[0] {
            0..=3 if lower <= upper => ArithmeticTable::Dc { slot, lower, upper },
            0x10..=0x13 if value <= 63 => ArithmeticTable::Ac { slot, k: value },
            _ => return Err(malformed()),
        });
    }
    Ok(())
}

/// Read the last DAC definitions per slot before the first SOS or tables-only
/// EOI. Does not require entropy bytes or check process-specific restrictions.
pub fn read_arithmetic_tables(frame: &[u8]) -> Result<ArithmeticTables, CodecError> {
    let malformed = || invalid("invalid JPEG arithmetic header");
    let mut rest = skip_fill(frame)
        .strip_prefix(&[255, 216])
        .ok_or_else(malformed)?;
    let mut tables = ArithmeticTables::default();
    let mut sof = false;
    loop {
        let (code, body) = marker(&mut rest).ok_or_else(malformed)?;
        match code {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf if body.len() >= 9 => sof = true,
            0xda if sof && body.len() >= 6 => return Ok(tables),
            0xd9 if !sof && tables != ArithmeticTables::default() => return Ok(tables),
            0xc4 | 0xdb | 0xdd..=0xef | 0xfe => (),
            0xcc => definitions(body, |table| match table {
                ArithmeticTable::Dc { slot, lower, upper } => {
                    tables.dc[usize::from(slot)] = Some((lower, upper))
                }
                ArithmeticTable::Ac { slot, k } => tables.ac[usize::from(slot)] = Some(k),
            })?,
            _ => return Err(malformed()),
        }
    }
}

/// Visit DAC definitions in stream order through EOI. The callback receives
/// the number of preceding scans. Later errors may follow earlier callbacks.
/// For tables-only streams use [read_arithmetic_tables].
pub fn visit_arithmetic_tables(
    frame: &[u8],
    mut visit: impl FnMut(usize, ArithmeticTable),
) -> Result<(), CodecError> {
    let mut scans = 0;
    walk(frame, |seg| {
        match seg.code {
            0xda => scans += 1,
            0xcc => definitions(seg.body, |table| visit(scans, table))?,
            _ => (),
        }
        Ok(())
    })?;
    Ok(())
}
