//! Tier-2 packet-header codec (ITU-T T.800 B.10).
//!
//! A JPEG 2000 packet is a byte-aligned header followed by the concatenated
//! code-block contributions for one layer, resolution, component and precinct.
//! Bands are visited in order (LL at r=0, then HL, LH, HH at higher resolutions).
//!
//! The header packs bits MSB-first with the B.10.1 bit-stuffing convention: a
//! byte equal to `0xFF` is followed by a byte that carries only 7 data bits
//! (its most-significant bit is forced to 0), so a header can never contain a
//! spurious in-band marker (`0xFF90`..`0xFFFF`). A header also never *ends*
//! with `0xFF`: if the last complete byte is `0xFF` a `0x00` stuffing byte is
//! appended before the packet body.
//!
//! Two tag trees per precinct carry inclusion (B.10.4) and zero-bit-plane
//! counts (B.10.5); pass counts use the B.10.6 comma/prefix code and lengths
//! the B.10.7 `Lblock` signalling. State ([`PrecinctState`]) persists across
//! packets that share a precinct so tag-tree and `Lblock` refinements are
//! incremental.
//!

#[cfg(any(feature = "encode", test))]
use crate::ebcot::CodedBlock;
use crate::error::CodecError;
use crate::geometry::Band;
use crate::markers::BlockCoding;
use crate::tagtree::TagTree;

// ---------------------------------------------------------------------------
// B.10.1 stuffing bit I/O
// ---------------------------------------------------------------------------

/// MSB-first bit writer with B.10.1 `0xFF` stuffing.
pub struct PacketBitWriter {
    bytes: Vec<u8>,
    /// Partial byte being assembled (bits shifted in from the LSB).
    cur: u8,
    /// Number of bits already placed into `cur`.
    filled: u8,
    /// Capacity of the current byte: 8, or 7 right after a `0xFF` byte.
    cap: u8,
}

impl Default for PacketBitWriter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(not(feature = "encode"), allow(dead_code))]
impl PacketBitWriter {
    pub fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            filled: 0,
            cap: 8,
        }
    }

    /// Append one bit (only bit 0 of `bit` is used).
    pub fn put_bit(&mut self, bit: u8) {
        self.cur = (self.cur << 1) | (bit & 1);
        self.filled += 1;
        if self.filled == self.cap {
            self.emit();
        }
    }

    /// Append the low `n` bits of `val`, MSB-first. `n` must be `<= 64`.
    pub fn put_bits(&mut self, val: u64, n: u32) {
        for i in (0..n).rev() {
            self.put_bit(((val >> i) & 1) as u8);
        }
    }

    fn emit(&mut self) {
        let byte = self.cur;
        self.bytes.push(byte);
        self.cur = 0;
        self.filled = 0;
        // After a 0xFF byte the next byte carries only 7 data bits.
        self.cap = if byte == 0xFF { 7 } else { 8 };
    }

    /// Raw codeword segments use the same bit stuffing as packet headers,
    /// with alternating 0,1 padding and optional removal of a trailing FF.
    pub fn finish_raw(mut self, predictable: bool) -> Vec<u8> {
        if self.filled == 0 && self.cap == 7 && !predictable {
            self.bytes.pop();
        } else if self.filled != 0 || self.cap == 7 {
            let mut pad = 0;
            loop {
                self.put_bit(pad);
                if self.filled == 0 {
                    break;
                }
                pad ^= 1;
            }
        }
        self.bytes
    }

    /// Flush the final partial byte (zero-padded) and enforce the "a header
    /// never ends with 0xFF" rule by appending a `0x00` stuffing byte when the
    /// last complete byte is `0xFF`. Returns the finished header bytes.
    pub fn finish(mut self) -> Vec<u8> {
        if self.filled > 0 {
            // Left-justify the accumulated bits and zero-pad to `cap` bits.
            self.cur <<= self.cap - self.filled;
            self.emit();
        }
        if self.bytes.last() == Some(&0xFF) {
            self.bytes.push(0x00);
        }
        self.bytes
    }
}

/// MSB-first bit reader mirroring [`PacketBitWriter`], with strict bounds
/// checks (truncation surfaces as [`CodecError::InvalidData`], never a panic).
#[derive(Clone)]
pub struct PacketBitReader<'a> {
    data: &'a [u8],
    /// Index of the next byte to load.
    pos: usize,
    /// Current loaded byte.
    cur: u8,
    /// Number of unread valid bits remaining in `cur`.
    avail: u8,
    /// Whether the previously loaded byte was `0xFF` (⇒ next byte holds 7 bits).
    prev_ff: bool,
}

