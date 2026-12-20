//! Target encoded size or measured reconstruction quality using complete streams.
//! Candidate searches run in order. Each candidate uses [Jpeg2kOptions::threads]
//! for tile encoding and PSNR reconstruction. Explicit thread counts override this setting.

mod planar;
mod quality;
mod ratio;
pub use planar::{
    encode_planar, encode_planar_layer_bytes, encode_planar_layer_bytes_parallel,
    encode_planar_parallel, encode_planar_ratio, encode_planar_ratio_parallel,
    encode_planar_ratios, encode_planar_ratios_parallel,
};
pub use quality::{
    encode_planar_psnr, encode_planar_psnr_parallel, encode_psnr, encode_rgb_psnr, QualityResult,
};
pub use ratio::{
    encode_layer_bytes, encode_ratio, encode_ratios, encode_rgb_layer_bytes, encode_rgb_ratio,
    encode_rgb_ratios, LayerResult,
};

use crate::{error::CodecError, Jpeg2kOptions, Quantization, QuantizationStep};

// Resolution layers have fixed boundaries. All other searches choose
// their own thresholds and require an empty initial schedule.
fn accepts_layers(options: &Jpeg2kOptions, count: usize) -> bool {
    if options.resolution_layers {
        !options.preview_layers.is_empty() && options.preview_layers.len() + 1 == count
    } else {
        options.preview_layers.is_empty() && count <= usize::from(options.max_preview_skip()) + 1
    }
}

/// A complete stream and the setting needed to reproduce it.
#[derive(Debug)]
pub struct RateResult {
    pub bytes: Vec<u8>,
    pub quantization: Quantization,
    /// Component overrides to restore alongside the default quantization.
    pub component_quantization: Vec<Option<Vec<crate::QuantizationStep>>>,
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
/// uniform scalar expounded step for shared quantization. With component
/// overrides, scale all step sizes together, rounding and clipping to the
/// representable range. Restore both result tables to reproduce the stream. The callback
/// must encode the same input into the fresh buffer on every call.
///
/// Binary search probes steps from one sample unit through nearly twice
/// the sample range. Encoded lengths can be nonmonotonic, so the returned
/// step is the finest tested fit, with no optimality guarantee. An encoder
/// error propagates immediately. If no probe fits, returns invalid data.
pub fn select(
    options: &Jpeg2kOptions,
    target_bytes: usize,
    encode: impl FnMut(&Jpeg2kOptions, &mut Vec<u8>) -> Result<(), CodecError>,
) -> Result<RateResult, CodecError> {
    select_bytes(options, target_bytes, false, encode)
}

// A smaller quantized magnitude can avoid coefficient or HT scratch overflow.
// Exact requests and the public callback API must still propagate errors.
fn candidate_fit(
    result: Result<bool, CodecError>,
    opts: &Jpeg2kOptions,
    lossy: bool,
) -> Result<bool, CodecError> {
    if lossy
        && (matches!(result, Err(CodecError::HtBlockCapacity(_)))
            || (matches!(opts.quantization, Quantization::Reversible)
                && matches!(result, Err(CodecError::CoefficientOverflow))))
    {
        Ok(false)
    } else {
        result
    }
}

fn select_bytes(
    options: &Jpeg2kOptions,
    target_bytes: usize,
    retry_overflow: bool,
    mut encode: impl FnMut(&Jpeg2kOptions, &mut Vec<u8>) -> Result<(), CodecError>,
) -> Result<RateResult, CodecError> {
    select_fit(options, retry_overflow, |opts, bytes| {
        encode(opts, bytes)?;
        Ok(bytes.len() <= target_bytes)
    })
}

// Profile writers can impose additional per-component payload limits.
pub(crate) fn select_fit(
    options: &Jpeg2kOptions,
    retry_overflow: bool,
    mut encode: impl FnMut(&Jpeg2kOptions, &mut Vec<u8>) -> Result<bool, CodecError>,
) -> Result<RateResult, CodecError> {
    let mut bytes = Vec::new();
    let first = encode(options, &mut bytes);
    if candidate_fit(first, options, retry_overflow)? {
        return Ok(RateResult {
            bytes,
            quantization: options.quantization.clone(),
            component_quantization: options.component_quantization.clone(),
        });
    }
    let mut opts = options.clone();
    let search = QuantizerSearch(options);
    let mut best = None;
    // Increasing the index halves the interval at each exponent boundary.
    let mut low = 0;
    let mut high = search.end();
    while low < high {
        let index = low + (high - low) / 2;
        search.apply(&mut opts, index);
        bytes.clear();
        let fits = encode(&opts, &mut bytes);
        if candidate_fit(fits, &opts, retry_overflow)? {
            best = Some(RateResult {
                bytes: std::mem::take(&mut bytes),
                quantization: opts.quantization.clone(),
                component_quantization: opts.component_quantization.clone(),
            });
            low = index + 1;
        } else {
            high = index;
        }
    }
    best.ok_or_else(|| CodecError::InvalidData("no tested encoding fits the byte budget".into()))
}

fn scalar(index: u32) -> Quantization {
    Quantization::ScalarExpounded(vec![QuantizationStep {
        exponent: (index / 2048) as u8,
        mantissa: 2047 - (index % 2048) as u16,
    }])
}

// Always scale the original steps. Repeated scaling of rounded candidates
// would make the result depend on the order of probes.
struct QuantizerSearch<'a>(&'a Jpeg2kOptions);

impl QuantizerSearch<'_> {
    fn weighted(&self) -> bool {
        self.0.component_quantization.iter().any(Option::is_some)
    }

    fn end(&self) -> u32 {
        if self.weighted() {
            64 * 2048
        } else {
            (u32::from(self.0.precision.min(31)) + 1) * 2048
        }
    }

    fn apply(&self, opts: &mut Jpeg2kOptions, index: u32) {
        if !self.weighted() {
            opts.quantization = scalar(index);
            return;
        }
        opts.quantization.clone_from(&self.0.quantization);
        opts.component_quantization
            .clone_from(&self.0.component_quantization);
        let shift = (index / 2048) as i32 - 31;
        let factor = 4095 - index % 2048;
        let scale = |step: &mut QuantizationStep| {
            // Multiply the two 12-bit significands, then round once.
            let product = (2048 + u32::from(step.mantissa)) * factor;
            let normalize = u32::from(product >= 1 << 23);
            let mut exponent = i32::from(step.exponent) + shift - normalize as i32;
            let mut value = (product + (1024 << normalize)) >> (11 + normalize);
            if value == 4096 {
                value = 2048;
                exponent -= 1;
            }
            step.exponent = exponent.clamp(0, 31) as u8;
            step.mantissa = if exponent < 0 {
                2047
            } else if exponent > 31 {
                0
            } else {
                (value - 2048) as u16
            };
        };
        match &mut opts.quantization {
            Quantization::ScalarExpounded(steps) => steps.iter_mut().for_each(scale),
            Quantization::ScalarDerived(step) => scale(step),
            Quantization::Reversible => return,
        }
        opts.component_quantization
            .iter_mut()
            .flatten()
            .flatten()
            .for_each(scale);
    }
}
