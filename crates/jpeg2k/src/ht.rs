//! T.814 HT block coding. The packet layer counts missing MSBs from
//! the subband's Kmax, not from the width of the i64 coefficient.
#[cfg(any(feature = "encode", test))]
use crate::ebcot::CodedBlock;
use crate::{ebcot::BlockInput, error::CodecError};
use htj2k::coding::decode_codeblock64;
#[cfg(any(feature = "encode", test))]
use htj2k::coding::encode_codeblock64;

#[cfg(any(feature = "encode", test))]
mod refinement;

// The 64-bit block decoder reads at most 57 MagSgn bits per sample.
// A cleanup can consume missing_msbs + 2, including the sign bit.
// Strip unused leading zero planes only from the backend word layout.
// Shifting the input and the cleanup binary point by the same amount
// leaves every quantized magnitude unchanged. Packet tags keep the
// original subband budget. On decode the reduced missing_msbs also
// bounds U_q before the backend fetches any MagSgn bits for the quad.
const MAX_MAGNITUDE_BITS: u32 = 56;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid HT code-block".into())
}

#[cfg(any(feature = "encode", test))]
pub(crate) fn encode(
    coeffs: &[i128],
    w: usize,
    h: usize,
    mb: u32,
    options: &crate::Jpeg2kOptions,
    vertical_causal: bool,
) -> Result<Option<CodedBlock>, CodecError> {
    let attempt = |refine| encode_set(coeffs, w, h, mb, options, vertical_causal, refine);
    match attempt(options.ht_single_layer_refinement) {
        // Move the low bit into a separate refinement segment when the
        // cleanup scratch buffer fills. Keep split preview schedules intact.
        Err(CodecError::HtBlockCapacity(_))
            if !options.ht_single_layer_refinement
                && (options.preview_layers.is_empty() || options.whole_blocks()) =>
        {
            attempt(true)
        }
        result => result,
    }
}