impl<'a> PacketBitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            cur: 0,
            avail: 0,
            prev_ff: false,
        }
    }

    fn load_next(&mut self) -> Result<(), CodecError> {
        if self.pos >= self.data.len() {
            return Err(CodecError::InvalidData(
                "packet header truncated".to_string(),
            ));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        self.cur = b;
        self.avail = if self.prev_ff { 7 } else { 8 };
        self.prev_ff = b == 0xFF;
        Ok(())
    }

    /// A terminated raw segment may omit a suffix of all ones.
    pub fn raw_bit(&mut self) -> u8 {
        if self.avail == 0 && self.pos == self.data.len() {
            return 1;
        }
        self.read_bit().unwrap_or(1) as u8
    }

    /// Read a single bit (MSB-first).
    pub fn read_bit(&mut self) -> Result<u32, CodecError> {
        if self.avail == 0 {
            self.load_next()?;
        }
        self.avail -= 1;
        Ok(((self.cur >> self.avail) & 1) as u32)
    }

    /// Read `n` bits (MSB-first) into a `u64`. `n` must be `<= 64`.
    pub fn read_bits(&mut self, n: u32) -> Result<u64, CodecError> {
        debug_assert!(n <= 64);
        let mut v = 0u64;
        for _ in 0..n {
            v = (v << 1) | self.read_bit()? as u64;
        }
        Ok(v)
    }

    /// Number of header bytes consumed, applying the B.10.1 end-of-header
    /// alignment: if we stopped exactly at the end of a `0xFF` byte, the
    /// appended `0x00` stuffing byte is part of the header too.
    pub fn consumed(&self) -> Result<usize, CodecError> {
        let mut n = self.pos;
        if self.avail == 0 && self.pos > 0 && self.data[self.pos - 1] == 0xFF {
            // A stuffed 0x00 must follow the trailing 0xFF.
            if self.pos >= self.data.len() {
                return Err(CodecError::InvalidData(
                    "packet header truncated at stuffing byte".to_string(),
                ));
            }
            n += 1;
        }
        Ok(n)
    }
}

// ---------------------------------------------------------------------------
// Number-of-passes code (T.800 Table B.4)
// ---------------------------------------------------------------------------

#[cfg(any(feature = "encode", test))]
fn write_num_passes(bw: &mut PacketBitWriter, n: u32) {
    debug_assert!((1..=164).contains(&n), "num_passes out of range");
    if n == 1 {
        bw.put_bit(0);
    } else if n == 2 {
        bw.put_bits(0b10, 2);
    } else if n <= 5 {
        bw.put_bits(0xc | (n - 3) as u64, 4);
    } else if n <= 36 {
        bw.put_bits(0x1e0 | (n - 6) as u64, 9);
    } else {
        bw.put_bits(0xff80 | (n - 37) as u64, 16);
    }
}

fn read_num_passes(br: &mut PacketBitReader) -> Result<u32, CodecError> {
    if br.read_bit()? == 0 {
        return Ok(1);
    }
    if br.read_bit()? == 0 {
        return Ok(2);
    }
    let f = br.read_bits(2)? as u32;
    if f != 3 {
        return Ok(3 + f);
    }
    let f = br.read_bits(5)? as u32;
    if f != 31 {
        return Ok(6 + f);
    }
    let f = br.read_bits(7)? as u32;
    Ok(37 + f) // max 37 + 127 = 164
}

/// `⌊log2(v)⌋` for `v >= 1`.
fn floor_log2(v: u32) -> u32 {
    debug_assert!(v > 0);
    31 - v.leading_zeros()
}

// ---------------------------------------------------------------------------
// Precinct state
// ---------------------------------------------------------------------------

/// Per-precinct persistent packet-coding state. Each band in a precinct has its own
/// inclusion and zero-bit-plane trees, retained across layers.
pub struct PrecinctState {
    /// Inclusion tag tree (leaf = first layer the block is included in).
    pub incl: TagTree,
    /// Zero-bit-plane tag tree (leaf = `Mb - num_bitplanes`).
    pub zbp: TagTree,
    /// `Lblock` per code-block (raster order), initialised to 3 (B.10.7.1).
    pub lblock: Vec<u8>,
    /// Number of passes already included in earlier layers.
    passes: Vec<u32>,
    // The first HT cleanup can follow placeholder-only packets (T.814 B.3).
    // None until a nonempty segment establishes the coder in mixed mode.
    uses_ht: Vec<Option<bool>>,
    pub style: crate::CodeBlockStyle,
    pub coding: BlockCoding,
}

impl PrecinctState {
    /// Build state for a `grid_w × grid_h` code-block grid.
    pub fn new(grid_w: u32, grid_h: u32) -> Self {
        let n = (grid_w as usize) * (grid_h as usize);
        Self {
            incl: TagTree::new(grid_w, grid_h),
            zbp: TagTree::new(grid_w, grid_h),
            lblock: vec![3u8; n],
            passes: vec![0; n],
            uses_ht: Vec::new(),
            style: Default::default(),
            coding: BlockCoding::Part1,
        }
    }
}

/// One code-block's contribution recovered from a packet header. The body slice
/// of `len` bytes is taken by the caller from the packet data stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockContribution {
    pub ht: bool,
    /// Number of coding passes signalled for this block.
    pub num_passes: u32,
    /// Number of zero (skipped) most-significant bit-planes (`Mb - num_bitplanes`).
    pub zero_bitplanes: u32,
    /// Length in bytes of this block's body.
    pub len: usize,
    pub segments: Vec<(u32, usize)>,
}

/// One quality layer of a precinct. The final layer omits no planes.
#[derive(Default)]
#[cfg(any(feature = "encode", test))]
pub struct Layer<'a> {
    pub index: usize,
    pub previews: &'a [u8],
    pub eph: bool,
}

