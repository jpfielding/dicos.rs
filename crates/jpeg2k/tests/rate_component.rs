#![cfg(feature = "encode")]
use jpeg2k::{rate, Jpeg2kOptions, Quantization};

fn input() -> (Jpeg2kOptions, Vec<[u16; 3]>) {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 3;
    opts.set_rgb_quality_factor(95.).unwrap();
    let pixels = (0..4096u32)
        .map(|i| [37, 71, 113].map(|k| ((i * k + i * i / (k + 2)) % 256) as u16))
        .collect();
    (opts, pixels)
}

fn encode(opts: &Jpeg2kOptions, pixels: &[[u16; 3]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    jpeg2k::encode_rgb(pixels, 64, 64, opts, &mut bytes).unwrap();
    bytes
}

fn check_tables(opts: &Jpeg2kOptions) {
    assert_eq!(opts.component_quantization.len(), 3);
    let cb = opts.component_quantization[1].as_ref().unwrap();
    let cr = opts.component_quantization[2].as_ref().unwrap();
    assert_eq!((cb.len(), cr.len()), (10, 10));
    assert_ne!(cb, cr);
}

#[test]
fn initial_fit_and_coarser_tables_reproduce_the_stream() {
    let (mut opts, pixels) = input();
    let original = encode(&opts, &pixels);
    let fit = rate::encode_rgb(&pixels, 64, 64, &opts, original.len()).unwrap();
    assert_eq!(fit.quantization, opts.quantization);
    assert_eq!(fit.component_quantization, opts.component_quantization);
    assert!(fit.bytes == original);

    let budget = original.len() / 2;
    let result = rate::encode_rgb(&pixels, 64, 64, &opts, budget).unwrap();
    assert!(result.bytes.len() <= budget);
    assert_ne!(result.component_quantization, opts.component_quantization);
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    check_tables(&opts);
    assert!(encode(&opts, &pixels) == result.bytes);
}

#[test]
fn weighted_layer_budgets_match_ratios_and_replay() {
    let (mut opts, pixels) = input();
    let ratio = rate::encode_rgb_ratios(&pixels, 64, 64, &opts, &[4., 2.]).unwrap();
    let result = rate::encode_rgb_layer_bytes(&pixels, 64, 64, &opts, &[3072, 6144]).unwrap();
    assert!(result.bytes == ratio.bytes);
    assert!(result.layer_bytes[0] <= 3072);
    assert_eq!(result.layer_bytes[1], result.bytes.len());
    assert!(result.bytes.len() <= 6144);
    assert_ne!(result.component_quantization, opts.component_quantization);
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    opts.preview_layers = result.preview_layers;
    check_tables(&opts);
    assert!(encode(&opts, &pixels) == result.bytes);
}

#[test]
fn lossless_final_layer_removes_all_scalar_overrides() {
    let (mut opts, pixels) = input();
    let result = rate::encode_rgb_ratios(&pixels, 64, 64, &opts, &[4., 1.]).unwrap();
    assert_eq!(result.quantization, Quantization::Reversible);
    assert!(result.component_quantization.is_empty());
    assert!(result.layer_bytes[0] <= 3072);
    assert_eq!(
        jpeg2k::decode_rgb(&result.bytes, 64, 64, Default::default()).unwrap(),
        pixels
    );
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    opts.preview_layers = result.preview_layers;
    assert!(encode(&opts, &pixels) == result.bytes);
}
