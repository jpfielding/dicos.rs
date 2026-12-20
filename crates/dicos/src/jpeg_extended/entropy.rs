//! T.81 sequential and progressive Huffman coding for already quantized blocks.
use super::{schedule, DctPlane, ScanSpec};
use crate::{jpeg_markers::Header, CodecError};
use oxiarc_jpeg::tables::ZIGZAG_TO_NATURAL;

fn invalid() -> CodecError {
    CodecError::InvalidData("JPEG coefficient exceeds Huffman coding range".into())
}

#[derive(Default)]
struct Bits {
    pending: u32,
    len: u8,
}

impl Bits {
    fn put(&mut self, out: &mut Vec<u8>, value: u16, len: u8) {
        self.pending = (self.pending << len) | u32::from(value);
        self.len += len;
        while self.len >= 8 {
            self.len -= 8;
            let byte = (self.pending >> self.len) as u8;
            out.push(byte);
            if byte == 255 {
                out.push(0);
            }
        }
    }
    fn finish(&mut self, out: &mut Vec<u8>) {
        let pad = (8 - self.len) % 8;
        self.put(out, (1 << pad) - 1, pad);
    }

    fn symbol(&mut self, out: &mut Vec<u8>, codes: &[(u16, u8); 256], symbol: u8, value: i32) {
        let (code, len) = codes[usize::from(symbol)];
        self.put(out, code, len);
        let n = symbol & 15;
        if n != 0 {
            let amplitude = if value < 0 { value - 1 } else { value };
            self.put(out, amplitude as u16 & ((1 << n) - 1), n);
        }
    }
}

mod definition;
mod optimized;
pub use definition::HuffmanDefinition;

/// Destination slots and optional fixed codes for Huffman DCT output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentHuffman {
    /// DC and AC destination per component, in frame order. An empty list
    /// selects zero for both classes. Baseline allows only slots 0 and 1.
    pub selectors: Vec<(u8, u8)>,
    /// Unspecified tables are optimized from the selected planes and scans.
    pub dc: [Option<HuffmanDefinition>; 4],
    /// Fixed AC definitions apply to every scan.
    pub ac: [Option<HuffmanDefinition>; 4],
    /// Optimize unspecified tables for each scan separately, instead of
    /// using combined symbol counts for the whole frame.
    pub optimize_per_scan: bool,
}

fn block(
    values: &[i32; 64],
    previous: &mut i32,
    precision: u8,
    emit: &mut impl FnMut(usize, u8, i32),
) -> Result<(), CodecError> {
    dc(values[0], previous, precision, emit)?;
    ac(values, precision, &ZIGZAG_TO_NATURAL[1..], 0, emit)
}

fn dc(
    value: i32,
    previous: &mut i32,
    precision: u8,
    emit: &mut impl FnMut(usize, u8, i32),
) -> Result<(), CodecError> {
    let diff = value.checked_sub(*previous).ok_or_else(invalid)?;
    let bits = diff
        .unsigned_abs()
        .checked_ilog2()
        .map_or(0, |n| n as u8 + 1);
    if bits > precision + 3 {
        return Err(invalid());
    }
    emit(0, bits, diff);
    *previous = value;
    Ok(())
}

fn ac(
    values: &[i32; 64],
    precision: u8,
    band: &[usize],
    low: u8,
    emit: &mut impl FnMut(usize, u8, i32),
) -> Result<(), CodecError> {
    let mut run = 0;
    for &index in band {
        let value = values[index];
        if value.unsigned_abs() >= 1 << (precision + 2) {
            return Err(invalid());
        }
        let value = value / (1 << low);
        if value == 0 {
            run += 1;
            continue;
        }
        let bits = value.unsigned_abs().ilog2() as u8 + 1;
        while run >= 16 {
            emit(1, 0xf0, 0);
            run -= 16;
        }
        emit(1, run << 4 | bits, value);
        run = 0;
    }
    if run != 0 {
        emit(1, 0, 0);
    }
    Ok(())
}

enum Event {
    Symbol(usize, u8, i32),
    Bit(u8),
    Restart(u8),
}

