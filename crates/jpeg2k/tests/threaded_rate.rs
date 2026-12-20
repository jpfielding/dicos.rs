#![cfg(feature = "encode")]
use jpeg2k::{rate, Jpeg2kOptions, PacketHeaders};
use std::num::NonZeroUsize;

fn layers(a: rate::LayerResult, b: rate::LayerResult) {
    assert_eq!(a.layer_bytes, b.layer_bytes);
    assert_eq!(a.preview_layers, b.preview_layers);
    assert_eq!(a.bytes, b.bytes);
}

fn quality(a: rate::QualityResult, b: rate::QualityResult) {
    assert_eq!(a.psnr, b.psnr);
    assert_eq!(a.preview_layers, b.preview_layers);
    assert_eq!(a.bytes, b.bytes);
}

#[test]
fn tile_threads_preserve_rate_decisions() {
    let gray: Vec<u16> = (0..4096u32)
        .map(|n| ((n * 53 + n * n) % 4096) as u16)
        .collect();
    let rgb: Vec<_> = gray.iter().map(|&v| [v, v / 2, 4095 - v]).collect();
    let mut serial = Jpeg2kOptions::default();
    serial.precision = 12;
    serial.tile_width = 32;
    serial.tile_height = 32;
    serial.num_decomp_levels = 2;
    serial.packet_headers = PacketHeaders::Main;
    let mut parallel = serial.clone();
    parallel.threads = NonZeroUsize::new(3);
    let ratios = [3., 1.];
    let targets = [18., 0.];
    let a = rate::encode_ratios(&gray, 64, 64, &serial, &ratios).unwrap();
    let image = jpeg2k::decode_planar64(&a.bytes, Default::default()).unwrap();
    layers(
        a,
        rate::encode_ratios(&gray, 64, 64, &parallel, &ratios).unwrap(),
    );
    layers(
        rate::encode_rgb_ratios(&rgb, 64, 64, &serial, &ratios).unwrap(),
        rate::encode_rgb_ratios(&rgb, 64, 64, &parallel, &ratios).unwrap(),
    );
    layers(
        rate::encode_planar_ratios_parallel(&image, &parallel, &ratios, 1).unwrap(),
        rate::encode_planar_ratios(&image, &parallel, &ratios).unwrap(),
    );
    quality(
        rate::encode_psnr(&gray, 64, 64, &serial, &targets).unwrap(),
        rate::encode_psnr(&gray, 64, 64, &parallel, &targets).unwrap(),
    );
    quality(
        rate::encode_rgb_psnr(&rgb, 64, 64, &serial, &targets).unwrap(),
        rate::encode_rgb_psnr(&rgb, 64, 64, &parallel, &targets).unwrap(),
    );
    quality(
        rate::encode_planar_psnr(&image, &serial, &targets).unwrap(),
        rate::encode_planar_psnr(&image, &parallel, &targets).unwrap(),
    );
    assert_eq!(
        rate::encode_planar_ratio(&image, &parallel, 2.)
            .unwrap()
            .bytes,
        rate::encode_planar(&image, &serial, 3072).unwrap().bytes
    );
    assert!(rate::encode_planar_psnr_parallel(&image, &parallel, &targets, 0).is_err());
}
