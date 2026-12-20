//! Scan data parsing and writing for JPEG Lossless.
//!
//! Handles bit-level I/O with JPEG byte stuffing (0xFF -> 0xFF 0x00),
//! Huffman symbol decoding, DPCM predictor selection (1-7), and the
//! overall scan encode/decode loops.

#[cfg(any(feature = "encode", test))]
use std::io::Write;
use std::io::{self, Read};

#[path = "cornell.rs"]
mod cornell;

use crate::error::CodecError;
#[cfg(feature = "encode")]
use crate::huffman::categorize;
use crate::huffman::{extend, HuffmanTable};
#[cfg(all(test, feature = "encode"))]
use crate::Component;

// ---------------------------------------------------------------------------
// Bit reader (decoding)
// ---------------------------------------------------------------------------

/// Reads bits from a JPEG entropy-coded segment, handling byte stuffing.
pub(crate) struct BitReader<R> {
    reader: R,
    buf: u32,
    bits: u8,
    eof: bool,
    /// The most recent marker byte (the second byte of an `0xFF Mn` pair) that
    /// [`BitReader::fill`] stopped at without consuming as entropy data.  `fill`
    /// never silently skips a marker; it records it here and stops.  Restart
    /// handling ([`BitReader::read_restart`]) inspects and clears this.
    pending_marker: Option<u8>,
}

impl<R: Read> BitReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            buf: 0,
            bits: 0,
            eof: false,
            pending_marker: None,
        }
    }

    /// Fill the internal buffer up to at least 24 bits (or until EOF / marker).
    ///
    /// Stop at any marker and retain its code for restart or scan handling.
    /// A stuffed FF is data. T.81 B.1.1.2 allows fill bytes before markers.
    fn fill(&mut self) -> io::Result<()> {
        let mut byte = [0u8; 1];
        while self.bits < 24 && !self.eof {
            if self.reader.read(&mut byte)? == 0 {
                self.eof = true;
                break;
            }
            let value = byte[0];
            if value == 0xff {
                if self.reader.read(&mut byte)? == 0 {
                    self.eof = true;
                    break;
                }
                if byte[0] != 0 {
                    while byte[0] == 0xff {
                        self.reader.read_exact(&mut byte)?;
                    }
                    self.pending_marker = Some(byte[0]);
                    self.eof = true;
                    break;
                }
            }
            self.buf = (self.buf << 8) | u32::from(value);
            self.bits += 8;
        }
        Ok(())
    }

    /// Consume a restart marker at an interval boundary (T.81 H.1.1 / B.2.1).
    ///
    /// Discards any buffered bits back to a byte boundary, then requires the
    /// next marker in the stream to be `RSTn` with `n == expected_index`
    /// (`0xD0 + expected_index`).  The marker may already have been seen by
    /// [`BitReader::fill`] (in `pending_marker`) or still be unread in the
    /// underlying reader.  On success the reader is reset so decoding resumes
    /// with the following entropy segment.
    fn read_restart(&mut self, expected_index: u8) -> io::Result<()> {
        // Drop the partial byte's padding bits: restarts are always byte-aligned.
        self.buf = 0;
        self.bits = 0;

        let marker = match self.pending_marker.take() {
            Some(m) => m,
            None => {
                // fill() never reached the marker; read it directly.  Expect
                // 0xFF (skipping any 0xFF fill bytes) then the marker byte.
                let mut b = [0u8; 1];
                if self.reader.read(&mut b)? == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "expected restart marker (H.1.1), got end of scan data",
                    ));
                }
                if b[0] != 0xFF {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "expected restart marker prefix 0xFF (H.1.1)",
                    ));
                }
                // Skip 0xFF fill bytes, then take the marker code.
                loop {
                    if self.reader.read(&mut b)? == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "truncated restart marker (H.1.1)",
                        ));
                    }
                    if b[0] != 0xFF {
                        break;
                    }
                }
                b[0]
            }
        };

        if marker != 0xD0 + expected_index {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "restart marker out of order (H.1.1): expected 0x{:02X}, got 0x{:02X}",
                    0xD0 + expected_index,
                    marker
                ),
            ));
        }

        // Resume: the next entropy segment follows immediately.
        self.eof = false;
        Ok(())
    }

    // Discard entropy only up to the first marker. Reuse fill so byte
    // stuffing and marker fill bytes follow exactly the normal rules.
    fn seek_restart(&mut self) -> io::Result<bool> {
        while !self.eof {
            self.bits = 0;
            self.fill()?;
        }
        Ok(matches!(self.pending_marker, Some(0xd0..=0xd7)))
    }

    /// The marker byte `fill` last stopped at, if any (`0xFF Mn` -> `Mn`).
    fn pending_marker(&self) -> Option<u8> {
        self.pending_marker
    }

    /// True when no more real entropy bits are available: the buffer is empty
    /// and the underlying reader has reached EOF or stopped at a marker.
    ///
    /// Callers use this to turn a premature end of the entropy stream into an
    /// explicit truncation error instead of decoding fabricated SSSS=0 symbols.
    fn at_end(&mut self) -> io::Result<bool> {
        if self.bits == 0 && !self.eof {
            self.fill()?;
        }
        Ok(self.bits == 0 && self.eof)
    }

    /// Read exactly `n` bits (n <= 24).
    pub fn read_bits(&mut self, n: u8) -> io::Result<u32> {
        debug_assert!(n <= 24);
        if n == 0 {
            return Ok(0);
        }
        while self.bits < n {
            self.fill()?;
            if self.eof && self.bits < n {
                // T.81-conformant: the entropy stream ended before the requested
                // bits were available. Report truncation rather than fabricating
                // zero-padded (wrong) sample data.
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated entropy stream: not enough bits for value",
                ));
            }
        }
        self.bits -= n;
        let mask = (1u32 << n) - 1;
        Ok((self.buf >> self.bits) & mask)
    }

    /// Peek at the top `n` bits without consuming them.
    pub fn peek_bits(&mut self, n: u8) -> io::Result<u32> {
        debug_assert!(n <= 24);
        while self.bits < n {
            self.fill()?;
            if self.eof && self.bits < n {
                let have = self.buf & ((1 << self.bits) - 1);
                let missing = n - self.bits;
                return Ok(have << missing);
            }
        }
        let mask = (1u32 << n) - 1;
        Ok((self.buf >> (self.bits - n)) & mask)
    }

    /// Consume `n` bits that were previously peeked.
    pub fn consume_bits(&mut self, n: u8) {
        if self.bits >= n {
            self.bits -= n;
        } else {
            self.bits = 0;
        }
    }
}

