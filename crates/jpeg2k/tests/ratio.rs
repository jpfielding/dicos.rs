#![cfg(feature = "encode")]
use jpeg2k::{rate, Jpeg2kOptions};

#[test]
fn signed_gray_uses_declared_precision_and_includes_previews() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.signed = true;
    opts.preview_layers = vec![4];
    let pixels: Vec<_> = (0..65 * 59)
        .map(|i| ((i * 373 % 4096) - 2048) as u16)
        .collect();
    let result = rate::encode_ratio(&pixels, 65, 59, &opts, 2.5).unwrap();
    let ceiling = 65 * 59 * 12 / 20;
    assert!(result.bytes.len() <= ceiling);
    assert_eq!(
        result.bytes,
        rate::encode(&pixels, 65, 59, &opts, ceiling).unwrap().bytes
    );
    let h = jpeg2k::read_header(&result.bytes).unwrap();
    assert!(h.components[0].signed);
    assert_eq!(h.layers, 2);
}

#[test]
fn rgb_counts_three_native_samples() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    let pixels: Vec<_> = (0..48 * 48)
        .map(|i| {
            [
                (i * 37 % 256) as u16,
                (i * 13 % 256) as u16,
                (i * 113 % 256) as u16,
            ]
        })
        .collect();
    let result = rate::encode_rgb_ratio(&pixels, 48, 48, &opts, 3.0).unwrap();
    assert!(result.bytes.len() <= 48 * 48);
    assert_eq!(
        result.bytes,
        rate::encode_rgb(&pixels, 48, 48, &opts, 48 * 48)
            .unwrap()
            .bytes
    );
    let lossless = vec![[128; 3]; 48 * 48];
    let exact = rate::encode_rgb_ratio(&lossless, 48, 48, &opts, 1.0).unwrap();
    assert_eq!(
        jpeg2k::decode_rgb(&exact.bytes, 48, 48, Default::default()).unwrap(),
        lossless
    );
}

#[test]
fn rejects_invalid_or_unattainable_ratios() {
    let opts = Jpeg2kOptions::default();
    for ratio in [
        f64::NAN,
        f64::NEG_INFINITY,
        f64::INFINITY,
        -1.0,
        0.0,
        0.99,
        f64::MAX,
        128.0,
    ] {
        assert!(rate::encode_ratio(&[0; 256], 16, 16, &opts, ratio).is_err());
        assert!(rate::encode_rgb_ratio(&[[0; 3]; 256], 16, 16, &opts, ratio).is_err());
    }
    assert!(rate::encode_ratio(&[], u32::MAX, u32::MAX, &opts, 1.0).is_err());
}
