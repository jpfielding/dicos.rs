use super::QuantizerSearch;
use super::{CodecError, Jpeg2kOptions, RateResult};

pub(super) fn budget(bits: f64, ratio: f64) -> Result<usize, CodecError> {
    if !ratio.is_finite() || ratio < 1.0 {
        return Err(CodecError::InvalidData(
            "compression ratio must be finite and at least 1".into(),
        ));
    }
    let bytes = (bits / 8.0 / ratio) as usize;
    if bytes == 0 {
        return Err(CodecError::InvalidData(
            "compression ratio leaves no bytes for a codestream".into(),
        ));
    }
    Ok(bytes)
}

/// Target a minimum compression ratio for a complete grayscale codestream.
/// The ratio must be finite and at least one. The byte ceiling is the native
/// sample count times the declared precision divided by eight and by the
/// ratio, rounded down. This includes all headers and preview layers, with
/// no separate per-layer targets. As in [super::select], quantization may
/// become lossy and the chosen setting is not guaranteed optimal.
pub fn encode_ratio(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    ratio: f64,
) -> Result<RateResult, CodecError> {
    let bytes = budget(
        f64::from(width) * f64::from(height) * f64::from(options.precision),
        ratio,
    )?;
    super::encode(pixels, width, height, options, bytes)
}

/// As [encode_ratio], counting three native samples per RGB pixel.
pub fn encode_rgb_ratio(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    ratio: f64,
) -> Result<RateResult, CodecError> {
    let bytes = budget(
        f64::from(width) * f64::from(height) * 3. * f64::from(options.precision),
        ratio,
    )?;
    super::encode_rgb(pixels, width, height, options, bytes)
}

/// One codestream with cumulative layer costs and settings for exact replay.
#[derive(Debug)]
pub struct LayerResult {
    pub bytes: Vec<u8>,
    /// All structural bytes (including packed headers) plus packet payloads
    /// through each layer. These are costs, not offsets into the stream.
    pub layer_bytes: Vec<usize>,
    pub quantization: crate::Quantization,
    /// Component overrides to restore alongside the default quantization.
    pub component_quantization: Vec<Option<Vec<crate::QuantizationStep>>>,
    pub preview_layers: Vec<u8>,
}

/// Encode one quality layer per strictly decreasing compression ratio.
/// A final 1 requests reversible encoding without a byte ceiling, as in
/// OpenJPEG's `-r`. Leave `preview_layers` empty or set fixed resolution
/// layers with one ratio per layer. All other ratios must
/// exceed 1 and bound the cumulative bytes including all structural overhead.
/// Searches whole bit-plane truncations and a global quantization scale. A successful
/// result meets every ceiling, but the search may miss possible schedules.
pub fn encode_ratios(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    ratios: &[f64],
) -> Result<LayerResult, CodecError> {
    layers(pixels.iter().map(|&v| [v]), width, height, options, ratios)
}

/// As [encode_ratios], counting all three channels in the source size.
pub fn encode_rgb_ratios(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    ratios: &[f64],
) -> Result<LayerResult, CodecError> {
    layers(pixels.iter().copied(), width, height, options, ratios)
}

fn layers<const N: usize>(
    pixels: impl ExactSizeIterator<Item = [u16; N]> + Clone,
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    ratios: &[f64],
) -> Result<LayerResult, CodecError> {
    let bits = f64::from(width) * f64::from(height) * N as f64 * f64::from(options.precision);
    select_layers(bits, options, ratios, |opts, out| {
        crate::codestream::encode_counted(pixels.clone(), width, height, opts, out)
    })
}

/// Encode one quality layer per strictly increasing cumulative byte ceiling.
/// A final zero requests an uncapped lossless layer. Leave `preview_layers`
/// empty or set fixed resolution layers with one ceiling per layer.
/// Costs include all structural bytes, even for the first preview.
/// As with [encode_ratios], the search can miss feasible schedules.
pub fn encode_layer_bytes(
    pixels: &[u16],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    limits: &[usize],
) -> Result<LayerResult, CodecError> {
    select_layer_bytes(options, limits, |opts, out| {
        crate::codestream::encode_counted(pixels.iter().map(|&v| [v]), width, height, opts, out)
    })
}

/// As [encode_layer_bytes], with a shared budget across all three channels.
pub fn encode_rgb_layer_bytes(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
    limits: &[usize],
) -> Result<LayerResult, CodecError> {
    select_layer_bytes(options, limits, |opts, out| {
        crate::codestream::encode_counted(pixels.iter().copied(), width, height, opts, out)
    })
}