// ---------------------------------------------------------------------------
// Bit writer (encoding)
// ---------------------------------------------------------------------------

/// Writes bits to a JPEG entropy-coded segment with byte stuffing.
#[cfg(any(feature = "encode", test))]
pub(crate) struct BitWriter<W> {
    writer: W,
    buf: u32,
    bits: u8,
}

#[cfg(any(feature = "encode", test))]
impl<W: Write> BitWriter<W> {
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            buf: 0,
            bits: 0,
        }
    }

    /// Write `n` bits (MSB-first) from the low `n` bits of `val`.
    pub fn write_bits(&mut self, val: u32, n: u8) -> io::Result<()> {
        let mask = if n >= 32 { u32::MAX } else { (1u32 << n) - 1 };
        self.buf = (self.buf << n) | (val & mask);
        self.bits += n;

        while self.bits >= 8 {
            self.bits -= 8;
            let byte_val = (self.buf >> self.bits) as u8;
            self.writer.write_all(&[byte_val])?;
            if byte_val == 0xFF {
                self.writer.write_all(&[0x00])?; // byte stuffing
            }
        }
        Ok(())
    }

    /// Pad the current partial byte with 1-bits to the next byte boundary and
    /// emit it (with byte stuffing), leaving the writer byte-aligned.
    ///
    /// T.81 B.1.1.5: entropy segments are padded with 1-bits.  A padded byte
    /// equal to `0xFF` is still followed by the `0x00` stuffing byte so a later
    /// marker cannot be misread out of the padding.  A no-op when already
    /// aligned, so it is safe to call before every restart marker.
    pub fn pad_and_align(&mut self) -> io::Result<()> {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            let padded = (self.buf << pad) | ((1u32 << pad) - 1);
            let byte_val = padded as u8;
            self.writer.write_all(&[byte_val])?;
            if byte_val == 0xFF {
                self.writer.write_all(&[0x00])?;
            }
            self.bits = 0;
            self.buf = 0;
        }
        Ok(())
    }

    /// Write a restart marker `RSTn` (`0xFF 0xD0+index`) at an interval
    /// boundary.  Pads/aligns first; the marker bytes are written raw (never
    /// byte-stuffed), matching [`BitReader::read_restart`].
    pub fn write_restart(&mut self, index: u8) -> io::Result<()> {
        self.pad_and_align()?;
        self.writer.write_all(&[0xFF, 0xD0 + index])?;
        Ok(())
    }

    /// Flush any remaining bits, padding with 1-bits to a byte boundary, and
    /// return the underlying writer.  Equivalent to [`BitWriter::pad_and_align`]
    /// followed by unwrapping the writer; preserves the end-of-scan bytes for
    /// streams without restarts.
    pub fn flush(mut self) -> io::Result<W> {
        self.pad_and_align()?;
        Ok(self.writer)
    }
}

