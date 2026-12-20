#![cfg(feature = "encode")]
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions, RegionOfInterest};

fn samples() -> Vec<u16> {
    (0..64 * 64u32)
        .map(|i| ((i * 3571 + i * i) % 4096) as u16)
        .collect()
}

#[test]
fn exact_fit_and_lossy_budget() {
    let pixels = samples();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.tile_width = 32;
    opts.preview_layers = vec![5];
    let mut original = Vec::new();
    jpeg2k::encode(&pixels, 64, 64, &opts, &mut original).unwrap();
    let exact = rate::encode(&pixels, 64, 64, &opts, original.len()).unwrap();
    assert_eq!(exact.bytes, original);
    assert_eq!(exact.quantization, opts.quantization);
    let budget = original.len() / 2;
    let result = rate::encode(&pixels, 64, 64, &opts, budget).unwrap();
    assert!(result.bytes.len() <= budget);
    assert!(result.quantization.is_lossy());
    let decoded = jpeg2k::decode(&result.bytes, 64, 64).unwrap().0;
    assert!(
        decoded
            .iter()
            .zip(&pixels)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum::<u64>()
            < 200 * 4096
    );
    opts.quantization = result.quantization;
    let mut replay = Vec::new();
    jpeg2k::encode(&pixels, 64, 64, &opts, &mut replay).unwrap();
    assert_eq!(replay, result.bytes);
}

#[test]
fn rgb_budget_and_errors() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.multi_component_transform = true;
    let pixels: Vec<_> = samples()
        .into_iter()
        .map(|x| [x, 4095 - x, x / 2])
        .collect();
    let result = rate::encode_rgb(&pixels, 64, 64, &opts, 3000).unwrap();
    assert!(result.bytes.len() <= 3000);
    jpeg2k::decode_rgb(&result.bytes, 64, 64, DecodeOptions::default()).unwrap();
    assert!(rate::encode_rgb(&pixels, 64, 64, &opts, 1)
        .unwrap_err()
        .to_string()
        .contains("byte budget"));
    assert!(matches!(
        rate::encode_rgb(&[], 64, 64, &opts, 3000),
        Err(jpeg2k::error::CodecError::DimensionMismatch { .. })
    ));
}

#[test]
fn maxshift_bypass_preserves_every_layer() {
    let (w, h) = (121, 85);
    let pixels: Vec<u16> = (0..w * h)
        .map(|i: u32| (i * 3571 + i * i) as u16 >> 4)
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.num_decomp_levels = 3;
    opts.image_origin = (5, 3);
    opts.tile_origin = (2, 1);
    opts.tile_width = 67;
    opts.tile_height = 46;
    opts.cb_width_exp = 4;
    opts.cb_height_exp = 4;
    opts.code_block_style.segmentation_symbols = true;
    opts.regions_of_interest = vec![
        RegionOfInterest {
            x: 0..3,
            y: 0..5,
            component: None,
        },
        RegionOfInterest {
            x: 55..71,
            y: 36..54,
            component: Some(0),
        },
        RegionOfInterest {
            x: 118..121,
            y: 79..85,
            component: None,
        },
    ];
    opts.preview_layers = vec![15, 4];
    let mut plain = Vec::new();
    jpeg2k::encode(&pixels, w, h, &opts, &mut plain).unwrap();
    opts.code_block_style.bypass = true;
    let mut bypass = Vec::new();
    jpeg2k::encode(&pixels, w, h, &opts, &mut bypass).unwrap();
    for layer in 1..=3 {
        let mut decode = DecodeOptions::default();
        decode.max_layers = std::num::NonZeroU16::new(layer);
        let expected = jpeg2k::decode_with_options(&plain, w, h, decode).unwrap().0;
        let actual = jpeg2k::decode_with_options(&bypass, w, h, decode)
            .unwrap()
            .0;
        assert!(actual == expected, "layer {layer}");
        if layer == 3 {
            assert_eq!(actual, pixels);
        }
    }
}