// A progressive AC scan has one component. Its EOB symbol can cover
// multiple blocks, with the correction bits following the run length.
#[derive(Default)]
struct EobRun {
    blocks: u16,
    corrections: Vec<u8>,
}

impl EobRun {
    fn flush(&mut self, slot: usize, emit: &mut impl FnMut(Event)) {
        if self.blocks == 0 {
            return;
        }
        let n = self.blocks.ilog2() as u8;
        emit(Event::Symbol(slot, n << 4, 0));
        for shift in (0..n).rev() {
            emit(Event::Bit(((self.blocks >> shift) & 1) as u8));
        }
        for bit in self.corrections.drain(..) {
            emit(Event::Bit(bit));
        }
        self.blocks = 0;
    }
}

fn scan(
    header: &Header,
    planes: &[DctPlane],
    spec: &ScanSpec,
    restart: u16,
    selectors: &[(u8, u8)],
    tables: &ComponentHuffman,
    mut emit: impl FnMut(Event),
) -> Result<(), CodecError> {
    let mut previous = [0; 4];
    let low = spec.approx_low;
    let first = spec.approx_high == 0;
    let band =
        &ZIGZAG_TO_NATURAL[usize::from(spec.spectral_start)..=usize::from(spec.spectral_end)];
    if spec.spectral_start != 0 {
        let dest = usize::from(selectors[spec.components[0]].1);
        let slot = 4 + dest;
        // When a fixed table has single EOBs, cap runs at the first
        // missing length class so every shorter tail is representable.
        let limit = tables.ac[dest]
            .as_ref()
            .filter(|table| table.symbols.contains(&0))
            .and_then(|table| (1..15).find(|n| !table.symbols.contains(&(n << 4))))
            .map_or(0x7fff, |n| (1u16 << n) - 1);
        let mut run = EobRun::default();
        schedule::walk(header, planes, spec, restart, |_, values, rst| {
            if let Some(code) = rst {
                run.flush(slot, &mut emit);
                emit(Event::Restart(code));
            }
            let values = values.ok_or_else(invalid)?;
            let mut symbol = |s, v, bits: &[u8]| {
                if s == 0 {
                    run.blocks += 1;
                    run.corrections.extend_from_slice(bits);
                    // Match libjpeg's 1000-bit buffer, leaving space for
                    // the next block's 63 possible correction bits.
                    if run.blocks == limit || run.corrections.len() > 937 {
                        run.flush(slot, &mut emit);
                    }
                } else {
                    run.flush(slot, &mut emit);
                    emit(Event::Symbol(slot, s, v));
                    for &bit in bits {
                        emit(Event::Bit(bit));
                    }
                }
            };
            if first {
                ac(values, header.precision, band, low, &mut |_, s, v| {
                    symbol(s, v, &[])
                })?;
            } else {
                super::progressive::refine_ac(values, band, low, symbol);
            }
            Ok(())
        })?;
        run.flush(slot, &mut emit);
        return Ok(());
    }
    schedule::walk(header, planes, spec, restart, |component, values, rst| {
        if let Some(code) = rst {
            previous.fill(0);
            emit(Event::Restart(code));
        }
        let (d, a) = selectors[component];
        let slots = [usize::from(d), 4 + usize::from(a)];
        let mut symbol = |class: usize, s, v| emit(Event::Symbol(slots[class], s, v));
        let prediction = &mut previous[component];
        // Dummy blocks repeat the predictor with no AC values. An AC
        // scan is non-interleaved, so only DC or sequential can pad.
        let Some(values) = values else {
            if first {
                symbol(0, 0, 0);
                if spec.spectral_end != 0 {
                    symbol(1, 0, 0);
                }
            } else {
                emit(Event::Bit(0));
            }
            return Ok(());
        };
        if spec.spectral_end != 0 {
            block(values, prediction, header.precision, &mut symbol)
        } else if first {
            dc(values[0] >> low, prediction, header.precision, &mut symbol)
        } else {
            emit(Event::Bit(((values[0] >> low) & 1) as u8));
            Ok(())
        }
    })
}