// ---------------------------------------------------------------------------
// Huffman decode helper
// ---------------------------------------------------------------------------

/// Decode one Huffman symbol from the bit reader using `ht`.
pub(crate) fn decode_huffman<R: Read>(br: &mut BitReader<R>, ht: &HuffmanTable) -> io::Result<u8> {
    // A genuinely exhausted entropy stream must NOT be silently decoded as a run
    // of SSSS=0 symbols -- that fabricates a full-size but wrong image. Report
    // truncation instead (T.81-conformant strict decoding).
    if br.at_end()? {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated entropy stream: no data for Huffman symbol",
        ));
    }

    // Fast path: 8-bit lookup. This can resolve any code of length <= 8 even
    // when the buffer is short (peek zero-pads beyond EOF, and codes that
    // resolve within 8 bits are unaffected by the padding).
    let peek = br.peek_bits(8)? as u8;
    if let Some((size, value)) = ht.fast_lookup(peek) {
        // A match that consumed more bits than are actually buffered at EOF
        // relied on zero-padding past the end of the data: that is truncation.
        if br.eof && size > br.bits {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated entropy stream: Huffman code past end of data",
            ));
        }
        br.consume_bits(size);
        return Ok(value);
    }

    // Slow path: decode bit by bit (codes 9..=16 bits, e.g. the SSSS=16 code).
    // `read_bits` errors if the stream is exhausted before the code completes.
    let mut code: u16 = 0;
    for size in 1..=16u8 {
        let bit = br.read_bits(1)?;
        code = (code << 1) | (bit as u16);
        if let Some(value) = ht.decode_slow(code, size) {
            return Ok(value);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid Huffman code: 16 bits without match",
    ))
}

// ---------------------------------------------------------------------------
// Predictor
// ---------------------------------------------------------------------------

