use super::{ratio, select_bytes, CodecError, Jpeg2kOptions, LayerResult, RateResult};
use crate::PlanarImage;

pub(super) fn options(image: &PlanarImage<u64>, opts: &Jpeg2kOptions) -> Jpeg2kOptions {
    let mut opts = opts.clone();
    opts.precision = image
        .components
        .iter()
        .map(|c| c.precision)
        .max()
        .unwrap_or(0);
    opts
}

fn bits(image: &PlanarImage<u64>) -> f64 {
    image
        .components
        .iter()
        .map(|c| c.samples.len() as f64 * f64::from(c.precision))
        .sum()
}

/// As [super::encode], using the signedness, precision and native grids
/// of [crate::encode_planar64]. The widest plane sets the search range.
/// Reversible coefficient overflow and HT scratch exhaustion also trigger
/// the lossy search. The requested block dimensions are preserved.
pub fn encode_planar(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    target_bytes: usize,
) -> Result<RateResult, CodecError> {
    encode_planar_parallel(
        image,
        opts,
        target_bytes,
        opts.threads.map_or(1, usize::from),
    )
}

/// Like [encode_planar], with up to `threads` workers per candidate,
/// including the caller. Zero is invalid. Search order is unchanged.
pub fn encode_planar_parallel(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    target_bytes: usize,
    threads: usize,
) -> Result<RateResult, CodecError> {
    select_bytes(&options(image, opts), target_bytes, true, |opts, out| {
        crate::encode_planar64_parallel(image, opts, threads, out)
    })
}

/// As [super::encode_ratio], counting each native plane at its own
/// resolution and precision, without sample word padding.
pub fn encode_planar_ratio(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    ratio: f64,
) -> Result<RateResult, CodecError> {
    encode_planar_ratio_parallel(image, opts, ratio, opts.threads.map_or(1, usize::from))
}

/// Like [encode_planar_ratio], with up to `threads` workers per candidate,
/// including the caller. Zero is invalid. Search order is unchanged.
pub fn encode_planar_ratio_parallel(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    ratio: f64,
    threads: usize,
) -> Result<RateResult, CodecError> {
    encode_planar_parallel(image, opts, ratio::budget(bits(image), ratio)?, threads)
}

/// As [super::encode_ratios], using the same native sample costs as
/// [encode_planar_ratio]. A final ratio of one requests reversible coding.
pub fn encode_planar_ratios(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    ratios: &[f64],
) -> Result<LayerResult, CodecError> {
    encode_planar_ratios_parallel(image, opts, ratios, opts.threads.map_or(1, usize::from))
}

/// Like [encode_planar_ratios], with up to `threads` workers per candidate,
/// including the caller. Zero is invalid. Search order is unchanged.
pub fn encode_planar_ratios_parallel(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    ratios: &[f64],
    threads: usize,
) -> Result<LayerResult, CodecError> {
    ratio::select_layers(bits(image), &options(image, opts), ratios, |opts, out| {
        crate::codestream::encode_planar_counted(image, opts, threads, out)
    })
}

/// Apply cumulative byte ceilings as in [super::encode_layer_bytes] to native
/// component grids. A final zero requests an uncapped lossless layer.
pub fn encode_planar_layer_bytes(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    limits: &[usize],
) -> Result<LayerResult, CodecError> {
    encode_planar_layer_bytes_parallel(image, opts, limits, opts.threads.map_or(1, usize::from))
}

/// Like [encode_planar_layer_bytes], with up to `threads` workers per candidate.
/// Zero workers is invalid.
pub fn encode_planar_layer_bytes_parallel(
    image: &PlanarImage<u64>,
    opts: &Jpeg2kOptions,
    limits: &[usize],
    threads: usize,
) -> Result<LayerResult, CodecError> {
    ratio::select_layer_bytes(&options(image, opts), limits, |opts, out| {
        crate::codestream::encode_planar_counted(image, opts, threads, out)
    })
}
