//! EBCOT (Embedded Block Coding with Optimal Truncation) -- ITU-T T.800 Annex D.
//!
//! Tier-1 coder for quantized or reversible code-blocks. A single
//! shared [`Tier1`] state machine drives BOTH encoding and decoding: the scan
//! order, flag grid, and all context-formation logic (zero-coding,
//! sign-coding, magnitude-refinement) are written exactly once and dispatch to
//! the MQ or raw coder through one `code()` primitive.
//!
//! Coding is organized in 4-row stripes (Figure D.2). Within a stripe the scan
//! visits every column left-to-right and, within a column, every row
//! top-to-bottom. Each bit-plane is coded with up to three passes:
//! significance propagation (SPP, D.3.1), magnitude refinement (MRP, D.3.3),
//! and cleanup (CU, D.4) with run-length mode. The most-significant bit-plane
//! carries a cleanup pass only, giving `num_passes = 3*nb - 2` where `nb` is
//! the number of magnitude bit-planes.

use crate::error::CodecError;
use crate::geometry::BandKind;
use crate::mq::{
    setup_default_contexts, MqDecoder, MqEncoder, MqState, CTX_MR_START, CTX_RUN_LENGTH,
    CTX_SC_START, CTX_UNIFORM, CTX_ZC_START,
};
use crate::packet::{PacketBitReader, PacketBitWriter};
use crate::CodeBlockStyle;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

impl CodeBlockStyle {
    fn raw(self, pass: u32) -> bool {
        self.bypass && pass >= 10 && pass % 3 != 0
    }

    pub(crate) fn starts_segment(self, pass: u32) -> bool {
        pass == 0 || self.terminate_each_pass || (self.bypass && pass >= 10 && pass % 3 != 2)
    }

