#![cfg(feature = "encode")]
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions};
use std::num::NonZeroU16;

fn check_db(original: &[u16], decoded: &[u16], peak: f64, reported: f64, target: f64) {
    assert_eq!(original.len(), decoded.len());
    // Both fixtures use values representable as i16, including sign-extended
    // negative words in the signed grayscale source.
    let error: f64 = original
        .iter()
        .zip(decoded)
        .map(|(&a, &b)| (f64::from(a as i16) - f64::from(b as i16)).powi(2))
        .sum();
    let measured = 10.0 * (peak * peak * original.len() as f64 / error).log10();
    assert!(
        measured == reported || (measured - reported).abs() < 1e-8,
        "reported {reported}, measured {measured}"
    );
    if target == 0.0 {
        assert_eq!(original, decoded);
    } else {
        assert!(measured >= target, "{measured} below {target}");
    }
}

#[test]
fn signed_previews_and_lossless_final() {
    let pixels: Vec<_> = (0..32 * 32i32)
        .map(|i| ((i * 571 + i * i) % 4096 - 2048) as u16)
        .collect();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 12;
        opts.signed = true;
        opts.high_throughput = ht;
        opts.num_decomp_levels = 2;
        opts.tile_width = 16;
        let targets = [22.0, 39.0, 0.0];
        let result = rate::encode_psnr(&pixels, 32, 32, &opts, &targets).unwrap();
        assert_eq!(result.psnr.len(), targets.len());
        assert_eq!(result.preview_layers.len(), targets.len() - 1);
        assert!(!result.quantization.is_lossy());
        for (i, target) in targets.into_iter().enumerate() {
            let mut decode = DecodeOptions::default();
            decode.high_throughput = ht;
            decode.max_layers = NonZeroU16::new(i as u16 + 1);
            let samples = jpeg2k::decode_with_options(&result.bytes, 32, 32, decode)
                .unwrap()
                .0;
            check_db(&pixels, &samples, 4095., result.psnr[i], target);
        }
        opts.preview_layers = result.preview_layers;
        opts.quantization = result.quantization;
        let mut replay = Vec::new();
        jpeg2k::encode(&pixels, 32, 32, &opts, &mut replay).unwrap();
        assert_eq!(replay, result.bytes);
    }
}

#[test]
fn rgb_quality_includes_all_reconstructed_channels() {
    let pixels: Vec<_> = (0..32 * 24u16)
        .map(|i| [i % 256, i * 53 % 256, i * 13 % 256])
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 2;
    let targets = [20., 35.];
    let result = rate::encode_rgb_psnr(&pixels, 32, 24, &opts, &targets).unwrap();
    assert_eq!(result.psnr.len(), targets.len());
    for (i, target) in targets.into_iter().enumerate() {
        let mut decode = DecodeOptions::default();
        decode.max_layers = NonZeroU16::new(i as u16 + 1);
        let decoded = jpeg2k::decode_rgb(&result.bytes, 32, 24, decode).unwrap();
        check_db(
            pixels.as_flattened(),
            decoded.as_flattened(),
            255.,
            result.psnr[i],
            target,
        );
    }
    opts.preview_layers = result.preview_layers;
    opts.quantization = result.quantization;
    let mut replay = Vec::new();
    jpeg2k::encode_rgb(&pixels, 32, 24, &opts, &mut replay).unwrap();
    assert_eq!(replay, result.bytes);
}

#[test]
fn reject_invalid_quality_requests() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let pixels = [32768; 64];
    for targets in [
        &[][..],
        &[-1.],
        &[f64::NAN],
        &[f64::INFINITY],
        &[0., 32.],
        &[20., 20.],
        &[36., 24.],
    ] {
        assert!(
            rate::encode_psnr(&pixels, 8, 8, &opts, targets).is_err(),
            "{targets:?}"
        );
    }
    let exact = rate::encode_psnr(&pixels, 8, 8, &opts, &[0.]).unwrap();
    assert_eq!(exact.psnr, [f64::INFINITY]);
    opts.preview_layers = vec![2];
    assert!(rate::encode_psnr(&pixels, 8, 8, &opts, &[20., 0.]).is_err());
}