/// Compute the predicted pixel value using one of the 7 DPCM predictors.
///
/// Arguments:
/// - `curr_row`: current row decoded so far (index < x are valid)
/// - `prev_row`: previous row (fully decoded)
/// - `x`: column coordinate
/// - `first_line`: whether this row is a "first line" for prediction -- true for
///   the top row of the image (y == 0) AND for the first row after a restart
///   marker (T.81 H.1.2.1: prediction restarts exactly as at scan start)
/// - `predictor`: predictor selection (1-7)
/// - `precision`: bits per sample
///
/// Special cases:
/// - first line, first column: predicts 2^(precision-1)
/// - first line: always uses Ra (left neighbor)
/// - first column: always uses Rb (above neighbor)
pub(crate) fn predict(
    curr_row: &[i32],
    prev_row: &[i32],
    x: usize,
    first_line: bool,
    predictor: u8,
    precision: u8,
) -> i32 {
    let ra = if x > 0 { curr_row[x - 1] } else { 0 };
    let rb = if !first_line { prev_row[x] } else { 0 };
    let rc = if x > 0 && !first_line {
        prev_row[x - 1]
    } else {
        0
    };

    if first_line && x == 0 {
        return 1i32 << (precision - 1);
    }
    if first_line {
        return ra;
    }
    if x == 0 {
        return rb;
    }

    match predictor {
        0 => 0,
        1 => ra,
        2 => rb,
        3 => rc,
        4 => ra + rb - rc,
        5 => ra + ((rb - rc) >> 1),
        6 => rb + ((ra - rc) >> 1),
        7 => (ra + rb) / 2,
        _ => ra,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub width: usize,
    pub height: usize,
    h: usize,
    v: usize,
}

pub(crate) fn grids(
    width: usize,
    height: usize,
    sampling: &[(u8, u8)],
) -> Result<Vec<Grid>, CodecError> {
    if sampling.is_empty()
        || sampling
            .iter()
            .any(|&(h, v)| !(1..=4).contains(&h) || !(1..=4).contains(&v))
    {
        return Err(CodecError::InvalidData(
            "invalid JPEG sampling factors".into(),
        ));
    }
    let max_h = sampling.iter().map(|s| s.0 as usize).max().unwrap();
    let max_v = sampling.iter().map(|s| s.1 as usize).max().unwrap();
    Ok(sampling
        .iter()
        .map(|&(h, v)| {
            let (h, v) = (h as usize, v as usize);
            Grid {
                width: (width * h).div_ceil(max_h),
                height: (height * v).div_ceil(max_v),
                h,
                v,
            }
        })
        .collect())
}

/// T.81 A.2. A single-component scan always codes one sample per MCU.
/// A multi-component scan groups H x V samples per participating component.
pub(crate) struct Layout {
    pub columns: usize,
    rows: usize,
    blocks: Vec<(usize, Grid)>,
}

impl Layout {
    pub fn new(grids: &[Grid], channels: impl Iterator<Item = usize>) -> Result<Self, CodecError> {
        let mut blocks: Vec<_> = channels.map(|c| (c, grids[c])).collect();
        if blocks.len() == 1 {
            blocks[0].1.h = 1;
            blocks[0].1.v = 1;
        }
        if !(1..=4).contains(&blocks.len())
            || blocks.iter().map(|(_, g)| g.h * g.v).sum::<usize>() > 10
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG lossless MCU size".into(),
            ));
        }
        let g = blocks[0].1;
        Ok(Self {
            columns: g.width.div_ceil(g.h),
            rows: g.height.div_ceil(g.v),
            blocks,
        })
    }

    // Each component needs the preceding line plus the V lines being
    // reconstructed across the current MCU row. A restart resets only the
    // first of those lines, even when V is greater than one (H.1.2.1).
    fn walk(
        &self,
        precision: u8,
        predictor: u8,
        restart_rows: usize,
        predictor_overflow: bool,
        mut sample: impl FnMut(usize, usize, usize, bool, i32, Option<u8>) -> io::Result<i32>,
    ) -> io::Result<()> {
        let mut lines: Vec<_> = self
            .blocks
            .iter()
            .map(|(_, g)| vec![vec![0; self.columns * g.h]; g.v + 1])
            .collect();
        let mut rst = 0;
        for row in 0..self.rows {
            let first = row == 0 || (restart_rows != 0 && row % restart_rows == 0);
            let mut marker = None;
            if first && row != 0 {
                marker = Some(rst);
                rst = (rst + 1) % 8;
            }
            for col in 0..self.columns {
                for (slot, &(channel, g)) in self.blocks.iter().enumerate() {
                    let rows = &mut lines[slot];
                    for dy in 0..g.v {
                        let y = row * g.v + dy;
                        for dx in 0..g.h {
                            let x = col * g.h + dx;
                            let pred = if predictor_overflow
                                && matches!(predictor, 4..=7)
                                && x != 0
                                && !(first && dy == 0)
                            {
                                crate::legacy_predict::predict(
                                    rows[dy + 1][x - 1] as u16,
                                    rows[dy][x] as u16,
                                    rows[dy][x - 1] as u16,
                                    predictor,
                                )
                            } else {
                                predict(
                                    &rows[dy + 1],
                                    &rows[dy],
                                    x,
                                    first && dy == 0,
                                    predictor,
                                    precision,
                                )
                            };
                            // Replicate the edge for encoding. Decoding consumes
                            // every padded sample but stores only the real ones.
                            let index = y.min(g.height - 1) * g.width + x.min(g.width - 1);
                            rows[dy + 1][x] = sample(
                                slot,
                                channel,
                                index,
                                x < g.width && y < g.height,
                                pred,
                                marker.take(),
                            )?;
                        }
                    }
                }
            }
            for rows in &mut lines {
                let last = rows.len() - 1;
                rows.swap(0, last);
            }
        }
        Ok(())
    }
}