pub(super) fn write_scans(
    out: &mut Vec<u8>,
    header: &Header,
    planes: &[DctPlane],
    scans: &[ScanSpec],
    mut restarts: schedule::Restarts,
    tables: &ComponentHuffman,
) -> Result<(), CodecError> {
    let selectors = if tables.selectors.is_empty() {
        &[(0, 0); 4][..planes.len()]
    } else {
        tables.selectors.as_slice()
    };
    if selectors.len() != planes.len() || selectors.iter().any(|&(d, a)| d > 3 || a > 3) {
        return Err(CodecError::InvalidData(
            "invalid JPEG Huffman selectors".into(),
        ));
    }
    let progressive = scans[0].spectral_end != 63;
    let group_size = if tables.optimize_per_scan {
        1
    } else {
        scans.len()
    };
    for scans in scans.chunks(group_size) {
        let mut counts = [[0u64; 256]; 8];
        for spec in scans {
            scan(
                header,
                planes,
                spec,
                restarts.interval(header, planes, spec),
                selectors,
                tables,
                |event| {
                    if let Event::Symbol(slot, symbol, _) = event {
                        counts[slot][usize::from(symbol)] += 1;
                    }
                },
            )?;
        }
        let start = out.len();
        let mut codes = [[(0, 0); 256]; 8];
        for (slot, fixed) in tables.dc.iter().chain(&tables.ac).enumerate() {
            let required = &counts[slot];
            if required.iter().all(|&count| count == 0) {
                continue;
            }
            let generated;
            let table = match fixed {
                Some(table) => table,
                None => {
                    generated = optimized::generate(required);
                    &generated
                }
            };
            codes[slot] = table.codes(slot >= 4, header.precision, progressive, required)?;
            if out.len() == start {
                out.extend([255, 196, 0, 0]);
            }
            out.push(((slot / 4) << 4 | (slot % 4)) as u8);
            out.extend(table.counts);
            out.extend_from_slice(&table.symbols);
        }
        // A DC refinement scan transmits only raw bits, so it has no DHT.
        if out.len() != start {
            let length = (out.len() - start - 2) as u16;
            out[start + 2..start + 4].copy_from_slice(&length.to_be_bytes());
        }
        for spec in scans {
            let restart = restarts.begin(out, header, planes, spec);
            schedule::sos(out, planes, spec, selectors);
            let mut bits = Bits::default();
            scan(
                header,
                planes,
                spec,
                restart,
                selectors,
                tables,
                |event| match event {
                    Event::Symbol(class, symbol, value) => {
                        bits.symbol(out, &codes[class], symbol, value)
                    }
                    Event::Bit(bit) => bits.put(out, bit.into(), 1),
                    Event::Restart(code) => {
                        bits.finish(out);
                        out.extend([255, code]);
                    }
                },
            )?;
            bits.finish(out);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_amplitudes_long_runs_and_category_limits() {
        for precision in [8, 12] {
            let mut b = [0; 64];
            b[0] = 1 - (1 << (precision + 3));
            b[63] = (1 << (precision + 2)) - 1;
            let mut events = Vec::new();
            block(&b, &mut 0, precision, &mut |c, s, v| events.push((c, s, v))).unwrap();
            assert_eq!(events[0], (0, precision + 3, b[0]));
            assert_eq!(events[1..4], [(1, 0xf0, 0); 3]);
            assert_eq!(events[4], (1, 0xe0 + precision + 2, b[63]));
            b[63] += 1;
            assert!(block(&b, &mut 0, precision, &mut |_, _, _| {}).is_err());
            b[63] = 0;
            b[0] -= 1;
            assert!(block(&b, &mut 0, precision, &mut |_, _, _| {}).is_err());
        }
    }
    #[test]
    fn stuffed_bytes_cross_code_boundaries() {
        let mut bits = Bits::default();
        let mut out = vec![];
        bits.put(&mut out, 7, 3);
        bits.put(&mut out, 0x1fff, 13);
        assert_eq!(out, [255, 0, 255, 0]);
    }
}
