//! Target a byte ceiling by measuring complete Part 1 encodings.
//! This searches a global quantizer, without truncating packets or layers.

use crate::{error::CodecError, Jpeg2kOptions, Quantization, QuantizationStep};

/// A complete stream and the setting needed to reproduce it.
#[derive(Debug)]
pub struct RateResult {
    pub bytes: Vec<u8>,
    pub quantization: Quantization,
}

/// Encode grayscale samples into at most `target_bytes` bytes.
/// See [`select`] for the search policy.
pub fn encode(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    target_bytes: usize,
) -> Result<RateResult, CodecError> {
    select(options, target_bytes, |opts, out| {
        crate::encode(pixels, width, height, opts, out)
    })
}

/// As [`encode`], for RGB triplets.
pub fn encode_rgb(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    target_bytes: usize,
) -> Result<RateResult, CodecError> {
    select(options, target_bytes, |opts, out| {
        crate::encode_rgb(pixels, width, height, opts, out)
    })
}

/// Try the caller's quantization first. If over budget, replace it with a
/// uniform scalar expounded step, preserving all other options. The callback
/// must encode the same input into the fresh buffer on every call.
///
/// Binary search probes steps from one sample unit through nearly twice
/// the sample range. Encoded lengths can be nonmonotonic, so the returned
/// step is the finest tested fit, with no optimality guarantee. An encoder
/// error propagates immediately. If no probe fits, returns invalid data.
pub fn select(
    options: &Jpeg2kOptions,
    target_bytes: usize,
    mut encode: impl FnMut(&Jpeg2kOptions, &mut Vec<u8>) -> Result<(), CodecError>,
) -> Result<RateResult, CodecError> {
    let mut bytes = Vec::new();
    encode(options, &mut bytes)?;
    if bytes.len() <= target_bytes {
        return Ok(RateResult {
            bytes,
            quantization: options.quantization.clone(),
        });
    }
    let mut opts = options.clone();
    let mut best = None;
    // Increasing the index halves the interval at each exponent boundary.
    let mut low = 0;
    let mut high = (u32::from(opts.precision.min(31)) + 1) * 2048;
    while low < high {
        let index = low + (high - low) / 2;
        opts.quantization = Quantization::ScalarExpounded(vec![QuantizationStep {
            exponent: (index / 2048) as u8,
            mantissa: 2047 - (index % 2048) as u16,
        }]);
        bytes.clear();
        encode(&opts, &mut bytes)?;
        if bytes.len() <= target_bytes {
            best = Some(RateResult {
                bytes: std::mem::take(&mut bytes),
                quantization: opts.quantization.clone(),
            });
            low = index + 1;
        } else {
            high = index;
        }
    }
    best.ok_or_else(|| CodecError::InvalidData("no tested encoding fits the byte budget".into()))
}