fn read_difference<R: Read>(
    br: &mut BitReader<R>,
    ht: &HuffmanTable,
    precision: u8,
    predictor: u8,
    restart_interval: usize,
) -> io::Result<i32> {
    let category = match decode_huffman(br, ht) {
        Err(e)
            if e.kind() == io::ErrorKind::UnexpectedEof
                && restart_interval == 0
                && matches!(br.pending_marker(), Some(0xd0..=0xd7)) =>
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected restart marker without DRI (H.1.1)",
            ));
        }
        result => result?,
    };
    match category {
        0 => Ok(0),
        1..=15 => Ok(extend(br.read_bits(category)?, category)),
        // Category 16 has no appended bits. Predictors 4–6 may overshoot
        // the sample range even at 15-bit precision (T.81 H.1.2.2).
        16 if precision == 16 || (precision == 15 && matches!(predictor, 4..=6)) => Ok(32768),
        16 => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("SSSS category 16 impossible for predictor {predictor} at P' = {precision}"),
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("SSSS category {category} out of range (T.81 allows 0..=16)"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_components<R: Read>(
    reader: R,
    mut store: impl FnMut(usize, usize, u16),
    tables: &[&HuffmanTable],
    layout: &Layout,
    precision: u8,
    predictor: u8,
    point_transform: u8,
    restart_interval: usize,
    options: crate::DecodeOptions,
    mut incomplete: Option<&mut bool>,
) -> io::Result<Option<u8>> {
    let p_prime = precision - point_transform;
    let max_val: i32 = (1i32 << p_prime) - 1;
    let mut br = BitReader::new(reader);
    let restart_rows = restart_interval / layout.columns;
    let mut restarts_left = (layout.rows - 1).checked_div(restart_rows).unwrap_or(0);
    let mut skipping = false;
    layout.walk(
        p_prime,
        predictor,
        restart_rows,
        options.predictor_overflow && p_prime == 16,
        |slot, channel, index, valid, pred, marker| {
            if let Some(rst) = marker {
                // Ordering errors remain fatal even in preview mode.
                br.read_restart(rst)?;
                restarts_left -= 1;
                skipping = false;
            }
            if skipping {
                return Ok(0);
            }
            let ht = tables[slot];
            let diff = if options.cornell && p_prime == 16 {
                cornell::read_difference(&mut br, ht, p_prime, predictor, restart_interval)
            } else {
                read_difference(&mut br, ht, p_prime, predictor, restart_interval)
            };
            let diff = match diff {
                Ok(value) => value,
                Err(error) => {
                    if let Some(flag) = incomplete.as_deref_mut() {
                        if restarts_left != 0
                            && matches!(
                                error.kind(),
                                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                            )
                            && br.seek_restart()?
                        {
                            // Walk the remaining MCU slots without publishing
                            // samples. The next restart resets prediction.
                            *flag = true;
                            skipping = true;
                            return Ok(0);
                        }
                    }
                    return Err(error);
                }
            };
            let val = (pred + diff) & max_val;
            if valid {
                store(channel, index, (val << point_transform) as u16);
            }
            Ok(val)
        },
    )?;
    // Without a DRI a restart marker is illegal (H.1.1): if the entropy reader
    // stopped on an RSTn while none was expected, reject the stream.
    if restart_interval == 0 {
        if let Some(m) = br.pending_marker() {
            if (0xD0..=0xD7).contains(&m) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected restart marker without DRI (H.1.1)",
                ));
            }
        }
    }

    if br.bits >= 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unconsumed entropy bytes after scan",
        ));
    }
    Ok(br.pending_marker())
}

// ---------------------------------------------------------------------------
// Scan encode
// ---------------------------------------------------------------------------

/// Both passes must visit the same samples, including replicated edges,
/// and reset prediction at the same restart boundaries.
#[cfg(feature = "encode")]
fn differences(
    pixel: impl Fn(usize, usize) -> u16,
    layout: &Layout,
    precision: u8,
    opts: &crate::ScanSpec,
    mut emit: impl FnMut(usize, Option<u8>, u8, i32) -> io::Result<()>,
) -> io::Result<()> {
    layout.walk(
        precision - opts.point_transform,
        opts.predictor,
        opts.restart_interval_rows as usize,
        false,
        |slot, channel, index, _, pred, marker| {
            let val = i32::from(pixel(channel, index) >> opts.point_transform);
            // Annex H uses 16-bit modular differences even at lower precision.
            let diff = i32::from((val - pred) as i16);
            emit(slot, marker, categorize(diff), diff)?;
            Ok(val)
        },
    )
}

#[cfg(feature = "encode")]
pub(crate) fn histograms(
    pixel: impl Fn(usize, usize) -> u16,
    layout: &Layout,
    precision: u8,
    opts: &crate::ScanSpec,
) -> io::Result<Vec<crate::huffman::Histogram>> {
    let mut counts = vec![[0; 17]; layout.blocks.len()];
    differences(pixel, layout, precision, opts, |slot, _, category, _| {
        counts[slot][category as usize] += 1;
        Ok(())
    })?;
    Ok(counts)
}