#[cfg(any(feature = "encode", test))]
fn encode_set(
    coeffs: &[i128],
    w: usize,
    h: usize,
    mb: u32,
    options: &crate::Jpeg2kOptions,
    vertical_causal: bool,
    single_layer_refinement: bool,
) -> Result<Option<CodedBlock>, CodecError> {
    let peak = coeffs.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    if peak == 0 {
        return Ok(None);
    }
    if peak >> MAX_MAGNITUDE_BITS != 0 {
        return Err(CodecError::Unsupported(
            "HT coefficient exceeds 56 bits after Maxshift".into(),
        ));
    }
    // Schedule by the actual coefficient peak. A single HT cleanup can
    // represent many magnitude planes regardless of its pass count.
    let whole_layer = options.whole_blocks().then(|| {
        options
            .preview_layers
            .partition_point(|&skip| peak >> skip == 0)
    });
    let previews = if whole_layer.is_some() {
        &[][..]
    } else {
        &options.preview_layers
    };
    let mb = mb.min(MAX_MAGNITUDE_BITS);
    if mb == 0 {
        return Err(invalid());
    }
    // Keep the same bit-plane alignment relative to the sign bit in both
    // representations. Only the 32-bit backend has an AVX2 cleanup kernel.
    #[cfg(all(feature = "htj2k-simd", target_arch = "x86_64"))]
    let narrow = (mb <= 30).then(|| {
        coeffs
            .iter()
            .map(|&v| ((v < 0) as u32) << 31 | (v.unsigned_abs() as u32) << (31 - mb))
            .collect::<Vec<_>>()
    });
    let wide = std::cell::OnceCell::new();
    let cleanup = |missing, out: &mut Vec<u8>| {
        let (width, height) = (w as u32, h as u32);
        #[cfg(all(feature = "htj2k-simd", target_arch = "x86_64"))]
        if let Some(words) = &narrow {
            // The narrow encoder has a smaller MagSgn buffer. On overflow it
            // appends nothing, so retry at full capacity before changing passes.
            match htj2k::coding::encode_codeblock32(words, missing, 1, width, height, width, out) {
                Err(e) if matches!(e.code(), 0x00020005 | 0x00020006) => {}
                result => return result,
            }
        }
        let words = wide.get_or_init(|| {
            coeffs
                .iter()
                .map(|&v| ((v < 0) as u64) << 63 | (v.unsigned_abs() as u64) << (63 - mb))
                .collect::<Vec<_>>()
        });
        encode_codeblock64(words, missing, 1, width, height, width, out)
    };
    let mut data = Vec::new();
    // Empty intervening sets advance S_blk without adding body bytes.

    // For a single packet, omit the coarse cleanup entirely when isolated
    // low bits would require a second cleanup. Some readers support one set only.
    let mut refinement = if peak >= 2 && (single_layer_refinement || previews.last() == Some(&1)) {
        refinement::encode(coeffs, w, h, vertical_causal)
    } else {
        None
    };
    let top = previews
        .iter()
        .copied()
        .map(u32::from)
        .find(|&skip| peak >> skip != 0)
        .unwrap_or(u32::from(single_layer_refinement && refinement.is_some()));
    let mut segments = Vec::new();
    let mut plane_ends = Vec::new();
    let mut num_passes = 3 * top + 1;
    for skip in (0..=top).rev() {
        // When the last preview omitted just the low bit, finish its HT
        // set with SigProp and MagRef instead of repeating the cleanup.
        if skip == 0 && top > 0 {
            if let Some(bytes) = refinement.take() {
                segments.push((2, bytes.len()));
                data.extend(bytes);
                num_passes -= 1;
                break;
            }
        }
        if skip != top {
            segments.push((2, 0));
        }
        let before = data.len();
        if skip == top || skip == 0 || previews.contains(&(skip as u8)) {
            cleanup(mb - 1 - skip, &mut data).map_err(|e| match e.code() {
                // Fixed MEL, VLC and MagSgn buffer capacities.
                0x00020001..=0x00020006 => CodecError::HtBlockCapacity(e.to_string()),
                _ => CodecError::InvalidData(format!("HT block encoding: {e}")),
            })?;
        }
        segments.push((1, data.len() - before));
        plane_ends.push(data.len());
    }
    Ok(Some(CodedBlock {
        whole_layer,
        mixed_ht: false,
        data,
        segments,
        plane_ends,
        num_passes,
        num_bitplanes: top + 1,
    }))
}

/// Use the smaller encodable payload, keeping the first HT length
/// distinguishable from an MQ length in the packet header.
#[cfg(any(feature = "encode", test))]
pub(crate) fn choose_mixed(
    ht: Result<Option<CodedBlock>, CodecError>,
    mq: impl FnOnce() -> CodedBlock,
    mq_limit: u8,
) -> Result<Option<CodedBlock>, CodecError> {
    let mq_limit = u32::from(mq_limit);
    let mut ht = match ht {
        Ok(None) => return Ok(None),
        Ok(Some(block)) => block,
        // The HT backend has fixed precision and scratch buffer limits.
        Err(e @ (CodecError::Unsupported(_) | CodecError::HtBlockCapacity(_))) => {
            let mq = mq();
            if mq.num_bitplanes > mq_limit {
                return Err(e);
            }
            return Ok(Some(mq));
        }
        Err(e) => return Err(e),
    };
    let mq = mq();
    if !mq.data.is_empty() && mq.data.len() < ht.data.len() && mq.num_bitplanes <= mq_limit {
        return Ok(Some(mq));
    }
    ht.mixed_ht = true;
    Ok(Some(ht))
}

