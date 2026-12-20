#![cfg(feature = "encode")]
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions, Quantization};
use std::num::NonZeroU16;

fn check(ht: bool, final_target: f64) {
    let pixels: Vec<_> = (0..32 * 24u16)
        .map(|i| [i % 256, i * 53 % 256, i * 13 % 256])
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.high_throughput = ht;
    // Start too coarse for the final quality floor, forcing a new table search.
    opts.set_rgb_quality_factor(25.).unwrap();
    let targets = [20., final_target];
    let result = rate::encode_rgb_psnr(&pixels, 32, 24, &opts, &targets).unwrap();
    assert_eq!(result.psnr.len(), targets.len());
    if final_target == 0. {
        assert_eq!(result.quantization, Quantization::Reversible);
        assert!(result.component_quantization.is_empty());
    } else {
        let tables = &result.component_quantization;
        assert_ne!(tables, &opts.component_quantization);
        assert_ne!(tables[1].as_ref().unwrap(), tables[2].as_ref().unwrap());
    }
    for (i, target) in targets.into_iter().enumerate() {
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        decode.max_layers = NonZeroU16::new(i as u16 + 1);
        let decoded = jpeg2k::decode_rgb(&result.bytes, 32, 24, decode).unwrap();
        if target == 0. {
            assert_eq!(pixels, decoded);
            assert_eq!(result.psnr[i], f64::INFINITY);
        } else {
            let squared_error: f64 = pixels
                .iter()
                .flatten()
                .zip(decoded.iter().flatten())
                .map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2))
                .sum();
            let db =
                10. * (255. * 255. * pixels.as_flattened().len() as f64 / squared_error).log10();
            assert!(db >= target);
            assert!((db - result.psnr[i]).abs() < 1e-9);
        }
    }
    opts.preview_layers = result.preview_layers;
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    let mut replay = Vec::new();
    jpeg2k::encode_rgb(&pixels, 32, 24, &opts, &mut replay).unwrap();
    assert_eq!(replay, result.bytes);
}

#[test]
fn rgb_component_quality_and_exact_final_layer() {
    check(false, 35.);
    check(false, 0.);
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_component_quality_and_exact_final_layer() {
    check(true, 35.);
    check(true, 0.);
}
