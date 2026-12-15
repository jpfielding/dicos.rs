//! T.814 HT block coding. The packet layer counts missing MSBs from
//! the subband's Kmax, not from the width of the i64 coefficient.
use crate::{
    ebcot::{BlockInput, CodedBlock},
    error::CodecError,
};
use htj2k::coding::{decode_codeblock64, encode_codeblock64};

mod refinement;

// The 64-bit block decoder reads at most 57 MagSgn bits per sample.
// A cleanup can consume missing_msbs + 2, including the sign bit.
fn check_width(mb: u32) -> Result<(), CodecError> {
    if mb > 56 {
        return Err(CodecError::Unsupported(
            "HT magnitude budget exceeds 56 bits after Maxshift".into(),
        ));
    }
    Ok(())
}

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid HT code-block".into())
}

pub(crate) fn encode(
    coeffs: &[i128],
    w: usize,
    h: usize,
    mb: u32,
    previews: &[u8],
    vertical_causal: bool,
) -> Result<Option<CodedBlock>, CodecError> {
    if coeffs.iter().all(|&v| v == 0) {
        return Ok(None);
    }
    check_width(mb)?;
    if mb < 2 {
        return Err(invalid());
    }
    // gather has checked magnitudes against Mb. Bit 63 holds the sign.
    let words: Vec<_> = coeffs
        .iter()
        .map(|&v| ((v < 0) as u64) << 63 | (v.unsigned_abs() as u64) << (63 - mb))
        .collect();
    let mut data = Vec::new();
    // Empty intervening sets advance S_blk without adding body bytes.
    let peak = coeffs.iter().map(|v| v.unsigned_abs()).max().unwrap();
    let top = previews
        .iter()
        .copied()
        .map(u32::from)
        .find(|&skip| peak >> skip != 0)
        .unwrap_or(0);
    let mut segments = Vec::new();
    let mut plane_ends = Vec::new();
    let mut num_passes = 3 * top + 1;
    for skip in (0..=top).rev() {
        // When the last preview omitted just the low bit, finish its HT
        // set with SigProp and MagRef instead of repeating the cleanup.
        if skip == 0 && top > 0 && previews.last() == Some(&1) {
            if let Some(bytes) = refinement::encode(coeffs, w, h, vertical_causal) {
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
        if skip == 0 || previews.contains(&(skip as u8)) {
            encode_codeblock64(
                &words,
                mb - 1 - skip,
                1,
                w as u32,
                h as u32,
                w as u32,
                &mut data,
            )
            .map_err(|e| match e.code() {
                // Fixed MEL, VLC and MagSgn buffer capacities.
                0x00020001..=0x00020006 => {
                    CodecError::Unsupported(format!("HT block capacity: {e}"))
                }
                _ => CodecError::InvalidData(format!("HT block encoding: {e}")),
            })?;
        }
        segments.push((1, data.len() - before));
        plane_ends.push(data.len());
    }
    Ok(Some(CodedBlock {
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
pub(crate) fn choose_mixed(
    ht: Result<Option<CodedBlock>, CodecError>,
    mq: impl FnOnce() -> CodedBlock,
    previews: &[u8],
) -> Result<Option<CodedBlock>, CodecError> {
    let mut ht = match ht {
        Ok(None) => return Ok(None),
        Ok(Some(block)) => block,
        // The HT backend has fixed precision and scratch buffer limits.
        Err(CodecError::Unsupported(_)) => return Ok(Some(mq())),
        Err(e) => return Err(e),
    };
    let mq = mq();
    // T.800 B.10.6 allows at most 164 passes per packet. A high
    // Maxshift can put more than that in the first populated MQ layer.
    let first_skip = previews
        .iter()
        .copied()
        .map(u32::from)
        .find(|&skip| skip < mq.num_bitplanes)
        .unwrap_or(0);
    let first_passes = 3 * (mq.num_bitplanes - first_skip) - 2;
    if !mq.data.is_empty() && mq.data.len() < ht.data.len() && first_passes <= 164 {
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
    check_width(mb)?;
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
    let mut words = vec![0u64; w * h];
    if !decode_codeblock64(
        &block.bytes[start..start + first + other],
        &mut words,
        mb - block.planes + set,
        passes,
        u32::try_from(first).map_err(|_| invalid())?,
        u32::try_from(other).map_err(|_| invalid())?,
        w as u32,
        h as u32,
        w as u32,
        block.style.vertical_causal,
    ) {
        return Err(invalid());
    }
    words
        .into_iter()
        .map(|word| {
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
        })
        .collect()
}

#[cfg(test)]
mod tests;
