use super::{CodecError, Jpeg2kOptions, Quantization, QuantizerSearch};
use crate::{DecodeOptions, PlanarImage};

/// A complete stream with reproducible settings and measured per-layer PSNR.
#[derive(Debug)]
pub struct QualityResult {
    pub bytes: Vec<u8>,
    pub quantization: Quantization,
    /// Component overrides to restore alongside the default quantization.
    pub component_quantization: Vec<Option<Vec<crate::QuantizationStep>>>,
    pub preview_layers: Vec<u8>,
    /// Decibels over all samples. Exact reconstruction gives positive infinity.
    pub psnr: Vec<f64>,
}

/// Encode one layer per increasing, positive PSNR target in dB. A final
/// zero requests exact reconstruction. Leave `preview_layers` empty or set fixed
/// resolution layers with one full-size PSNR target per layer.
/// The search chooses a global quantization scale and whole bit-plane truncations.
/// It checks every layer against the input and fails if no tested schedule
/// meets the targets. It does not guarantee a minimum size or optimal steps.
pub fn encode_psnr(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    targets: &[f64],
) -> Result<QualityResult, CodecError> {
    select(
        options,
        targets,
        |opts, bytes| crate::encode(pixels, width, height, opts, bytes),
        |bytes, opts| {
            let (decoded, _, _) = crate::decode_with_options(bytes, width, height, opts)?;
            Ok(psnr(pixels, &decoded, options))
        },
    )
}

/// As [encode_psnr], measuring error across all three RGB channels.
pub fn encode_rgb_psnr(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    targets: &[f64],
) -> Result<QualityResult, CodecError> {
    select(
        options,
        targets,
        |opts, bytes| crate::encode_rgb(pixels, width, height, opts, bytes),
        |bytes, opts| {
            let decoded = crate::decode_rgb(bytes, width, height, opts)?;
            Ok(psnr(pixels.as_flattened(), decoded.as_flattened(), options))
        },
    )
}

/// As [encode_psnr], using the native grids and precisions of [crate::encode_planar64].
/// Each stored sample has equal weight. Errors are normalized by each
/// component's full range before averaging, without upsampling. Signed
/// samples use sign-extended two's complement words. A positive final target
/// permits scalar quantization if the reversible coefficients overflow.
pub fn encode_planar_psnr(
    image: &PlanarImage<u64>,
    options: &Jpeg2kOptions,
    targets: &[f64],
) -> Result<QualityResult, CodecError> {
    encode_planar_psnr_parallel(
        image,
        options,
        targets,
        options.threads.map_or(1, usize::from),
    )
}

/// Like [encode_planar_psnr], with up to `threads` workers per candidate,
/// including the caller. Zero is invalid. Search order is unchanged.
pub fn encode_planar_psnr_parallel(
    image: &PlanarImage<u64>,
    options: &Jpeg2kOptions,
    targets: &[f64],
    threads: usize,
) -> Result<QualityResult, CodecError> {
    let options = super::planar::options(image, options);
    select(
        &options,
        targets,
        |opts, bytes| crate::encode_planar64_parallel(image, opts, threads, bytes),
        |bytes, opts| {
            let decoded = crate::decode_planar64_parallel(bytes, opts, threads)?;
            if image.components.len() != decoded.components.len() {
                return Err(CodecError::InvalidData(
                    "PSNR component count mismatch".into(),
                ));
            }
            let mut error = 0.;
            let mut count = 0;
            for (a, b) in image.components.iter().zip(&decoded.components) {
                if (a.width, a.height, a.precision, a.signed, a.sampling)
                    != (b.width, b.height, b.precision, b.signed, b.sampling)
                {
                    return Err(CodecError::InvalidData(
                        "PSNR component layout mismatch".into(),
                    ));
                }
                // Both signed and unsigned values fit i64 after input
                // validation (up to 38 bits). Squared errors can exceed u64.
                let sum: u128 = a
                    .samples
                    .iter()
                    .zip(&b.samples)
                    .map(|(&x, &y)| u128::from((x as i64).abs_diff(y as i64)).pow(2))
                    .sum();
                let peak = ((1u64 << a.precision) - 1) as f64;
                error += sum as f64 / (peak * peak);
                count += a.samples.len();
            }
            Ok(10. * (count as f64 / error).log10())
        },
    )
}

fn psnr(input: &[u16], output: &[u16], opts: &Jpeg2kOptions) -> f64 {
    let value = |v: u16| {
        if opts.signed {
            i64::from(v as i16)
        } else {
            i64::from(v)
        }
    };
    let error: u64 = input
        .iter()
        .zip(output)
        .map(|(&a, &b)| value(a).abs_diff(value(b)).pow(2))
        .sum();
    if error == 0 {
        return f64::INFINITY;
    }
    let peak = f64::from((1u32 << opts.precision) - 1);
    10.0 * (peak * peak * input.len() as f64 / error as f64).log10()
}

