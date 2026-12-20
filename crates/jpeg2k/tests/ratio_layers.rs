#![cfg(feature = "encode")]
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions, PacketHeaders, ProgressionOrder};

#[test]
fn signed_tiled_previews_with_exact_final_layer() {
    let pixels: Vec<_> = (0..96 * 96i32)
        .map(|i| ((i * 571 + i * i) % 4096 - 2048) as u16)
        .collect();
    let native_bytes = pixels.len() * 12 / 8;
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 12;
        opts.signed = true;
        opts.high_throughput = ht;
        opts.num_decomp_levels = 2;
        opts.tile_width = 48;
        opts.progression = ProgressionOrder::Rpcl;
        opts.packet_headers = PacketHeaders::Main;
        opts.tlm = true;
        opts.plt = true;
        let result = rate::encode_ratios(&pixels, 96, 96, &opts, &[5., 2.5, 1.]).unwrap();
        let sizes = &result.layer_bytes;
        assert_eq!(sizes.len(), 3);
        assert!(sizes[0] <= native_bytes / 5);
        assert!(sizes[1] <= native_bytes * 2 / 5);
        assert_eq!(sizes[2], result.bytes.len());
        assert!(sizes.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(result.preview_layers.len(), 2);
        assert!(!result.quantization.is_lossy());
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        let samples = jpeg2k::decode_with_options(&result.bytes, 96, 96, decode)
            .unwrap()
            .0;
        assert_eq!(samples, pixels);
        opts.preview_layers = result.preview_layers;
        opts.quantization = result.quantization;
        let mut replay = Vec::new();
        jpeg2k::encode(&pixels, 96, 96, &opts, &mut replay).unwrap();
        assert_eq!(replay, result.bytes);
    }
}

#[test]
fn rgb_layers_include_all_channels_and_headers() {
    let pixels: Vec<_> = (0..64 * 64u32)
        .map(|i| [i * 57 + i * i, i * 113, i ^ (i >> 3)].map(|x| (x % 256) as u16))
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 2;
    opts.packet_headers = PacketHeaders::TilePart;
    let result = rate::encode_rgb_ratios(&pixels, 64, 64, &opts, &[6., 3.]).unwrap();
    assert_eq!(result.layer_bytes.len(), 2);
    assert!(result.layer_bytes[0] <= pixels.len() / 2);
    assert!(result.layer_bytes[0] < result.layer_bytes[1]);
    assert_eq!(result.layer_bytes[1], result.bytes.len());
    assert!(result.bytes.len() <= pixels.len());
    assert_eq!(jpeg2k::read_header(&result.bytes).unwrap().layers, 2);
    jpeg2k::decode_rgb(&result.bytes, 64, 64, DecodeOptions::default()).unwrap();
    opts.preview_layers = result.preview_layers;
    opts.quantization = result.quantization;
    let mut replay = Vec::new();
    jpeg2k::encode_rgb(&pixels, 64, 64, &opts, &mut replay).unwrap();
    assert_eq!(replay, result.bytes);
}

#[test]
fn reject_invalid_or_unattainable_schedules() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let flat = [32768; 32 * 32];
    assert!(rate::encode_ratios(&flat, 32, 32, &opts, &[2., 1.]).is_ok());
    for targets in [
        &[][..],
        &[0.9],
        &[f64::NAN],
        &[f64::INFINITY],
        &[1., 2.],
        &[2., 2.],
        &[2., 3.],
    ] {
        assert!(rate::encode_ratios(&flat, 32, 32, &opts, targets).is_err());
    }
    // Even an empty packet cannot fit the header in this tiny byte budget.
    let pixels = [32768; 4];
    assert!(rate::encode_ratios(&pixels, 2, 2, &opts, &[8., 1.]).is_err());
    let exact = rate::encode_ratios(&pixels, 2, 2, &opts, &[1.]).unwrap();
    assert_eq!(exact.layer_bytes, [exact.bytes.len()]);
    assert!(exact.bytes.len() > pixels.len() * 2);
    opts.preview_layers = vec![2];
    assert!(rate::encode_ratios(&pixels, 2, 2, &opts, &[1.]).is_err());
}