    /// Ranges of passes in each codeword segment contributed by a packet.
    pub(crate) fn segments(
        self,
        first: u32,
        count: u32,
        ht: bool,
    ) -> impl Iterator<Item = std::ops::Range<u32>> {
        let mut start = first;
        let end = first + count;
        std::iter::from_fn(move || {
            if start == end {
                return None;
            }
            let from = start;
            start += 1;
            while start < end && (!ht || start % 3 == 2) && !self.starts_segment(start) {
                start += 1;
            }
            Some(from..start)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(any(feature = "encode", test))]
pub struct CodedBlock {
    /// If set, contribute all passes in this layer instead of splitting by bit plane.
    pub whole_layer: Option<usize>,
    pub mixed_ht: bool,
    pub data: Vec<u8>,
    /// (passes, bytes) for each codeword segment.
    pub segments: Vec<(u32, usize)>,
    /// Cumulative byte counts after each cleanup pass, MSB first.
    pub plane_ends: Vec<usize>,
    /// Total number of coding passes emitted (`3*num_bitplanes - 2`, or 0).
    pub num_passes: u32,
    /// Number of magnitude bit-planes (0 for an all-zero block).
    pub num_bitplanes: u32,
}

/// Encode a single code-block of signed subband samples.
///
/// `coeffs` holds `w * h` samples in row-major order. Sign-magnitude coding is
/// internal. An all-zero block produces no passes or segments.
#[cfg(any(feature = "encode", test))]
pub fn encode_code_block(
    coeffs: &[i128],
    w: usize,
    h: usize,
    band: BandKind,
    style: CodeBlockStyle,
    layered: bool,
) -> CodedBlock {
    debug_assert_eq!(coeffs.len(), w * h, "coeffs length must equal w*h");

    let max_mag = coeffs.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    if max_mag == 0 {
        return CodedBlock {
            whole_layer: None,
            mixed_ht: false,
            data: Vec::new(),
            segments: Vec::new(),
            plane_ends: Vec::new(),
            num_passes: 0,
            num_bitplanes: 0,
        };
    }
    let nb = u128::BITS - max_mag.leading_zeros();

    let mut t = Tier1::new(Mq::Enc(MqEncoder::new()), w, h, band, style);
    // Pre-populate magnitudes and sign flags. `sc_context` only ever consults
    // the SIGN of a *significant* neighbour, and a neighbour's sign is coded at
    // the exact moment it becomes significant, so pre-seeding every negative
    // sample's SIGN bit is safe and matches what the decoder reconstructs.
    for y in 0..h {
        for x in 0..w {
            let v = coeffs[y * w + x];
            t.mag[y * w + x] = v.unsigned_abs();
            if v < 0 {
                let idx = t.flags.idx(x, y);
                t.flags.set(idx, SIGN);
            }
        }
    }

    let passes = 3 * nb - 2;
    let mut data = Vec::new();
    let mut segments = Vec::new();
    let mut plane_ends = Vec::new();
    for range in style.segments(0, passes, false) {
        let first_plane = plane_ends.len();
        let end = range.end;
        if style.raw(range.start) {
            t.mq = Mq::RawEnc(PacketBitWriter::new());
        } else if range.start != 0 {
            if let Mq::Enc(encoder) = &mut t.mq {
                encoder.reset();
            } else {
                t.mq = Mq::Enc(MqEncoder::new());
            }
        }
        let count = range.len() as u32;
        for pass in range {
            t.pass(pass, nb);
            if layered && pass % 3 == 0 {
                // Only cleanup passes end a bit plane. They always use MQ.
                let Mq::Enc(coder) = &t.mq else {
                    unreachable!()
                };
                plane_ends.push(data.len() + coder.prefix_len());
            }
        }
        let start = data.len();
        t.finish_encoder(&mut data);
        segments.push((count, data.len() - start));
        if layered {
            // Never spill into the next codeword or end a prefix on FF.
            // A terminated cleanup pass contributes the whole segment.
            if (end - 1) % 3 == 0 {
                *plane_ends.last_mut().unwrap() = data.len();
            }
            for offset in &mut plane_ends[first_plane..] {
                *offset = (*offset).min(data.len());
                if *offset > start && data[*offset - 1] == 0xff {
                    *offset -= 1;
                }
            }
        }
    }
    CodedBlock {
        whole_layer: None,
        mixed_ht: false,
        data,
        segments,
        plane_ends,
        num_passes: passes,
        num_bitplanes: nb,
    }
}

pub struct BlockInput<'a> {
    pub concealed_blocks: Option<&'a std::sync::atomic::AtomicUsize>,
    /// HT cleanup needs the original band magnitude budget as well as the
    /// remaining planes after subtracting the zero-bit-plane tag.
    #[cfg(feature = "htj2k")]
    pub ht_mb: Option<u32>,
    pub bytes: std::borrow::Cow<'a, [u8]>,
    pub segments: Vec<(u32, usize)>,
    pub planes: u32,
    pub roi: u8,
    pub passes: u32,
    pub style: CodeBlockStyle,
}

/// Decode a single code-block back into signed subband samples.
///
/// `num_bitplanes` and `num_passes` come from the tier-2 packet header. Our
/// encoder always emits all `3*nb - 2` passes, but the decoder honours any
/// prefix `1..=3*nb-2` (tier-2 truncation) and never panics on malformed input:
/// the MQ decoder feeds synthetic 1-bits past end-of-data.
pub fn decode_code_block_with<T: Default + Copy>(
    block: &BlockInput<'_>,
    w: usize,
    h: usize,
    band: BandKind,
    magnitude_bits: u32,
    reconstruct: impl Fn(i64, bool) -> T,
) -> Result<Vec<T>, CodecError> {
    #[cfg(feature = "htj2k")]
    if let Some(mb) = block.ht_mb {
        return crate::ht::decode(block, w, h, mb, magnitude_bits, reconstruct);
    }
    let (num_bitplanes, num_passes) = (block.planes, block.passes);
    if num_bitplanes == 0 {
        if num_passes != 0 {
            return Err(CodecError::InvalidData(
                "num_bitplanes == 0 but num_passes != 0".into(),
            ));
        }
        return Ok(vec![T::default(); w * h]);
    }

    let nb = num_bitplanes;
    // Five exponent bits and three guard bits allow Mb up to 37.
    // Maxshift can raise the coded width to 74 before realignment.
    if nb > 74 || nb > magnitude_bits + u32::from(block.roi) {
        return Err(CodecError::InvalidData(
            "coefficient bit-plane count exceeds supported range".into(),
        ));
    }
    let max_passes = 3 * nb - 2;
    if num_passes == 0 || num_passes > max_passes {
        return Err(CodecError::InvalidData(format!(
            "num_passes {num_passes} out of range 1..={max_passes} for num_bitplanes {nb}"
        )));
    }

    let mut t = Tier1::new(Mq::Dec(MqDecoder::new(&[])), w, h, band, block.style);
    let mut data = block.bytes.as_ref();
    let mut done = 0;
    for &(count, len) in &block.segments {
        let (segment, rest) = data.split_at(len);
        data = rest;
        t.mq = if block.style.raw(done) {
            Mq::RawDec(PacketBitReader::new(segment))
        } else {
            Mq::Dec(MqDecoder::new(segment))
        };
        for pass in done..done + count {
            if !t.pass(pass, nb) {
                if let Some(count) = block.concealed_blocks {
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(vec![T::default(); w * h]);
                }
                return Err(CodecError::InvalidData(
                    "invalid code-block segmentation symbol".into(),
                ));
            }
        }
        done += count;
    }
    debug_assert_eq!(done, num_passes);

    // A packet can omit trailing passes. Reconstruct significant coefficients
    // at the midpoint of the remaining interval, not its lower edge. Each
    // magnitude-refinement pass (pass count divisible by 3) resolves one bit.
    let missing = nb - 1 - num_passes / 3;
    let mut out = vec![T::default(); w * h];
    for y in 0..h {
        for x in 0..w {
            let ci = y * w + x;
            let idx = t.flags.idx(x, y);
            let mut m = t.mag[ci];
            // If the last pass was propagation, newly significant samples
            // already have the bit that older samples still lack.
            let new = num_passes % 3 == 2 && t.flags.get(idx, VISITED);
            let remaining = missing - u32::from(new);
            if m != 0 && remaining > 0 {
                m |= 1 << (remaining - 1);
            }
            // H.1: realign the quantized magnitude before applying
            // the sign. Preserve the half-step used by 9/7 synthesis.
            let shift = block.roi;
            let half = if shift > 0 && shift < 128 && m >= 1u128 << shift {
                let half = m & (1u128 << (shift - 1)) != 0;
                m >>= shift;
                half
            } else {
                remaining == 0
            };
            if m >= (1u128 << magnitude_bits) {
                return Err(CodecError::InvalidData(
                    "Maxshift background coefficient overflow".into(),
                ));
            }
            let m = m as i64;
            let value = if t.flags.get(idx, SIGN) { -m } else { m };
            out[ci] = reconstruct(value, half);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Shared flag grid
// ---------------------------------------------------------------------------

/// Significant (σ): the sample has a coded 1 magnitude bit.
const SIG: u16 = 1 << 0;
/// Visited (π): coded in this bit-plane's significance-propagation pass.
const VISITED: u16 = 1 << 1;
/// Refined (σ'): has had at least one magnitude-refinement bit coded.
const REFINED: u16 = 1 << 2;
/// Sign: set when the sample is negative.
const SIGN: u16 = 1 << 3;

/// Per-sample coding state with a one-cell insignificant border all around, so
/// neighbourhood queries never need edge tests.
struct BlockFlags {
    flags: Vec<u16>,
    stride: usize,
}

impl BlockFlags {
    fn new(w: usize, h: usize) -> Self {
        let stride = w + 2;
        Self {
            flags: vec![0u16; stride * (h + 2)],
            stride,
        }
    }

    /// Linear index of sample `(x, y)` inside the bordered grid.
    #[inline]
    fn idx(&self, x: usize, y: usize) -> usize {
        (y + 1) * self.stride + (x + 1)
    }

    #[inline]
    fn get(&self, idx: usize, bit: u16) -> bool {
        self.flags[idx] & bit != 0
    }

    #[inline]
    fn set(&mut self, idx: usize, bit: u16) {
        self.flags[idx] |= bit;
    }

    /// Clear the π (VISITED) flag everywhere; run at the end of each cleanup.
    fn clear_visited(&mut self) {
        for f in &mut self.flags {
            *f &= !VISITED;
        }
    }
}

// ---------------------------------------------------------------------------
// Context formation (shared, ITU-T T.800 Tables D.1-D.4)
// ---------------------------------------------------------------------------

/// Zero-coding context for the LL/LH orientation ("H-major" table, T.800
/// Table D.1). `h`/`v`/`d` are significant horizontal/vertical/diagonal
/// neighbour counts. Returns a label in `0..=8`.
fn zc_ll(h: u32, v: u32, d: u32) -> u8 {
    if h == 2 {
        8
    } else if h == 1 {
        if v >= 1 {
            7
        } else if d >= 1 {
            6
        } else {
            5
        }
    } else if v == 2 {
        4
    } else if v == 1 {
        3
    } else if d >= 2 {
        2
    } else if d == 1 {
        1
    } else {
        0
    }
}

/// Zero-coding context for the HH orientation ("D-major" table, T.800
/// Table D.1). Returns a label in `0..=8`.
fn zc_hh(h: u32, v: u32, d: u32) -> u8 {
    let hv = h + v;
    if d >= 3 {
        8
    } else if d == 2 {
        if hv >= 1 {
            7
        } else {
            6
        }
    } else if d == 1 {
        if hv >= 2 {
            5
        } else if hv == 1 {
            4
        } else {
            3
        }
    } else if hv >= 2 {
        2
    } else if hv == 1 {
        1
    } else {
        0
    }
}

/// Orientation-aware zero-coding context (T.800 Table D.1). LL and LH use the
/// H-major table directly; HL swaps the horizontal and vertical roles; HH uses
/// the diagonal-major table.
fn zc_context(h: u32, v: u32, d: u32, band: BandKind) -> u8 {
    match band {
        BandKind::LL | BandKind::LH => zc_ll(h, v, d),
        BandKind::HL => zc_ll(v, h, d),
        BandKind::HH => zc_hh(h, v, d),
    }
}

// ---------------------------------------------------------------------------
// Tier-1 state machine (drives both directions)
// ---------------------------------------------------------------------------

enum Mq<'d> {
    #[cfg_attr(not(feature = "encode"), allow(dead_code))]
    RawEnc(PacketBitWriter),
    RawDec(PacketBitReader<'d>),
    #[cfg_attr(not(feature = "encode"), allow(dead_code))]
    Enc(MqEncoder),
    Dec(MqDecoder<'d>),
}

struct Tier1<'d> {
    mq: Mq<'d>,
    style: CodeBlockStyle,
    contexts: [MqState; crate::mq::NUM_MQ_CONTEXTS],
    flags: BlockFlags,
    /// Accumulated magnitudes: source data on encode, reconstruction on decode.
    mag: Vec<u128>,
    w: usize,
    h: usize,
    band: BandKind,
}

impl<'d> Tier1<'d> {
    fn new(mq: Mq<'d>, w: usize, h: usize, band: BandKind, style: CodeBlockStyle) -> Self {
        Tier1 {
            mq,
            style,
            contexts: setup_default_contexts(),
            flags: BlockFlags::new(w, h),
            mag: vec![0u128; w * h],
            w,
            h,
            band,
        }
    }

    #[inline]
    fn encoding(&self) -> bool {
        matches!(self.mq, Mq::Enc(_) | Mq::RawEnc(_))
    }

    /// The single coding primitive. On encode, `known` is coded in `ctx` and
    /// returned unchanged; on decode, `known` is ignored and the decoded bit is
    /// returned. Every pass routes through here, so encoder and decoder share a
    /// single control flow.
    #[inline]
    fn code(&mut self, ctx: usize, known: u8) -> u8 {
        match &mut self.mq {
            Mq::RawEnc(e) => {
                e.put_bit(known);
                known
            }
            Mq::RawDec(d) => d.raw_bit(),
            Mq::Enc(e) => {
                e.encode(known, &mut self.contexts[ctx]);
                known
            }
            Mq::Dec(dc) => dc.decode(&mut self.contexts[ctx]),
        }
    }

    #[cfg(any(feature = "encode", test))]
    fn finish_encoder(&mut self, data: &mut Vec<u8>) {
        let predictable = self.style.predictable_termination;
        match &mut self.mq {
            Mq::Enc(e) => {
                if predictable {
                    e.predictable_flush();
                } else {
                    e.flush();
                }
                data.extend_from_slice(e.bytes());
            }
            Mq::RawEnc(e) => data.extend(std::mem::take(e).finish_raw(predictable)),
            _ => unreachable!(),
        }
    }

    /// Returns false if a decoded cleanup pass fails its segmentation check.
    fn pass(&mut self, index: u32, planes: u32) -> bool {
        let p = planes - 1 - index.div_ceil(3);
        match index % 3 {
            0 => {
                self.cleanup_pass(p);
                if self.style.segmentation_symbols {
                    for bit in [1, 0, 1, 0] {
                        if self.code(CTX_UNIFORM, bit) != bit {
                            return false;
                        }
                    }
                }
            }
            1 => self.sig_prop_pass(p),
            _ => self.mag_ref_pass(p),
        }
        if self.style.reset {
            self.contexts = setup_default_contexts();
        }
        true
    }

    // The bordered grid's row index is y+1, so every fourth row ends a stripe.
    fn causal_boundary(&self, idx: usize) -> bool {
        self.style.vertical_causal && (idx / self.flags.stride) % 4 == 0
    }

    // -- neighbourhood queries ----------------------------------------------

    /// `(h, v, d)` significant-neighbour counts for the sample at `idx`.
    #[inline]
    fn neighbor_counts(&self, idx: usize) -> (u32, u32, u32) {
        let s = self.flags.stride;
        let sig = |i: usize| (self.flags.flags[i] & SIG != 0) as u32;
        let h = sig(idx - 1) + sig(idx + 1);
        if self.causal_boundary(idx) {
            return (h, sig(idx - s), sig(idx - s - 1) + sig(idx - s + 1));
        }
        let v = sig(idx - s) + sig(idx + s);
        let d = sig(idx - s - 1) + sig(idx - s + 1) + sig(idx + s - 1) + sig(idx + s + 1);
        (h, v, d)
    }

    #[inline]
    fn has_sig_neighbor(&self, idx: usize) -> bool {
        let (h, v, d) = self.neighbor_counts(idx);
        h + v + d > 0
    }

    /// Signed sign contribution of the neighbour at `idx`: 0 if insignificant,
    /// +1 if significant-positive, -1 if significant-negative.
    #[inline]
    fn sign_contrib(&self, idx: usize) -> i32 {
        if self.flags.get(idx, SIG) {
            if self.flags.get(idx, SIGN) {
                -1
            } else {
                1
            }
        } else {
            0
        }
    }

    /// Sign-coding context and XOR bit (T.800 Tables D.2/D.3).
    fn sc_context_and_xor(&self, idx: usize) -> (u8, u8) {
        let s = self.flags.stride;
        let hc = (self.sign_contrib(idx - 1) + self.sign_contrib(idx + 1)).clamp(-1, 1);
        let below = if self.causal_boundary(idx) {
            0
        } else {
            self.sign_contrib(idx + s)
        };
        let vc = (self.sign_contrib(idx - s) + below).clamp(-1, 1);
        match (hc, vc) {
            (1, 1) => (4, 0),
            (1, 0) => (3, 0),
            (1, -1) => (2, 0),
            (0, 1) => (1, 0),
            (0, 0) => (0, 0),
            (0, -1) => (1, 1),
            (-1, 1) => (2, 1),
            (-1, 0) => (3, 1),
            (-1, -1) => (4, 1),
            _ => unreachable!("clamped contributions are in -1..=1"),
        }
    }

    /// Magnitude-refinement context (T.800 Table D.4).
    fn mr_context(&self, idx: usize) -> u8 {
        if self.flags.get(idx, REFINED) {
            2
        } else if self.has_sig_neighbor(idx) {
            1
        } else {
            0
        }
    }

    // -- shared coding primitives -------------------------------------------

    /// Code the sign of the (just-significant) sample at `(idx, ci)` and record
    /// it in the SIGN flag.
    fn code_sign(&mut self, idx: usize) {
        let (sc_ctx, xor) = if matches!(self.mq, Mq::RawEnc(_) | Mq::RawDec(_)) {
            (0, 0)
        } else {
            self.sc_context_and_xor(idx)
        };
        let known_sym = if self.encoding() {
            (self.flags.get(idx, SIGN) as u8) ^ xor
        } else {
            0
        };
        let sym = self.code(CTX_SC_START + sc_ctx as usize, known_sym);
        if (sym ^ xor) == 1 {
            self.flags.set(idx, SIGN);
        }
    }

    /// Zero-coding of the plane-`p` significance bit for a not-yet-significant
    /// sample, followed by sign coding on a 1. Used by SPP and by cleanup
    /// normal mode.
    fn code_significance(&mut self, x: usize, y: usize, p: u32, zc_ctx: u8) {
        let idx = self.flags.idx(x, y);
        let ci = y * self.w + x;
        let known = ((self.mag[ci] >> p) & 1) as u8;
        let bit = self.code(CTX_ZC_START + zc_ctx as usize, known);
        if bit == 1 {
            self.flags.set(idx, SIG);
            self.mag[ci] |= 1u128 << p;
            self.code_sign(idx);
        }
    }

    // -- coding passes ------------------------------------------------------

    /// Significance-propagation pass (T.800 D.3.1). A sample is a candidate iff
    /// it is not yet significant and has at least one significant neighbour
    /// (LIVE state -- no snapshot). Every candidate is marked VISITED.
    fn sig_prop_pass(&mut self, p: u32) {
        let mut y0 = 0;
        while y0 < self.h {
            let rows = (self.h - y0).min(4);
            for x in 0..self.w {
                for r in 0..rows {
                    let y = y0 + r;
                    let idx = self.flags.idx(x, y);
                    if self.flags.get(idx, SIG) {
                        continue;
                    }
                    let (h, v, d) = self.neighbor_counts(idx);
                    let zc = zc_context(h, v, d, self.band);
                    if zc == 0 {
                        continue;
                    }
                    self.flags.set(idx, VISITED);
                    self.code_significance(x, y, p, zc);
                }
            }
            y0 += 4;
        }
    }

    /// Magnitude-refinement pass (T.800 D.3.3). Refines samples that are
    /// significant but were not coded in this plane's SPP (π clear).
    fn mag_ref_pass(&mut self, p: u32) {
        let mut y0 = 0;
        while y0 < self.h {
            let rows = (self.h - y0).min(4);
            for x in 0..self.w {
                for r in 0..rows {
                    let y = y0 + r;
                    let idx = self.flags.idx(x, y);
                    if !self.flags.get(idx, SIG) || self.flags.get(idx, VISITED) {
                        continue;
                    }
                    let mrc = self.mr_context(idx);
                    let ci = y * self.w + x;
                    let known = ((self.mag[ci] >> p) & 1) as u8;
                    let bit = self.code(CTX_MR_START + mrc as usize, known);
                    self.mag[ci] |= (bit as u128) << p;
                    self.flags.set(idx, REFINED);
                }
            }
            y0 += 4;
        }
    }

    /// Cleanup pass (T.800 D.4) with run-length mode. Codes samples that are
    /// still insignificant and were not visited by SPP, then clears all π flags.
    fn cleanup_pass(&mut self, p: u32) {
        let mut y0 = 0;
        while y0 < self.h {
            let rows = (self.h - y0).min(4);
            for x in 0..self.w {
                if rows == 4 && self.rl_eligible(x, y0) {
                    self.cleanup_rl(x, y0, p);
                } else {
                    for r in 0..rows {
                        let y = y0 + r;
                        let idx = self.flags.idx(x, y);
                        if self.flags.get(idx, SIG) || self.flags.get(idx, VISITED) {
                            continue;
                        }
                        let (h, v, d) = self.neighbor_counts(idx);
                        let zc = zc_context(h, v, d, self.band);
                        self.code_significance(x, y, p, zc);
                    }
                }
            }
            y0 += 4;
        }
        self.flags.clear_visited();
    }

    /// Whether the 4 samples of a full stripe column all qualify for run-length
    /// mode: not significant, not visited, and zero zero-coding context.
    fn rl_eligible(&self, x: usize, y0: usize) -> bool {
        (0..4).all(|r| {
            let idx = self.flags.idx(x, y0 + r);
            if self.flags.get(idx, SIG) || self.flags.get(idx, VISITED) {
                return false;
            }
            let (h, v, d) = self.neighbor_counts(idx);
            zc_context(h, v, d, self.band) == 0
        })
    }

    /// Run-length coding of one eligible full stripe column (T.800 D.4.2).
    fn cleanup_rl(&mut self, x: usize, y0: usize, p: u32) {
        // Encoder derives the run bit and first-significant index from the
        // magnitudes; the decoder receives (0, 0) and reads them back.
        let (run_known, r_known) = if self.encoding() {
            let mut first = None;
            for r in 0..4 {
                let ci = (y0 + r) * self.w + x;
                if (self.mag[ci] >> p) & 1 == 1 {
                    first = Some(r as u8);
                    break;
                }
            }
            match first {
                Some(r) => (1u8, r),
                None => (0, 0),
            }
        } else {
            (0, 0)
        };

        let run = self.code(CTX_RUN_LENGTH, run_known);
        if run == 0 {
            return;
        }

        // Two uniform-context bits, MSB first, give the first-significant row.
        let b1 = self.code(CTX_UNIFORM, (r_known >> 1) & 1);
        let b0 = self.code(CTX_UNIFORM, r_known & 1);
        let r = ((b1 << 1) | b0) as usize;

        // Sample r becomes significant now; code its sign.
        let idx = self.flags.idx(x, y0 + r);
        let ci = (y0 + r) * self.w + x;
        self.flags.set(idx, SIG);
        self.mag[ci] |= 1u128 << p;
        self.code_sign(idx);

        // Samples r+1..4 are coded normally (rows 0..r stay insignificant).
        for rr in (r + 1)..4 {
            let y = y0 + rr;
            let nidx = self.flags.idx(x, y);
            let (h, v, d) = self.neighbor_counts(nidx);
            let zc = zc_context(h, v, d, self.band);
            self.code_significance(x, y, p, zc);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn encode_code_block(coeffs: &[i32], w: usize, h: usize, band: BandKind) -> CodedBlock {
        super::encode_code_block(
            &coeffs.iter().copied().map(i128::from).collect::<Vec<_>>(),
            w,
            h,
            band,
            CodeBlockStyle::default(),
            false,
        )
    }
    fn decode_code_block(
        data: &[u8],
        w: usize,
        h: usize,
        band: BandKind,
        planes: u32,
        passes: u32,
    ) -> Result<Vec<i32>, CodecError> {
        decode_code_block_with(
            &BlockInput {
                concealed_blocks: None,
                #[cfg(feature = "htj2k")]
                ht_mb: None,
                bytes: data.into(),
                segments: vec![(passes, data.len())],
                planes,
                roi: 0,
                passes,
                style: CodeBlockStyle::default(),
            },
            w,
            h,
            band,
            31,
            |v, _| v as i32,
        )
    }

    #[test]
    fn invalid_cleanup_symbol_is_rejected() {
        let style = CodeBlockStyle {
            segmentation_symbols: true,
            ..Default::default()
        };
        let mut encoder = Tier1::new(Mq::Enc(MqEncoder::new()), 1, 1, BandKind::LL, style);
        encoder.mag[0] = 1;
        encoder.cleanup_pass(0);
        for bit in [1, 0, 1, 1] {
            encoder.code(CTX_UNIFORM, bit);
        }
        let mut data = Vec::new();
        encoder.finish_encoder(&mut data);
        let block = BlockInput {
            concealed_blocks: None,
            #[cfg(feature = "htj2k")]
            ht_mb: None,
            segments: vec![(1, data.len())],
            bytes: data.into(),
            planes: 1,
            roi: 0,
            passes: 1,
            style,
        };
        let err = decode_code_block_with(&block, 1, 1, BandKind::LL, 31, |v, _| v).unwrap_err();
        assert!(matches!(err,CodecError::InvalidData(s) if s.contains("segmentation symbol")));
    }

    const BANDS: [BandKind; 4] = [BandKind::LL, BandKind::HL, BandKind::LH, BandKind::HH];

    // Self-golden constants (see `golden_8x8_bitstream`). Updated after the MQ
    // interval-convention fix (encoder switched to the normative T.800 Annex C /
    // OpenJPEG codeword convention), which changes the exact codeword bytes; the
    // block still round-trips and the `openjpeg_codeblock_interop_c4` test now
    // cross-checks the codeword against real OpenJPEG output.
    const GOLDEN_LEN: usize = 48;
    const GOLDEN_DATA: [u8; GOLDEN_LEN] = [
        17, 122, 213, 200, 44, 48, 19, 55, 152, 3, 114, 203, 128, 94, 228, 236, 23, 50, 37, 67,
        151, 36, 157, 218, 120, 179, 42, 102, 230, 143, 83, 188, 48, 23, 249, 14, 55, 180, 3, 181,
        230, 140, 33, 71, 227, 43, 255, 127,
    ];
    const GOLDEN_BITPLANES: u32 = 7;
    const GOLDEN_PASSES: u32 = 19;

    /// Cross-check against a real OpenJPEG `opj_compress -n 1` code-block: a 4x4
    /// constant-1000 image is a single LL block whose only coefficient value is
    /// `1000 - 2^15 = -31768`. The MQ codeword OpenJPEG 2.5.4 emits for it is the
    /// 19-byte sequence below; our conformant tier-1/MQ coder must both produce
    /// that exact codeword and decode it back to the constant block.
    #[test]
    fn openjpeg_codeblock_interop_c4() {
        let coeffs = vec![-31768i32; 16];
        let cb = encode_code_block(&coeffs, 4, 4, BandKind::LL);
        const OPJ: [u8; 19] = [
            0x11, 0x50, 0x54, 0xa0, 0xe2, 0xa0, 0x00, 0x03, 0x09, 0x09, 0x48, 0x13, 0x00, 0x61,
            0x1e, 0x62, 0x9c, 0x48, 0x3f,
        ];
        assert_eq!(cb.num_bitplanes, 15);
        assert_eq!(cb.num_passes, 43);
        assert_eq!(
            cb.data.as_slice(),
            &OPJ,
            "MQ codeword not byte-identical to OpenJPEG"
        );
        let dec = decode_code_block(&OPJ, 4, 4, BandKind::LL, 15, 43).unwrap();
        assert_eq!(
            dec, coeffs,
            "decode of OpenJPEG codeword must reconstruct the block"
        );
    }

    fn roundtrip(coeffs: &[i32], w: usize, h: usize, band: BandKind) {
        let cb = encode_code_block(coeffs, w, h, band);
        let decoded = decode_code_block(&cb.data, w, h, band, cb.num_bitplanes, cb.num_passes)
            .expect("decode of self-produced block must succeed");
        assert_eq!(
            decoded, coeffs,
            "round-trip mismatch (band {band:?}, {w}x{h})"
        );
    }

    #[test]
    fn all_zero_is_empty() {
        for &band in &BANDS {
            let cb = encode_code_block(&[0i32; 16], 4, 4, band);
            assert!(cb.data.is_empty());
            assert_eq!(cb.num_passes, 0);
            assert_eq!(cb.num_bitplanes, 0);
            let decoded = decode_code_block(&[], 4, 4, band, 0, 0).unwrap();
            assert_eq!(decoded, vec![0i32; 16]);
        }
    }

    #[test]
    fn pass_count_relationship() {
        for &band in &BANDS {
            let coeffs: Vec<i32> = (0..64).map(|i| i - 32).collect();
            let cb = encode_code_block(&coeffs, 8, 8, band);
            assert!(cb.num_bitplanes > 0);
            assert_eq!(cb.num_passes, 3 * cb.num_bitplanes - 2);
        }
    }

    #[test]
    fn exhaustive_1x1() {
        for &band in &BANDS {
            for v in -3..=3 {
                roundtrip(&[v], 1, 1, band);
            }
        }
    }

    #[test]
    fn deterministic_2x2_patterns() {
        // A few hundred deterministic-random 2x2 blocks per band.
        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((rng >> 33) as i32 % 65) - 32
        };
        for &band in &BANDS {
            for _ in 0..300 {
                let block = [next(), next(), next(), next()];
                roundtrip(&block, 2, 2, band);
            }
        }
    }

    #[test]
    fn single_nonzero_deep() {
        // An isolated value late in the block forces run-length coding of the
        // long insignificant prefix.
        for &band in &BANDS {
            let mut block = vec![0i32; 64];
            block[57] = 12345;
            roundtrip(&block, 8, 8, band);
        }
    }

    #[test]
    fn first_significant_at_each_stripe_row() {
        // In an 8-wide, 4-tall (single full stripe) block, place the sole
        // significant sample at each of the 4 stripe-row positions so the RL
        // index (0..=3) is exercised for every value.
        for &band in &BANDS {
            for row in 0..4 {
                let mut block = vec![0i32; 32];
                block[row * 8] = -777; // column 0, the given stripe row
                roundtrip(&block, 8, 4, band);
            }
        }
    }

    #[test]
    fn sparse_blocks_force_run_length() {
        for &band in &BANDS {
            let mut block = vec![0i32; 64 * 64];
            block[0] = 3;
            block[64 * 30 + 31] = -9;
            block[64 * 63 + 63] = 100;
            roundtrip(&block, 64, 64, band);
        }
    }

    #[test]
    fn stripe_and_partial_boundaries() {
        // Dimensions that cross stripe boundaries and leave partial stripes.
        for &band in &BANDS {
            for &(w, h) in &[(1, 1), (3, 5), (7, 4), (7, 6), (13, 13), (17, 3), (5, 17)] {
                let coeffs: Vec<i32> = (0..w * h).map(|i| (i as i32 * 37 % 511) - 255).collect();
                roundtrip(&coeffs, w, h, band);
            }
        }
    }

    #[test]
    fn omitted_passes_use_midpoints_only_for_significant_samples() {
        let cb = encode_code_block(&[8, -4, 0], 3, 1, BandKind::LL);
        let prefix = |passes| {
            decode_code_block(&cb.data, 3, 1, BandKind::LL, cb.num_bitplanes, passes).unwrap()
        };
        assert_eq!(prefix(1), [12, 0, 0]);
        assert_eq!(prefix(2), [12, -6, 0]);
        assert_eq!(prefix(3), [10, -6, 0]);
        assert_eq!(prefix(cb.num_passes), [8, -4, 0]);
    }

    #[test]
    fn truncated_data_never_panics() {
        let coeffs: Vec<i32> = (0..64 * 8).map(|i| (i * 101 % 4096) - 2048).collect();
        let cb = encode_code_block(&coeffs, 64, 8, BandKind::LH);
        for cut in 0..=cb.data.len() {
            // Any prefix, decoded with the full pass count, must return Ok or
            // Err but never panic.
            let _ = decode_code_block(
                &cb.data[..cut],
                64,
                8,
                BandKind::LH,
                cb.num_bitplanes,
                cb.num_passes,
            );
        }
    }

    #[test]
    fn invalid_metadata_is_rejected() {
        // num_passes beyond the maximum for the declared bit-planes.
        let err = decode_code_block(&[], 4, 4, BandKind::LL, 3, 100);
        assert!(matches!(err, Err(CodecError::InvalidData(_))));
        // num_bitplanes 0 with non-zero passes.
        let err = decode_code_block(&[], 4, 4, BandKind::LL, 0, 1);
        assert!(matches!(err, Err(CodecError::InvalidData(_))));
    }

    /// Self-golden regression: a fixed 8x8 block must encode to these exact
    /// bytes. Locks the bitstream against silent refactors.
    ///
    /// NOTE: self-golden -- computed from this implementation, to be replaced
    /// by an OpenJPEG cross-check in Workstream 1 step 10.
    #[test]
    fn golden_8x8_bitstream() {
        let coeffs: Vec<i32> = (0..64)
            .map(|i| {
                let v = (i * 2654435761u64.wrapping_rem(97) as usize) % 200;
                v as i32 - 100
            })
            .collect();
        let cb = encode_code_block(&coeffs, 8, 8, BandKind::HL);
        const GOLDEN: &[u8] = &GOLDEN_BYTES;
        assert_eq!(
            cb.data.as_slice(),
            GOLDEN,
            "bitstream changed; if intentional update GOLDEN_BYTES to {:?}",
            cb.data
        );
        assert_eq!(cb.num_bitplanes, GOLDEN_BITPLANES);
        assert_eq!(cb.num_passes, GOLDEN_PASSES);
        // And it must still round-trip.
        roundtrip(&coeffs, 8, 8, BandKind::HL);
    }

    const GOLDEN_BYTES: [u8; GOLDEN_LEN] = GOLDEN_DATA;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        #[test]
        fn prop_roundtrip(
            w in 1usize..=68,
            h in 1usize..=68,
            band_idx in 0usize..4,
            seed in any::<u64>(),
        ) {
            let band = BANDS[band_idx];
            let mut rng = seed | 1;
            let n = w * h;
            let mut coeffs = Vec::with_capacity(n);
            for _ in 0..n {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                // Magnitudes up to 2^17, signed.
                let mag = (rng >> 40) as i32 & ((1 << 17) - 1);
                let neg = (rng >> 39) & 1 == 1;
                coeffs.push(if neg { -mag } else { mag });
            }

            let cb = encode_code_block(&coeffs, w, h, band);
            if coeffs.iter().all(|&v| v == 0) {
                prop_assert!(cb.data.is_empty());
                prop_assert_eq!(cb.num_passes, 0);
                prop_assert_eq!(cb.num_bitplanes, 0);
            } else {
                prop_assert_eq!(cb.num_passes, 3 * cb.num_bitplanes - 2);
            }

            let decoded = decode_code_block(
                &cb.data, w, h, band, cb.num_bitplanes, cb.num_passes,
            ).unwrap();
            prop_assert_eq!(decoded, coeffs);
        }
    }
}
