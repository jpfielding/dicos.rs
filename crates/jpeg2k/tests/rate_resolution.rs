#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{rate, Jpeg2kOptions, Quantization};

fn fixture() -> (Vec<u16>, Jpeg2kOptions) {
    let pixels = (0..4096u32)
        .map(|i| ((i * 3571 + i * i) % 4096) as u16)
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.num_decomp_levels = 3;
    opts.set_ht_resolution_layers(&[2, 1]).unwrap();
    (pixels, opts)
}

#[test]
fn fixed_reductions_require_matching_targets() {
    let (pixels, opts) = fixture();
    for n in [1, 2, 4] {
        assert!(rate::encode_layer_bytes(
            &pixels,
            64,
            64,
            &opts,
            &[8192, 16384, 24576, 32768][..n]
        )
        .is_err());
        assert!(rate::encode_ratios(&pixels, 64, 64, &opts, &[4., 3., 2., 1.][..n]).is_err());
        assert!(rate::encode_psnr(&pixels, 64, 64, &opts, &[1., 2., 3., 4.][..n]).is_err());
    }
    assert!(rate::encode_layer_bytes(&pixels, 64, 64, &opts, &[1, 8192, 0]).is_err());
    assert!(rate::encode_psnr(&pixels, 64, 64, &opts, &[90., 100., 0.]).is_err());
}

#[test]
fn fixed_reductions_survive_size_and_quality_search() {
    let (pixels, mut opts) = fixture();
    let mut original = Vec::new();
    jpeg2k::encode(&pixels, 64, 64, &opts, &mut original).unwrap();
    let exact = rate::encode_layer_bytes(&pixels, 64, 64, &opts, &[8192, 16384, 0]).unwrap();
    assert_eq!(exact.bytes, original);
    assert_eq!(exact.preview_layers, [2, 1]);
    let quality = rate::encode_psnr(&pixels, 64, 64, &opts, &[4., 6., 0.]).unwrap();
    assert_eq!(quality.bytes, original);
    assert_eq!(quality.preview_layers, [2, 1]);
    assert!(quality.psnr[2].is_infinite());

    let limits = [768, 1536, 3072];
    let result = rate::encode_layer_bytes(&pixels, 64, 64, &opts, &limits).unwrap();
    let ratio = rate::encode_ratios(&pixels, 64, 64, &opts, &[8., 4., 2.]).unwrap();
    assert_eq!(ratio.bytes, result.bytes);
    assert_eq!(ratio.preview_layers, [2, 1]);
    assert_eq!(result.preview_layers, [2, 1]);
    assert_eq!(result.layer_bytes.len(), 3);
    for (&used, limit) in result.layer_bytes.iter().zip(limits) {
        assert!(used <= limit);
    }
    assert!(!matches!(result.quantization, Quantization::Reversible));
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    let mut replay = Vec::new();
    jpeg2k::encode(&pixels, 64, 64, &opts, &mut replay).unwrap();
    assert_eq!(replay, result.bytes);
}

#[test]
fn lossy_quality_search_keeps_the_requested_reductions() {
    let (pixels, mut opts) = fixture();
    let targets = [4., 6., 25.];
    let quality = rate::encode_psnr(&pixels, 64, 64, &opts, &targets).unwrap();
    assert_eq!(quality.preview_layers, [2, 1]);
    assert_eq!(quality.psnr.len(), 3);
    for (&actual, target) in quality.psnr.iter().zip(targets) {
        assert!(actual >= target);
    }
    assert!(!matches!(quality.quantization, Quantization::Reversible));
    opts.quantization = quality.quantization;
    opts.component_quantization = quality.component_quantization;
    let mut replay = Vec::new();
    jpeg2k::encode(&pixels, 64, 64, &opts, &mut replay).unwrap();
    assert_eq!(replay, quality.bytes);
}