pub(super) fn select_layer_bytes(
    options: &Jpeg2kOptions,
    limits: &[usize],
    encode: impl Fn(&Jpeg2kOptions, &mut Vec<u8>) -> Result<Vec<usize>, CodecError>,
) -> Result<LayerResult, CodecError> {
    if limits.is_empty()
        || !super::accepts_layers(options, limits.len())
        || limits
            .windows(2)
            .any(|pair| pair[0] == 0 || (pair[1] != 0 && pair[0] >= pair[1]))
    {
        return Err(CodecError::InvalidData(
            "expected increasing byte ceilings and a compatible preview schedule".into(),
        ));
    }
    search(options, limits, encode)
}

pub(super) fn select_layers(
    bits: f64,
    options: &Jpeg2kOptions,
    ratios: &[f64],
    encode: impl Fn(&Jpeg2kOptions, &mut Vec<u8>) -> Result<Vec<usize>, CodecError>,
) -> Result<LayerResult, CodecError> {
    if ratios.is_empty()
        || !super::accepts_layers(options, ratios.len())
        || ratios.windows(2).any(|r| r[0] <= r[1])
    {
        return Err(CodecError::InvalidData(
            "expected decreasing compression ratios and a compatible preview schedule".into(),
        ));
    }
    let limits = ratios
        .iter()
        .map(|&ratio| {
            if ratio == 1. {
                Ok(0)
            } else {
                budget(bits, ratio)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    search(options, &limits, encode)
}

fn search(
    options: &Jpeg2kOptions,
    limits: &[usize],
    encode: impl Fn(&Jpeg2kOptions, &mut Vec<u8>) -> Result<Vec<usize>, CodecError>,
) -> Result<LayerResult, CodecError> {
    let max_skip = options.max_preview_skip();
    let mut opts = options.clone();
    let search = QuantizerSearch(options);
    let exact = limits.last() == Some(&0);
    if exact {
        opts.quantization = crate::Quantization::Reversible;
        opts.component_quantization.clear();
    }
    // Initially defer as many planes as possible to the final layer.
    if !options.resolution_layers {
        opts.preview_layers = (1..=max_skip).rev().take(limits.len() - 1).collect();
    }
    let mut bytes = Vec::new();
    let mut best = None;
    let mut probe = |opts: &Jpeg2kOptions| -> Result<bool, CodecError> {
        bytes.clear();
        let counts = match encode(opts, &mut bytes) {
            Err(CodecError::HtBlockCapacity(_)) if !exact => return Ok(false),
            result => result?,
        };
        if counts
            .iter()
            .zip(limits)
            .any(|(actual, limit)| *limit != 0 && actual > limit)
        {
            return Ok(false);
        }
        best = Some(LayerResult {
            bytes: std::mem::take(&mut bytes),
            layer_bytes: counts,
            quantization: opts.quantization.clone(),
            component_quantization: opts.component_quantization.clone(),
            preview_layers: opts.preview_layers.clone(),
        });
        Ok(true)
    };
    let mut refine = None;
    if !super::candidate_fit(probe(&opts), &opts, !exact)? {
        let missed =
            || CodecError::InvalidData("no tested encoding meets the layer budgets".into());
        if exact {
            return Err(missed());
        }
        let end = search.end();
        let index = finest(&search, &mut opts, 0..end, &mut probe)?.ok_or_else(missed)?;
        // Splitting nonempty contributions costs packet headers and pass
        // terminations. Try one sixteenth of an exponent interval coarser
        // during preview search, then tighten with the new boundaries fixed.
        if !options.resolution_layers && limits.len() > 1 && index > 0 {
            let coarser = index.saturating_sub(2048 / 16);
            search.apply(&mut opts, coarser);
            if probe(&opts)? {
                refine = Some(coarser + 1..index + 1);
            } else {
                search.apply(&mut opts, index);
            }
        }
    }
    if options.resolution_layers {
        return Ok(best.expect("at least one fitting probe"));
    }
    // Refine later layers first. Every probe checks all budgets because
    // packet header and pass termination sizes can change across layers.
    let mut low = 1;
    for layer in (0..opts.preview_layers.len()).rev() {
        let mut high = opts.preview_layers[layer];
        while low < high {
            let mid = low + (high - low) / 2;
            opts.preview_layers[layer] = mid;
            if probe(&opts)? {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        opts.preview_layers[layer] = high;
        low = high + 1;
    }
    if let Some(range) = refine {
        finest(&search, &mut opts, range, &mut probe)?;
    }
    Ok(best.expect("at least one fitting probe"))
}

fn finest(
    search: &QuantizerSearch,
    opts: &mut Jpeg2kOptions,
    range: std::ops::Range<u32>,
    probe: &mut impl FnMut(&Jpeg2kOptions) -> Result<bool, CodecError>,
) -> Result<Option<u32>, CodecError> {
    let (mut low, mut high) = (range.start, range.end);
    let mut chosen = None;
    while low < high {
        let mid = low + (high - low) / 2;
        search.apply(opts, mid);
        if probe(opts)? {
            chosen = Some(mid);
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    if let Some(index) = chosen {
        search.apply(opts, index);
    }
    Ok(chosen)
}