pub(crate) fn decode<T: Default + Copy>(
    block: &BlockInput<'_>,
    w: usize,
    h: usize,
    mb: u32,
    magnitude_bits: u32,
    reconstruct: impl Fn(i64, bool) -> T,
) -> Result<Vec<T>, CodecError> {
    let mb = mb.min(MAX_MAGNITUDE_BITS);
    if mb == 0 || !(1..=mb).contains(&block.planes) || block.roi > 37 {
        return Err(invalid());
    }
    // T.814 B.3. Count placeholder passes towards S_blk. The first
    // cleanup can share a segment with them. Refinement bytes for one
    // set can arrive in separate packets, but are contiguous here.
    let mut pass = 0;
    let mut offset = 0;
    let mut selected = None;
    for &(count, len) in &block.segments {
        pass += count;
        let set = (pass - 1) / 3;
        if pass % 3 == 1 {
            if len != 0 {
                if !(2..65535).contains(&len) {
                    return Err(invalid());
                }
                selected = Some((set, offset, len, 0, 1));
            }
        } else if let Some((id, _, _, bytes, passes)) = &mut selected {
            if *id == set {
                *bytes += len;
                if *bytes >= 2047 {
                    return Err(invalid());
                }
                if *bytes != 0 {
                    *passes = pass - 3 * set;
                }
            } else if len != 0 {
                return Err(invalid());
            }
        } else if len != 0 {
            return Err(invalid());
        }
        offset += len;
    }
    let Some((set, start, first, other, passes)) = selected else {
        return Ok(vec![T::default(); w * h]);
    };
    let failed = || {
        if let Some(count) = block.concealed_blocks {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Ok(vec![T::default(); w * h]);
        }
        Err(invalid())
    };
    let sample = |word: u64| {
        let twice = ((word & (u64::MAX >> 1)) >> (62 - mb)) as i64;
        // Maxshift acts on the magnitude before sign restoration.
        // Keep the fractional bit for irreversible synthesis.
        let twice = if block.roi != 0 && twice >> 1 >= 1i64 << block.roi {
            twice >> block.roi
        } else {
            twice
        };
        let value = twice >> 1;
        if value >= 1i64 << magnitude_bits {
            return Err(invalid());
        }
        Ok(reconstruct(
            if word >> 63 != 0 { -value } else { value },
            twice & 1 != 0,
        ))
    };
    let bytes = &block.bytes[start..start + first + other];
    let missing = mb - block.planes + set;
    let first = u32::try_from(first).map_err(|_| invalid())?;
    let other = u32::try_from(other).map_err(|_| invalid())?;
    let (width, height) = (w as u32, h as u32);
    let causal = block.style.vertical_causal;

    // At 29 missing MSBs the narrow backend drops refinement passes.
    // Widen the sign-magnitude word before Maxshift to retain the midpoint.
    #[cfg(all(feature = "htj2k-simd", target_arch = "x86_64"))]
    if mb <= 30 && (missing < 29 || (missing == 29 && passes == 1)) {
        let mut words = vec![0u32; w * h];
        if !htj2k::coding::decode_codeblock32(
            bytes, &mut words, missing, passes, first, other, width, height, width, causal,
        ) {
            return failed();
        }
        return words
            .into_iter()
            .map(|word| sample(u64::from(word) << 32))
            .collect();
    }
    let mut words = vec![0u64; w * h];
    if !decode_codeblock64(
        bytes, &mut words, missing, passes, first, other, width, height, width, causal,
    ) {
        return failed();
    }
    words.into_iter().map(sample).collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn normalized_cleanup_matches_full_width_backend() {
    let coeffs = [1i128 << 55, -(1 << 54), 17, -1];
    let words = coeffs.map(|v| ((v < 0) as u64) << 63 | (v.unsigned_abs() as u64) << 2);
    let mut original = Vec::new();
    encode_codeblock64(&words, 60, 1, 2, 2, 2, &mut original).unwrap();
    let normalized = encode(&coeffs, 2, 2, 61, &Default::default(), false)
        .unwrap()
        .unwrap();
    assert_eq!(normalized.data, original);
}