#[cfg(any(feature = "encode", test))]
impl Layer<'_> {
    fn first(&self, planes: u32) -> usize {
        self.previews
            .partition_point(|&skip| u32::from(skip) >= planes)
    }

    fn prefix(&self, block: &CodedBlock, layer: usize) -> (u32, usize) {
        if let Some(first) = block.whole_layer {
            return if layer < first {
                (0, 0)
            } else {
                (block.num_passes, block.data.len())
            };
        }
        let Some(&skip) = self.previews.get(layer) else {
            return (block.num_passes, block.data.len());
        };
        let planes = block.num_bitplanes.saturating_sub(u32::from(skip));
        if planes == 0 {
            return (0, 0);
        }
        (3 * planes - 2, block.plane_ends[planes as usize - 1])
    }
}

/// Write one packet (one layer of a precinct) for the given
/// `bands`, appending header then bodies to `out`.
///
/// With packed headers, the caller receives the header separately and adds
/// EPH after assigning the packet to a tile-part.
///
/// `states[i]`, `blocks[i]` and `mb_per_band[i]` all correspond to `bands[i]`;
/// `blocks[i]` holds one `Option<CodedBlock>` per code-block in raster order
/// (`None`/empty ⇒ not included). Bodies are appended in the same band-then-
/// raster order in which their headers are coded.
#[cfg(any(feature = "encode", test))]
pub fn write_packet(
    states: &mut [PrecinctState],
    bands: &[Band],
    blocks: &[&[Option<CodedBlock>]],
    mb_per_band: &[u32],
    layer: Layer<'_>,
    packed: Option<&mut Vec<u8>>,
    out: &mut Vec<u8>,
) -> Result<(), CodecError> {
    debug_assert_eq!(states.len(), bands.len());
    debug_assert_eq!(blocks.len(), bands.len());
    debug_assert_eq!(mb_per_band.len(), bands.len());

    let any_included = blocks
        .iter()
        .flat_map(|band_blocks| band_blocks.iter())
        .flatten()
        .any(|b| match b.whole_layer {
            Some(first) => first == layer.index,
            None => {
                b.num_bitplanes > u32::from(layer.previews.get(layer.index).copied().unwrap_or(0))
            }
        });

    let mut bw = PacketBitWriter::new();

    let mut bodies = Vec::new();

    // Non-empty packet indicator.
    bw.put_bit(1);

    for (bi, band) in bands.iter().enumerate() {
        let st = &mut states[bi];
        let gw = band.cb_grid_w;
        let gh = band.cb_grid_h;
        let mb = mb_per_band[bi];
        let band_blocks = blocks[bi];
        debug_assert_eq!(band_blocks.len(), (gw as usize) * (gh as usize));

        // Even an empty initial packet must establish the first-inclusion
        // tree for later layers. Empty packets emit no tree bits.
        if layer.index == 0 {
            // Set all leaf values before coding any node (tag-tree min-propagation
            // needs the whole leaf grid populated first).
            for cy in 0..gh {
                for cx in 0..gw {
                    let k = (cy * gw + cx) as usize;
                    let (nb, first) = match &band_blocks[k] {
                        Some(b) if b.num_bitplanes != 0 => (
                            b.num_bitplanes,
                            b.whole_layer
                                .unwrap_or_else(|| layer.first(b.num_bitplanes)),
                        ),
                        _ => (0, layer.previews.len() + 1),
                    };
                    st.incl.set(cx, cy, first as u32);
                    // Every block has a zero-bit-plane count; unincluded blocks are
                    // never queried but their leaf keeps the tree's minima honest.
                    let zbp = mb.checked_sub(nb).ok_or_else(|| {
                        CodecError::InvalidData(format!(
                            "num_bitplanes {nb} exceeds Mb {mb} (band {:?})",
                            band.kind
                        ))
                    })?;
                    st.zbp.set(cx, cy, zbp);
                }
            }
        }
        if !any_included {
            continue;
        }
        for cy in 0..gh {
            for cx in 0..gw {
                let k = (cy * gw + cx) as usize;
                let prior = st.passes[k];
                if prior == 0 {
                    st.incl
                        .encode(&mut |b| bw.put_bit(b as u8), cx, cy, layer.index as u32 + 1);
                }
                let Some(coded) = &band_blocks[k] else {
                    continue;
                };
                let (total, end) = layer.prefix(coded, layer.index);
                if prior != 0 {
                    bw.put_bit(u8::from(total > prior));
                }
                if total == prior {
                    continue;
                }
                let start = if prior == 0 {
                    0
                } else {
                    layer.prefix(coded, layer.index - 1).1
                };
                bodies.push(&coded.data[start..end]);
                if prior == 0 {
                    let zbp = mb - coded.num_bitplanes;

                    // Zero-bit-planes: encode rising thresholds until the value is
                    // pinned (established at threshold zbp + 1).
                    let mut t = 1u32;
                    loop {
                        st.zbp.encode(&mut |b| bw.put_bit(b as u8), cx, cy, t);
                        if zbp < t {
                            break;
                        }
                        t += 1;
                    }
                }
                if total - prior > 164 {
                    return Err(CodecError::InvalidData(
                        "more than 164 passes in a packet contribution; add a preview layer".into(),
                    ));
                }
                write_num_passes(&mut bw, total - prior);
                // Intersect codeword segments with the layer in both pass
                // and byte coordinates. A pass may contribute zero bytes.
                let segments = || {
                    let (mut pass, mut byte) = (0u32, 0usize);
                    coded.segments.iter().filter_map(move |&(n, size)| {
                        let p0 = pass.max(prior);
                        let b0 = byte.max(start);
                        pass += n;
                        byte += size;
                        let p1 = pass.min(total);
                        (p1 > p0).then(|| (p1 - p0, byte.min(end) - b0))
                    })
                };
                // T.814 A.4: reserve a leading zero on the first nonempty
                // HT length. With the initial Lblock of 3 this also forces
                // Lblock > 3, even for the shortest cleanup.
                let reserve = u32::from(coded.mixed_ht && prior == 0);
                let increment = segments()
                    .map(|(passes, len)| {
                        let bits = usize::BITS - len.leading_zeros();
                        bits.saturating_sub(st.lblock[k] as u32 + floor_log2(passes))
                    })
                    .max()
                    .unwrap_or(0)
                    + reserve;
                st.lblock[k] += increment as u8;
                for _ in 0..increment {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
                for (passes, len) in segments() {
                    bw.put_bits(len as u64, st.lblock[k] as u32 + floor_log2(passes));
                }
                st.passes[k] = total;
            }
        }
    }

    if let Some(buffer) = packed {
        if any_included {
            *buffer = bw.finish();
        } else {
            buffer.clear();
            buffer.push(0);
        }
    } else {
        if any_included {
            out.extend_from_slice(&bw.finish());
        } else {
            out.push(0);
        }
        if layer.eph {
            out.extend_from_slice(&[0xff, 0x92]);
        }
    }
    for body in bodies {
        out.extend_from_slice(body);
    }
    Ok(())
}

/// Read one packet header for `bands`, returning per-band per-block
/// contributions (`None` when a block is not included) and the number of
/// **header** bytes consumed. The caller reads each included block's `len`
/// bytes of body from the packet data stream, in
/// band-then-raster order.
#[allow(clippy::type_complexity)]
pub fn read_packet(
    layer: u32,
    states: &mut [PrecinctState],
    bands: &[Band],
    mb_per_band: &[u32],
    data: &[u8],
) -> Result<(Vec<Vec<Option<BlockContribution>>>, usize), CodecError> {
    debug_assert_eq!(states.len(), bands.len());
    debug_assert_eq!(mb_per_band.len(), bands.len());

    let mut br = PacketBitReader::new(data);

    // Non-empty indicator.
    if br.read_bit()? == 0 {
        let contributions = bands
            .iter()
            .map(|b| vec![None; b.cbs.len()])
            .collect::<Vec<_>>();
        return Ok((contributions, br.consumed()?));
    }

    let mut contributions = Vec::with_capacity(bands.len());
    for (bi, band) in bands.iter().enumerate() {
        let st = &mut states[bi];
        let gw = band.cb_grid_w;
        let gh = band.cb_grid_h;
        let mb = mb_per_band[bi];
        let mut band_out: Vec<Option<BlockContribution>> =
            vec![None; (gw as usize) * (gh as usize)];

        for cy in 0..gh {
            for cx in 0..gw {
                let k = (cy * gw + cx) as usize;
                let prior = st.passes[k] != 0;
                let included = if prior {
                    br.read_bit()? != 0
                } else {
                    st.incl.decode(&mut || br.read_bit(), cx, cy, layer + 1)?
                };
                if !included {
                    continue;
                }

                // Zero-bit-planes: rising thresholds until resolved.
                let mut t = 1u32;
                let mut zbp = 0;
                if !prior {
                    loop {
                        if st.zbp.decode(&mut || br.read_bit(), cx, cy, t)? {
                            zbp = t - 1;
                            break;
                        }
                        t += 1;
                        if t > mb + 1 {
                            return Err(CodecError::InvalidData(format!(
                                "zero-bit-plane count exceeds Mb {mb} (band {:?})",
                                band.kind
                            )));
                        }
                    }
                }
                let num_passes = read_num_passes(&mut br)?;

                // Lblock increment (ones terminated by a zero).
                let mut increment = 0u32;
                while br.read_bit()? == 1 {
                    increment += 1;
                    if increment > 32 {
                        return Err(CodecError::InvalidData(
                            "Lblock increment runaway".to_string(),
                        ));
                    }
                }
                st.lblock[k] = st.lblock[k]
                    .checked_add(increment as u8)
                    .ok_or_else(|| CodecError::InvalidData("Lblock overflow".into()))?;
                let mut len = 0usize;
                let mut segments = Vec::new();
                let read_length = |br: &mut PacketBitReader, count| {
                    let field = st.lblock[k] as u32 + floor_log2(count);
                    if field > 63 {
                        return Err(CodecError::InvalidData(
                            "length field width exceeds 63 bits".into(),
                        ));
                    }
                    usize::try_from(br.read_bits(field)?)
                        .map_err(|_| CodecError::InvalidData("code-block length overflow".into()))
                };
                let mut start = st.passes[k];
                let end = start + num_passes;
                let known = if st.coding == BlockCoding::Part1 {
                    Some(false)
                } else {
                    if st.uses_ht.is_empty() {
                        st.uses_ht.resize(st.passes.len(), None);
                    }
                    st.uses_ht[k]
                };
                // T.814 A.4. The first nonzero HT length has a leading
                // zero and Lblock > 3. Peek before deciding how many
                // passes the first length field covers.
                let ht = match known {
                    Some(value) => value,
                    None if st.coding == BlockCoding::Mixed => {
                        st.lblock[k] > 3 && br.clone().read_bit()? == 0
                    }
                    None => true,
                };
                if ht && known.is_none() {
                    // B.2–B.3: the first segment spans all placeholders
                    // through the only possible cleanup in this packet.
                    let cleanup = (end - 1) / 3 * 3;
                    let count = if cleanup < start {
                        num_passes
                    } else {
                        cleanup + 1 - start
                    };
                    len = read_length(&mut br, count)?;
                    if len == 0 {
                        // Placeholder-only: the single field covers every pass.
                        let extra = floor_log2(num_passes) - floor_log2(count);
                        if extra > 0 && br.read_bits(extra)? != 0 {
                            return Err(CodecError::InvalidData(
                                "invalid HT placeholder length".into(),
                            ));
                        }
                        segments.push((num_passes, 0));
                        start = end;
                    } else {
                        if cleanup < start || len == 1 {
                            return Err(CodecError::InvalidData("invalid first HT cleanup".into()));
                        }
                        segments.push((count, len));
                        start += count;
                    }
                }
                for range in st.style.segments(start, end - start, ht) {
                    let count = range.len() as u32;
                    let size = read_length(&mut br, count)?;
                    len = len
                        .checked_add(size)
                        .ok_or_else(|| CodecError::InvalidData("packet length overflow".into()))?;
                    segments.push((count, size));
                }
                if known.is_none() && len != 0 {
                    st.uses_ht[k] = Some(ht);
                }
                st.passes[k] += num_passes;
                band_out[k] = Some(BlockContribution {
                    // A prefix with no bytes reconstructs to zero. Defer
                    // its final classification until bytes arrive.
                    ht: ht || (known.is_none() && len == 0),
                    num_passes,
                    zero_bitplanes: zbp,
                    segments,
                    len,
                });
            }
        }
        contributions.push(band_out);
    }

    Ok((contributions, br.consumed()?))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{build_geometry, Band};
    use proptest::prelude::*;

    // -- stuffing bit I/O ---------------------------------------------------

    #[test]
    fn bit_io_roundtrip_random() {
        let mut rng = 0x1234_5678_9abc_def0u64;
        for _ in 0..500 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let nbits = (rng % 40) as u32 + 1;
            let bits: Vec<u8> = (0..nbits).map(|i| ((rng >> (i % 63)) & 1) as u8).collect();
            let mut bw = PacketBitWriter::new();
            for &b in &bits {
                bw.put_bit(b);
            }
            let bytes = bw.finish();
            // Header never ends with 0xFF.
            assert_ne!(bytes.last(), Some(&0xFF));
            let mut br = PacketBitReader::new(&bytes);
            for (i, &b) in bits.iter().enumerate() {
                assert_eq!(br.read_bit().unwrap(), b as u32, "bit {i}");
            }
        }
    }

    #[test]
    fn raw_termination_stuffs_after_ff_and_fills_omitted_ones() {
        for predictable in [false, true] {
            let mut writer = PacketBitWriter::new();
            writer.put_bits(0x53ff, 16);
            let bytes = writer.finish_raw(predictable);
            if predictable {
                assert_eq!(bytes, [0x53, 0xff, 0x2a]);
            } else {
                assert_eq!(bytes, [0x53]);
            }
            let mut reader = PacketBitReader::new(&bytes);
            assert_eq!(
                (0..16).fold(0u16, |v, _| (v << 1) | u16::from(reader.raw_bit())),
                0x53ff
            );
        }
    }

    #[test]
    fn stuffing_all_ones_hits_ff_boundary() {
        // A long run of 1 bits forces 0xFF bytes and the 7-bit follow-on.
        for nbits in 1u32..=40 {
            let mut bw = PacketBitWriter::new();
            for _ in 0..nbits {
                bw.put_bit(1);
            }
            let bytes = bw.finish();
            assert_ne!(bytes.last(), Some(&0xFF), "ends with 0xFF at n={nbits}");
            // Every byte following a 0xFF must have its MSB clear.
            for w in bytes.windows(2) {
                if w[0] == 0xFF {
                    assert_eq!(w[1] & 0x80, 0, "stuffed byte MSB set");
                }
            }
            let mut br = PacketBitReader::new(&bytes);
            for _ in 0..nbits {
                assert_eq!(br.read_bit().unwrap(), 1);
            }
        }
    }

    #[test]
    fn reader_truncation_errors() {
        let mut bw = PacketBitWriter::new();
        for _ in 0..20 {
            bw.put_bit(1);
        }
        let bytes = bw.finish();
        // A reader over an empty slice must error rather than panic.
        let mut br = PacketBitReader::new(&[]);
        assert!(br.read_bit().is_err());
        // Reading more bits than the buffer holds errors.
        let mut br = PacketBitReader::new(&bytes);
        let mut errored = false;
        for _ in 0..(bytes.len() * 8 + 16) {
            if br.read_bit().is_err() {
                errored = true;
                break;
            }
        }
        assert!(errored);
    }

    #[test]
    fn num_passes_roundtrip_full_range() {
        for n in 1u32..=164 {
            let mut bw = PacketBitWriter::new();
            write_num_passes(&mut bw, n);
            let bytes = bw.finish();
            let mut br = PacketBitReader::new(&bytes);
            assert_eq!(read_num_passes(&mut br).unwrap(), n, "n={n}");
        }
    }

    // -- packet round-trips -------------------------------------------------

    /// Build the resolution-0 band list (single LL band) plus a matching
    /// grid via geometry, for the given tile.
    fn ll_band(w: u32, h: u32, levels: u8, xcb: u8, ycb: u8) -> Band {
        let g = build_geometry(w, h, levels, xcb, ycb);
        g.resolutions[0].bands[0].clone()
    }

    /// Deterministic synthetic coded block.
    fn synth(num_bitplanes: u32, num_passes: u32, len: usize, fill: u8) -> CodedBlock {
        CodedBlock {
            whole_layer: None,
            mixed_ht: false,
            data: vec![fill; len],
            plane_ends: Vec::new(),
            segments: vec![(num_passes, len)],
            num_passes,
            num_bitplanes,
        }
    }

    #[test]
    fn whole_blocks_skip_empty_layers_and_never_repeat() {
        let bands = [ll_band(32, 16, 0, 4, 4)];
        let blocks = [1, 3].map(|i| {
            let mut block = synth(1, 1, 5, i as u8);
            block.whole_layer = Some(i);
            Some(block)
        });
        let mut encoder = [PrecinctState::new(2, 1)];
        let mut decoder = [PrecinctState::new(2, 1)];
        encoder[0].coding = BlockCoding::Ht;
        decoder[0].coding = BlockCoding::Ht;
        for index in 0..=4 {
            let mut packet = Vec::new();
            let layer = Layer {
                index,
                previews: &[4, 3, 2, 1],
                eph: false,
            };
            write_packet(
                &mut encoder,
                &bands,
                &[&blocks],
                &[8],
                layer,
                None,
                &mut packet,
            )
            .unwrap();
            let (decoded, used) =
                read_packet(index as u32, &mut decoder, &bands, &[8], &packet).unwrap();
            if index % 2 == 0 {
                assert_eq!(packet, [0]);
            } else {
                assert_eq!(&packet[used..], &[index as u8; 5]);
            }
            for (k, block) in decoded[0].iter().enumerate() {
                assert_eq!(block.is_some(), index == 2 * k + 1);
            }
        }
    }

    #[test]
    fn mixed_length_discriminator_persists_across_packets() {
        let bands = [ll_band(16, 16, 0, 4, 4)];
        for (first, ht) in [(5, true), (13, false)] {
            let mut states = [PrecinctState::new(1, 1)];
            states[0].coding = BlockCoding::Mixed;
            // Two packets of placeholders, followed by cleanup and
            // refinement. The last length has the opposite leading bit.
            for (layer, passes, size) in [(0, 1, 0), (1, 2, 0), (2, 1, first), (3, 1, 15 - first)] {
                let mut bw = PacketBitWriter::new();
                bw.put_bits(3, 2);
                if layer == 0 {
                    bw.put_bit(1);
                }
                write_num_passes(&mut bw, passes);
                if layer == 2 {
                    bw.put_bit(1);
                }
                bw.put_bit(0);
                bw.put_bits(size, if layer == 0 { 3 } else { 4 });
                let data = bw.finish();
                let (blocks, used) = read_packet(layer, &mut states, &bands, &[8], &data).unwrap();
                let block = blocks[0][0].as_ref().unwrap();
                assert_eq!(used, data.len());
                assert_eq!(block.len, size as usize);
                assert_eq!(states[0].uses_ht[0], (layer >= 2).then_some(ht));
                if layer >= 2 {
                    assert_eq!(block.ht, ht);
                }
            }
        }
    }

    #[test]
    fn ht_placeholders_and_split_refinement() {
        let bands = [ll_band(16, 16, 0, 4, 4)];
        let mut states = [PrecinctState::new(1, 1)];
        states[0].coding = BlockCoding::Ht;
        // Two placeholders in layer 0. Layer 1 adds another placeholder,
        // cleanup, and SigProp. Layer 2 completes MagRef and skips a set
        // before the last cleanup. Length fields are written independently
        // of the encoder to exercise arbitrary segment boundaries.
        for (layer, passes, fields, expected) in [
            (0, 2, vec![(0, 4)], vec![(2, 0)]),
            (1, 3, vec![(12, 4), (3, 3)], vec![(2, 12), (1, 3)]),
            (
                2,
                5,
                vec![(2, 3), (0, 3), (0, 4), (6, 3)],
                vec![(1, 2), (1, 0), (2, 0), (1, 6)],
            ),
        ] {
            let mut bw = PacketBitWriter::new();
            bw.put_bits(3, 2); // packet and block inclusion
            if layer == 0 {
                bw.put_bit(1);
            } // zero skipped planes
            write_num_passes(&mut bw, passes);
            bw.put_bit(0);
            for (value, bits) in fields {
                bw.put_bits(value, bits);
            }
            let data = bw.finish();
            let (blocks, used) = read_packet(layer, &mut states, &bands, &[12], &data).unwrap();
            assert_eq!(used, data.len());
            assert_eq!(blocks[0][0].as_ref().unwrap().segments, expected);
        }
    }

    #[test]
    fn empty_packet_roundtrip() {
        let band = ll_band(64, 64, 0, 6, 6); // 64x64 single LL, one code-block
        let bands = [band];
        let mb = [18u32];
        let blocks: Vec<Option<CodedBlock>> = vec![None];
        let mut states = vec![PrecinctState::new(bands[0].cb_grid_w, bands[0].cb_grid_h)];

        let mut out = Vec::new();
        write_packet(
            &mut states,
            &bands,
            &[&blocks],
            &mb,
            Layer::default(),
            None,
            &mut out,
        )
        .unwrap();
        assert_eq!(out, vec![0x00], "empty packet is a single zero byte");

        let mut rstates = vec![PrecinctState::new(bands[0].cb_grid_w, bands[0].cb_grid_h)];
        let (contribs, consumed) = read_packet(0, &mut rstates, &bands, &mb, &out).unwrap();
        assert_eq!(consumed, 1);
        assert_eq!(contribs, vec![vec![None]]);
    }

    #[test]
    fn single_block_included_roundtrip() {
        let band = ll_band(64, 64, 0, 6, 6);
        let bands = [band];
        let mb = [18u32];
        let coded = synth(7, 19, 42, 0xAB);
        let blocks = vec![Some(coded.clone())];
        let mut states = vec![PrecinctState::new(bands[0].cb_grid_w, bands[0].cb_grid_h)];

        let mut out = Vec::new();
        write_packet(
            &mut states,
            &bands,
            &[&blocks],
            &mb,
            Layer::default(),
            None,
            &mut out,
        )
        .unwrap();

        let mut rstates = vec![PrecinctState::new(bands[0].cb_grid_w, bands[0].cb_grid_h)];
        let (contribs, header_len) = read_packet(0, &mut rstates, &bands, &mb, &out).unwrap();
        let c = contribs[0][0].as_ref().unwrap();
        assert_eq!(c.num_passes, 19);
        assert_eq!(c.zero_bitplanes, 18 - 7);
        assert_eq!(c.len, 42);
        // Body follows the header.
        assert_eq!(&out[header_len..header_len + c.len], coded.data.as_slice());
        assert_eq!(out.len(), header_len + 42);
    }

    /// A multi-block band (small code-blocks so the grid is > 1x1).
    fn grid_band() -> Band {
        // 64x64 tile, 0 levels, 4x4 code-blocks → 16x16 grid on the LL band.
        ll_band(64, 64, 0, 2, 2)
    }

    fn run_packet_case(
        band: &Band,
        mb: u32,
        blocks: &[Option<CodedBlock>],
    ) -> (Vec<Vec<Option<BlockContribution>>>, Vec<u8>) {
        let bands = std::slice::from_ref(band);
        let mbv = [mb];
        let mut states = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
        let mut out = Vec::new();
        write_packet(
            &mut states,
            bands,
            &[blocks],
            &mbv,
            Layer::default(),
            None,
            &mut out,
        )
        .unwrap();

        let mut rstates = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
        let (contribs, header_len) = read_packet(0, &mut rstates, bands, &mbv, &out).unwrap();

        // Verify bodies and lengths against the encoder input.
        let mut body_pos = header_len;
        for (k, blk) in blocks.iter().enumerate() {
            match (
                &contribs[0][k],
                blk.as_ref().is_some_and(|b| b.num_bitplanes > 0),
            ) {
                (Some(c), true) => {
                    let coded = blk.as_ref().unwrap();
                    assert_eq!(c.num_passes, coded.num_passes);
                    assert_eq!(c.zero_bitplanes, mb - coded.num_bitplanes);
                    assert_eq!(c.len, coded.data.len());
                    assert_eq!(&out[body_pos..body_pos + c.len], coded.data.as_slice());
                    body_pos += c.len;
                }
                (None, false) => {}
                _ => panic!("inclusion mismatch at block {k}"),
            }
        }
        assert_eq!(body_pos, out.len(), "bodies must fill the packet exactly");
        (contribs, out)
    }

    #[test]
    fn multi_block_mixed_inclusion() {
        let band = grid_band();
        let n = (band.cb_grid_w * band.cb_grid_h) as usize;
        assert!(n > 1);
        let mb = 20u32;
        // Include a scattered subset with varying pass counts / lengths.
        let mut blocks: Vec<Option<CodedBlock>> = vec![None; n];
        blocks[0] = Some(synth(3, 7, 1, 0x01));
        blocks[n / 3] = Some(synth(12, 34, 200, 0x02));
        blocks[n / 2] = Some(synth(1, 1, 5, 0x03));
        blocks[n - 1] = Some(synth(20, 58, 999, 0x04));
        run_packet_case(&band, mb, &blocks);
    }

    #[test]
    fn truncation_at_every_byte_errors() {
        let band = grid_band();
        let n = (band.cb_grid_w * band.cb_grid_h) as usize;
        let mb = 20u32;
        let mut blocks: Vec<Option<CodedBlock>> = vec![None; n];
        blocks[1] = Some(synth(9, 25, 300, 0x55));
        blocks[n - 2] = Some(synth(4, 10, 7, 0xAA));

        let bands = std::slice::from_ref(&band);
        let mbv = [mb];
        let mut states = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
        let mut out = Vec::new();
        write_packet(
            &mut states,
            bands,
            &[&blocks],
            &mbv,
            Layer::default(),
            None,
            &mut out,
        )
        .unwrap();

        // Header-parse over every truncation must be Ok-or-Err, never panic.
        for cut in 0..out.len() {
            let mut rstates = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
            let _ = read_packet(0, &mut rstates, bands, &mbv, &out[..cut]);
        }
        // The full buffer parses.
        let mut rstates = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
        assert!(read_packet(0, &mut rstates, bands, &mbv, &out).is_ok());
    }

    #[test]
    fn sequential_packets_shared_buffer() {
        // Several packets over three different bands, concatenated into one
        // stream and read back in order (mirrors the tile-pipeline layout).
        let g = build_geometry(64, 64, 2, 3, 3);
        let mut stream = Vec::new();
        let mut plan: Vec<(Band, u32, Vec<Option<CodedBlock>>, usize)> = Vec::new();

        for res in &g.resolutions {
            for band in &res.bands {
                if band.rect.is_empty() {
                    continue;
                }
                let n = (band.cb_grid_w * band.cb_grid_h) as usize;
                let mb = 22u32;
                let mut blocks: Vec<Option<CodedBlock>> = vec![None; n];
                // Include the first and last block of each band.
                blocks[0] = Some(synth(6, 16, 40 + n, 0x11));
                if n > 1 {
                    blocks[n - 1] = Some(synth(2, 4, 17, 0x22));
                }
                let bands = std::slice::from_ref(band);
                let mbv = [mb];
                let mut states = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
                let header_start = stream.len();
                write_packet(
                    &mut states,
                    bands,
                    &[&blocks],
                    &mbv,
                    Layer::default(),
                    None,
                    &mut stream,
                )
                .unwrap();
                plan.push((band.clone(), mb, blocks, header_start));
            }
        }

        // Read them all back sequentially.
        let mut pos = 0usize;
        for (band, mb, blocks, header_start) in &plan {
            assert_eq!(*header_start, pos);
            let bands = std::slice::from_ref(band);
            let mbv = [*mb];
            let mut rstates = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
            let (contribs, header_len) =
                read_packet(0, &mut rstates, bands, &mbv, &stream[pos..]).unwrap();
            let mut body_pos = pos + header_len;
            for (k, blk) in blocks.iter().enumerate() {
                if let Some(coded) = blk {
                    let c = contribs[0][k].as_ref().unwrap();
                    assert_eq!(c.len, coded.data.len());
                    assert_eq!(&stream[body_pos..body_pos + c.len], coded.data.as_slice());
                    body_pos += c.len;
                }
            }
            pos = body_pos;
        }
        assert_eq!(pos, stream.len());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn prop_header_roundtrip(
            seed in any::<u64>(),
            mb in 4u32..=30,
        ) {
            // 32x32 LL band with 4x4 code-blocks → 8x8 grid.
            let band = ll_band(32, 32, 0, 2, 2);
            let n = (band.cb_grid_w * band.cb_grid_h) as usize;
            let mut rng = seed | 1;
            let mut next = || {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                rng >> 33
            };
            let mut blocks: Vec<Option<CodedBlock>> = Vec::with_capacity(n);
            for _ in 0..n {
                if next() % 3 == 0 {
                    blocks.push(None);
                } else {
                    let nb = 1 + (next() as u32 % mb.max(1)); // 1..=mb
                    let nb = nb.min(mb);
                    let max_passes = 3 * nb - 2;
                    let num_passes = 1 + (next() as u32 % max_passes.max(1)).min(163);
                    let len = (next() as usize) % 2000;
                    blocks.push(Some(synth(nb, num_passes.max(1), len, next() as u8)));
                }
            }

            let bands = std::slice::from_ref(&band);
            let mbv = [mb];
            let mut states = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
            let mut out = Vec::new();
            write_packet(&mut states, bands, &[&blocks], &mbv, Layer::default(),None,&mut out).unwrap();

            let mut rstates = vec![PrecinctState::new(band.cb_grid_w, band.cb_grid_h)];
            let (contribs, header_len) = read_packet(0,&mut rstates, bands, &mbv, &out).unwrap();

            let mut body_pos = header_len;
            for (k, blk) in blocks.iter().enumerate() {
                match blk {
                    Some(coded) if coded.num_bitplanes > 0 => {
                        let c = contribs[0][k].as_ref().unwrap();
                        prop_assert_eq!(c.num_passes, coded.num_passes);
                        prop_assert_eq!(c.zero_bitplanes, mb - coded.num_bitplanes);
                        prop_assert_eq!(c.len, coded.data.len());
                        prop_assert_eq!(&out[body_pos..body_pos + c.len], coded.data.as_slice());
                        body_pos += c.len;
                    }
                    _ => prop_assert!(contribs[0][k].is_none()),
                }
            }
            prop_assert_eq!(body_pos, out.len());
        }
    }
}