#[cfg(feature = "encode")]
pub(crate) fn encode_components<W: Write>(
    writer: W,
    tables: [Option<&HuffmanTable>; 4],
    selectors: &[u8; 4],
    pixel: impl Fn(usize, usize) -> u16,
    layout: &Layout,
    precision: u8,
    opts: &crate::ScanSpec,
) -> io::Result<()> {
    // Direct category lookup avoids searching HUFFVAL for every sample.
    let mut codes = [[(0u16, 0u8); 17]; 4];
    for (dest, table) in codes.iter_mut().zip(tables) {
        let Some(table) = table else { continue };
        for (i, &category) in table.values.iter().enumerate() {
            if let Some(entry) = dest.get_mut(category as usize) {
                *entry = (table.codes[i], table.sizes[i]);
            }
        }
    }
    let mut bw = BitWriter::new(writer);
    differences(
        pixel,
        layout,
        precision,
        opts,
        |slot, marker, category, diff| {
            if let Some(rst) = marker {
                bw.write_restart(rst)?;
            }
            let id = usize::from(selectors[slot]);
            let (code, size) = codes[id][category as usize];
            debug_assert_ne!(size, 0);
            bw.write_bits(u32::from(code), size)?;
            // T.81 H.1.2.2: category 16 has no appended bits.
            if (1..16).contains(&category) {
                let additional = if diff < 0 {
                    diff + (1 << category) - 1
                } else {
                    diff
                };
                bw.write_bits(additional as u32, category)?;
            }
            Ok(())
        },
    )?;
    bw.flush().map(|_| ())
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    #[allow(clippy::too_many_arguments)]
    fn encode_scan<W: Write>(
        w: W,
        ht: &HuffmanTable,
        pixels: &[u16],
        width: usize,
        height: usize,
        precision: u8,
        predictor: u8,
        pt: u8,
        rows: usize,
    ) -> io::Result<()> {
        let grid = grids(width, height, &[(1, 1)]).unwrap();
        let layout = Layout::new(&grid, 0..1).unwrap();
        let opts = crate::ScanSpec {
            components: vec![0],
            predictor,
            point_transform: pt,
            restart_interval_rows: rows as u16,
        };
        encode_components(
            w,
            [Some(ht), None, None, None],
            &[0; 4],
            |_, i| pixels[i],
            &layout,
            precision,
            &opts,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn decode_scan<R: Read>(
        r: R,
        ht: &HuffmanTable,
        width: usize,
        height: usize,
        precision: u8,
        predictor: u8,
        pt: u8,
        interval: usize,
    ) -> io::Result<Vec<u16>> {
        let mut planes = [Component {
            id: 1,
            sampling: (1, 1),
            samples: vec![0; width * height],
        }];
        let grid = grids(width, height, &[(1, 1)]).unwrap();
        let layout = Layout::new(&grid, 0..1).unwrap();
        decode_components(
            r,
            |c, i, v| planes[c].samples[i] = v,
            &[ht],
            &layout,
            precision,
            predictor,
            pt,
            interval,
            crate::DecodeOptions::default(),
            None,
        )?;
        Ok(std::mem::take(&mut planes[0].samples))
    }

    use super::*;

    // -----------------------------------------------------------------------
    // Predictor tests
    // -----------------------------------------------------------------------

    #[test]
    fn predict_first_pixel() {
        let curr = vec![0i32; 4];
        let prev = vec![0i32; 4];
        // First pixel predicts 2^(p-1)
        assert_eq!(predict(&curr, &prev, 0, true, 1, 8), 128);
        assert_eq!(predict(&curr, &prev, 0, true, 1, 16), 32768);
    }

    #[test]
    fn predict_first_row_uses_left() {
        let curr = vec![100i32, 0, 0, 0];
        let prev = vec![0i32; 4];
        // Regardless of predictor, first row uses Ra (left)
        for predictor in 1..=7u8 {
            assert_eq!(predict(&curr, &prev, 1, true, predictor, 8), 100);
        }
    }

    #[test]
    fn predict_first_col_uses_above() {
        let curr = vec![0i32; 4];
        let prev = vec![200i32, 0, 0, 0];
        // Regardless of predictor, first column uses Rb (above)
        for predictor in 1..=7u8 {
            assert_eq!(predict(&curr, &prev, 0, false, predictor, 8), 200);
        }
    }

    #[test]
    fn predict_all_seven() {
        // Interior pixel: Ra=10, Rb=20, Rc=5
        let curr = vec![10i32, 0];
        let prev = vec![5i32, 20];
        let x = 1;
        let first_line = false;

        assert_eq!(predict(&curr, &prev, x, first_line, 1, 8), 10); // Ra
        assert_eq!(predict(&curr, &prev, x, first_line, 2, 8), 20); // Rb
        assert_eq!(predict(&curr, &prev, x, first_line, 3, 8), 5); // Rc
        assert_eq!(predict(&curr, &prev, x, first_line, 4, 8), 25); // Ra+Rb-Rc
        assert_eq!(predict(&curr, &prev, x, first_line, 5, 8), 17); // Ra+(Rb-Rc)/2 = 10+7 (int div)
        assert_eq!(predict(&curr, &prev, x, first_line, 6, 8), 22); // Rb+(Ra-Rc)/2 = 20+2 (int div)
        assert_eq!(predict(&curr, &prev, x, first_line, 7, 8), 15); // (Ra+Rb)/2
    }

    // -----------------------------------------------------------------------
    // BitWriter / BitReader roundtrip
    // -----------------------------------------------------------------------

    #[test]
    fn bit_writer_reader_roundtrip() {
        let mut buf = Vec::new();
        {
            let mut bw = BitWriter::new(&mut buf);
            bw.write_bits(0b101, 3).unwrap();
            bw.write_bits(0b1100, 4).unwrap();
            bw.write_bits(0b1, 1).unwrap(); // byte boundary: 0b10111001 = 0xB9
            bw.write_bits(0xFF, 8).unwrap(); // should be byte-stuffed
            bw.flush().unwrap();
        }

        let mut br = BitReader::new(&buf[..]);
        assert_eq!(br.read_bits(3).unwrap(), 0b101);
        assert_eq!(br.read_bits(4).unwrap(), 0b1100);
        assert_eq!(br.read_bits(1).unwrap(), 0b1);
        assert_eq!(br.read_bits(8).unwrap(), 0xFF);
    }

    #[test]
    fn bit_writer_byte_stuffing() {
        let mut buf = Vec::new();
        {
            let mut bw = BitWriter::new(&mut buf);
            bw.write_bits(0xFF, 8).unwrap();
            bw.flush().unwrap();
        }
        // Should contain 0xFF 0x00 (stuffed) then padding byte
        assert!(buf.len() >= 2);
        assert_eq!(buf[0], 0xFF);
        assert_eq!(buf[1], 0x00);
    }

    // -----------------------------------------------------------------------
    // Scan encode/decode roundtrip
    // -----------------------------------------------------------------------

    #[test]
    fn scan_roundtrip_small_8bit() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![100, 102, 104, 103, 101, 105, 108, 107, 106];
        let (w, h) = (3, 3);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 8, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 8, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_16bit() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![1000, 1002, 1005, 1003, 1001, 1006, 1010, 1008, 1007];
        let (w, h) = (3, 3);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_all_predictors() {
        let ht = crate::huffman::build_default_table();
        // A 4x4 image with varying values to exercise all neighbors
        let pixels: Vec<u16> = vec![
            100, 105, 110, 108, 102, 107, 112, 109, 104, 108, 115, 111, 103, 106, 113, 110,
        ];
        let (w, h) = (4, 4);

        for predictor in 1..=7u8 {
            let mut encoded = Vec::new();
            encode_scan(&mut encoded, &ht, &pixels, w, h, 16, predictor, 0, 0).unwrap();

            let decoded = decode_scan(&encoded[..], &ht, w, h, 16, predictor, 0, 0).unwrap();
            assert_eq!(
                decoded, pixels,
                "roundtrip failed for predictor {predictor}"
            );
        }
    }

    #[test]
    fn scan_roundtrip_constant_image() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![42; 16];
        let (w, h) = (4, 4);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_max_values() {
        let ht = crate::huffman::build_default_table();
        // 16-bit max values
        let pixels: Vec<u16> = vec![65535, 0, 65535, 0];
        let (w, h) = (2, 2);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_single_pixel() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![12345];
        let (w, h) = (1, 1);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_single_row() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = (0..100).collect();
        let (w, h) = (100, 1);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_roundtrip_single_column() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = (0..100).collect();
        let (w, h) = (1, 100);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    // -----------------------------------------------------------------------
    // SSSS = 16 special case (T.81 H.1.2.2 / Table H.2): the modular
    // difference 32768 is coded as category 16 with NO appended bits.
    // -----------------------------------------------------------------------

    #[test]
    fn ssss16_emits_no_appended_bits_exact_vector() {
        // A 1x1, 16-bit image whose only sample is 0.  The first-pixel
        // prediction is 2^15 = 32768, so DIFF = (0 - 32768) mod 65536 = 32768,
        // mapped to the signed value -32768 => category 16.
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![0];

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, 1, 1, 16, 1, 0, 0).unwrap();

        // The default table's category-16 code is 14 bits (0b11111111111110).
        // With no appended bits, flushing pads the trailing 6 bits with 1s.
        // The first byte is 0xFF, which the byte-stuffer follows with 0x00,
        // then the padded final byte 0xFB.  Had the (buggy) 16 appended bits
        // been written, the payload would have been 30 bits => 4 bytes.
        assert_eq!(
            encoded,
            vec![0xFF, 0x00, 0xFB],
            "category-16 code must carry no appended bits"
        );

        // And it must decode back to the original sample.
        let decoded = decode_scan(&encoded[..], &ht, 1, 1, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    /// Predictor 1 requires 16-bit precision for SSSS=16. The same entropy carrying a
    /// category-16 code, decoded as a lower-precision (P' < 16) stream, must be
    /// rejected instead of masking the 32768 difference into a wrong sample.
    #[test]
    fn ssss16_rejected_below_full_precision() {
        let ht = crate::huffman::build_default_table();
        // A 16-bit sample of 0 encodes as the category-16 code (DIFF = -32768).
        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &[0u16], 1, 1, 16, 1, 0, 0).unwrap();

        // Decode the identical entropy as an 8-bit (P' = 8) stream: must error.
        let res = decode_scan(&encoded[..], &ht, 1, 1, 8, 1, 0, 0);
        assert!(res.is_err(), "SSSS=16 at P' < 16 must be rejected");
    }

    #[test]
    fn ssss16_roundtrip_boundary_values() {
        // Values that force the -32768 modular difference at various positions.
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![0, 32768, 65535, 32767, 0, 32768];
        let (w, h) = (3, 2);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 16, 1, 0, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 16, 1, 0, 0).unwrap();
        assert_eq!(decoded, pixels);
    }

    // -----------------------------------------------------------------------
    // Point transform: reduced-domain (P' = P - Pt) round-trips.
    // -----------------------------------------------------------------------

    #[test]
    fn scan_point_transform_reduced_domain() {
        let ht = crate::huffman::build_default_table();
        // 12-bit-ish values; Pt=2 keeps only the top 10 bits (P' = 10).
        let pixels: Vec<u16> = vec![0, 4, 8, 12, 2044, 4092, 100, 2048, 4000];
        let (w, h) = (3, 3);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 12, 1, 2, 0).unwrap();

        let decoded = decode_scan(&encoded[..], &ht, w, h, 12, 1, 2, 0).unwrap();
        // Decoded values equal (orig >> 2) << 2.
        let expected: Vec<u16> = pixels.iter().map(|&p| (p >> 2) << 2).collect();
        assert_eq!(decoded, expected);
    }

    // -----------------------------------------------------------------------
    // Restart intervals (J4): low-level encode_scan / decode_scan symmetry.
    // -----------------------------------------------------------------------

    #[test]
    fn scan_restart_roundtrip_and_reset() {
        let ht = crate::huffman::build_default_table();
        // 2 columns, 4 rows; predictor 2 (Rb, above) makes vertical prediction
        // load-bearing, so a failed restart reset would corrupt the output.
        let pixels: Vec<u16> = vec![10, 250, 240, 5, 128, 200, 7, 190];
        let (w, h) = (2usize, 4usize);

        for rows in 1..=h {
            let mut encoded = Vec::new();
            encode_scan(&mut encoded, &ht, &pixels, w, h, 8, 2, 0, rows).unwrap();
            let decoded = decode_scan(&encoded[..], &ht, w, h, 8, 2, 0, w * rows).unwrap();
            assert_eq!(decoded, pixels, "restart roundtrip failed for rows={rows}");
        }
    }

    #[test]
    fn scan_restart_first_sample_predicts_half_range() {
        // A 1x2 image with restart after row 0.  The restart row (row 1) is a
        // "first line": its first (only) sample is predicted 2^(P'-1)=128, NOT
        // from row 0.  Verify by decoding the restart-encoded stream (reset) and
        // confirming the reconstruction of an arbitrary row-1 value is exact.
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![250, 3]; // strong jump across the restart
        let (w, h) = (1usize, 2usize);

        let mut encoded = Vec::new();
        encode_scan(&mut encoded, &ht, &pixels, w, h, 8, 1, 0, 1).unwrap();
        // A RST0 marker must separate the two single-sample rows.
        assert!(
            encoded.windows(2).any(|x| x[0] == 0xFF && x[1] == 0xD0),
            "RST0 marker expected between rows"
        );
        let decoded = decode_scan(&encoded[..], &ht, w, h, 8, 1, 0, 1).unwrap();
        assert_eq!(decoded, pixels);
    }

    #[test]
    fn scan_point_transform_property_all_predictors() {
        let ht = crate::huffman::build_default_table();
        let pixels: Vec<u16> = vec![
            1000, 1005, 1010, 1008, 1002, 1007, 1012, 1009, 1004, 1008, 1015, 1011, 1003, 1006,
            1013, 1010,
        ];
        let (w, h) = (4, 4);
        for predictor in 1..=7u8 {
            for &pt in &[0u8, 2u8] {
                let mut encoded = Vec::new();
                encode_scan(&mut encoded, &ht, &pixels, w, h, 12, predictor, pt, 0).unwrap();
                let decoded = decode_scan(&encoded[..], &ht, w, h, 12, predictor, pt, 0).unwrap();
                let expected: Vec<u16> = pixels.iter().map(|&p| (p >> pt) << pt).collect();
                assert_eq!(
                    decoded, expected,
                    "point-transform property failed for predictor {predictor}, pt {pt}"
                );
            }
        }
    }
}