fn select(
    options: &Jpeg2kOptions,
    targets: &[f64],
    encode: impl Fn(&Jpeg2kOptions, &mut Vec<u8>) -> Result<(), CodecError>,
    measure: impl Fn(&[u8], DecodeOptions) -> Result<f64, CodecError>,
) -> Result<QualityResult, CodecError> {
    let invalid = || CodecError::InvalidData("invalid PSNR layer targets".into());
    let (&last, previews) = targets.split_last().ok_or_else(invalid)?;
    let max_skip = options.max_preview_skip();
    if !super::accepts_layers(options, targets.len())
        || targets.iter().any(|v| !v.is_finite() || *v < 0.)
        || previews.contains(&0.)
        || targets.windows(2).any(|v| v[1] != 0. && v[0] >= v[1])
    {
        return Err(invalid());
    }
    let mut opts = options.clone();
    let search = QuantizerSearch(options);
    if !options.resolution_layers {
        opts.preview_layers = (1..=previews.len() as u8).rev().collect();
    }
    let quality = |bytes: &[u8], layer: usize| {
        measure(
            bytes,
            DecodeOptions {
                high_throughput: options.high_throughput,
                threads: options.threads,
                max_layers: std::num::NonZeroU16::new((layer + 1) as u16),
                ..Default::default()
            },
        )
    };
    let mut bytes = Vec::new();
    // First try the finest available previews with the caller's quantizer.
    // Keep the smallest tested final stream that meets its quality floor.
    if last == 0. {
        opts.quantization = Quantization::Reversible;
        opts.component_quantization.clear();
    }
    let mut best = None;
    let mut size = 0;
    let mut test = |opts: &Jpeg2kOptions| -> Result<bool, CodecError> {
        bytes.clear();
        encode(opts, &mut bytes)?;
        // A quantizer that barely satisfies the final layer can miss a
        // preview even with the minimum possible truncation for that layer.
        for (layer, &target) in targets.iter().enumerate().rev() {
            let score = quality(&bytes, layer)?;
            if score < target || (target == 0. && !score.is_infinite()) {
                return Ok(false);
            }
        }
        if best.is_none() || size > bytes.len() {
            size = bytes.len();
            best = Some((
                opts.quantization.clone(),
                opts.component_quantization.clone(),
            ));
        }
        Ok(true)
    };
    let initial_fit = super::candidate_fit(test(&opts), &opts, last > 0.)?;
    if last != 0. {
        let mut low = 0;
        let end = search.end();
        let mut high = end;
        while low < high {
            let index = low + (high - low) / 2;
            search.apply(&mut opts, index);
            match test(&opts) {
                // A full HT buffer calls for coarser steps, just like a
                // successful probe, but does not install a candidate.
                Ok(true) | Err(CodecError::HtBlockCapacity(_)) => high = index,
                Ok(false) => low = index + 1,
                Err(error) => return Err(error),
            }
        }
        // No scalar probe succeeded. PSNR need not be monotone: a coarser
        // step can align the reconstruction midpoints with the input. This
        // matters especially above 31 bits, where the exponent cap leaves
        // large gaps even at the finest step. Sample the last exponent at
        // eighth intervals before reporting a miss.
        if !initial_fit && low == end && opts.precision > 31 {
            for eighth in 1..8 {
                search.apply(&mut opts, end - 1 - eighth * 256);
                if super::candidate_fit(test(&opts), &opts, true)? {
                    break;
                }
            }
        }
    }
    let missed = || CodecError::InvalidData("no tested encoding meets the PSNR targets".into());
    (opts.quantization, opts.component_quantization) = best.ok_or_else(missed)?;
    // Resolution previews have already been measured at their fixed boundaries.
    let previews = if options.resolution_layers {
        &[][..]
    } else {
        previews
    };
    let mut ceiling = max_skip;
    for (layer, &target) in previews.iter().enumerate() {
        let mut low = opts.preview_layers[layer];
        let mut high = ceiling;
        while low < high {
            let skip = low + (high - low).div_ceil(2);
            opts.preview_layers[layer] = skip;
            bytes.clear();
            encode(&opts, &mut bytes)?;
            if quality(&bytes, layer)? >= target {
                low = skip;
            } else {
                high = skip - 1;
            }
        }
        opts.preview_layers[layer] = low;
        ceiling = low - 1;
    }
    bytes.clear();
    encode(&opts, &mut bytes)?;
    let mut psnr = Vec::with_capacity(targets.len());
    for (layer, &target) in targets.iter().enumerate() {
        let score = quality(&bytes, layer)?;
        if score < target || (target == 0. && !score.is_infinite()) {
            return Err(missed());
        }
        psnr.push(score);
    }
    Ok(QualityResult {
        bytes,
        quantization: opts.quantization,
        component_quantization: opts.component_quantization,
        preview_layers: opts.preview_layers,
        psnr,
    })
}
