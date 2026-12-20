#![cfg(feature = "encode")]
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions};

#[test]
fn cumulative_bytes_match_ratio_search_and_enforce_exact_limits() {
    let pixels: Vec<_> = (0..4096u32)
        .map(|i| ((i * 3571 + i * i) % 4096) as u16)
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 12;
    opts.tile_width = 32;
    let ratio = rate::encode_ratios(&pixels, 64, 64, &opts, &[4., 2.]).unwrap();
    let result = rate::encode_layer_bytes(&pixels, 64, 64, &opts, &[1536, 3072]).unwrap();
    assert_eq!(result.bytes, ratio.bytes);
    assert_eq!(result.layer_bytes.len(), 2);
    assert!(result.layer_bytes[0] <= 1536);
    assert_eq!(result.layer_bytes[1], result.bytes.len());
    assert!(result.bytes.len() <= 3072);
    let result = rate::encode_layer_bytes(&pixels, 64, 64, &opts, &[1517, 0]).unwrap();
    assert!(result.layer_bytes[0] <= 1517);
    assert_eq!(jpeg2k::decode(&result.bytes, 64, 64).unwrap().0, pixels);
}

#[test]
fn rgb_ceiling_can_exceed_uncompressed_size() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    let pixels = [[71, 123, 221]; 16];
    let result = rate::encode_rgb_layer_bytes(&pixels, 4, 4, &opts, &[1024]).unwrap();
    assert!(result.bytes.len() > 48 && result.bytes.len() <= 1024);
    assert_eq!(
        jpeg2k::decode_rgb(&result.bytes, 4, 4, DecodeOptions::default()).unwrap(),
        pixels
    );
    for bad in [
        &[][..],
        &[0, 0],
        &[0, 1000],
        &[500, 500],
        &[600, 500],
        &[1, 0],
        &[1; 75],
    ] {
        assert!(rate::encode_rgb_layer_bytes(&pixels, 4, 4, &opts, bad).is_err());
    }
    opts.preview_layers = vec![1];
    assert!(rate::encode_rgb_layer_bytes(&pixels, 4, 4, &opts, &[0]).is_err());
}
