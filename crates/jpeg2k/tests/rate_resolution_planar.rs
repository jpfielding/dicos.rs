#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, rate, ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage};
use std::num::NonZeroU16;

#[test]
fn subsampled_rate_search_preserves_resolution_schedule() {
    let image = PlanarImage {
        width: 64,
        height: 64,
        origin: (0, 0),
        components: vec![
            ComponentPlane {
                width: 64,
                height: 64,
                precision: 12,
                signed: false,
                sampling: (1, 1),
                samples: (0..4096u64).map(|i| (i * 37 + i * i) % 4096).collect(),
            },
            ComponentPlane {
                width: 32,
                height: 32,
                precision: 20,
                signed: true,
                sampling: (2, 2),
                samples: (0..1024i64)
                    .map(|i| ((i * 7919) % (1 << 20) - (1 << 19)) as u64)
                    .collect(),
            },
        ],
    };
    let mut opts = Jpeg2kOptions::default();
    // Leave room for the rate search to choose a different schedule by mistake.
    opts.num_decomp_levels = 3;
    opts.set_ht_resolution_layers(&[2, 1]).unwrap();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    let native = (4096 * 12 + 1024 * 20) / 8;
    let budgets = [native / 2, native * 3 / 4, 0];
    let capped = rate::encode_planar_layer_bytes(&image, &opts, &budgets).unwrap();
    let ratios = rate::encode_planar_ratios(&image, &opts, &[2., 4. / 3., 1.]).unwrap();
    assert_eq!(capped.bytes, ratios.bytes);
    assert_eq!(capped.preview_layers, [2, 1]);
    assert_eq!(capped.layer_bytes.len(), 3);
    assert!(capped.layer_bytes[0] <= budgets[0]);
    assert!(capped.layer_bytes[1] <= budgets[1]);
    assert_eq!(capped.layer_bytes[2], capped.bytes.len());
    assert_eq!(decode_planar64(&capped.bytes, decode).unwrap(), image);
    let quality = rate::encode_planar_psnr(&image, &opts, &[4., 6., 0.]).unwrap();
    assert_eq!(quality.preview_layers, [2, 1]);
    assert_eq!(quality.bytes, capped.bytes);
    assert_eq!(quality.psnr.len(), 3);
    assert_eq!(quality.psnr[2], f64::INFINITY);
    for i in 0..2 {
        decode.max_layers = NonZeroU16::new(i as u16 + 1);
        let preview = decode_planar64(&quality.bytes, decode).unwrap();
        let mut error = 0.;
        for (src, dst) in image.components.iter().zip(&preview.components) {
            let peak = ((1u64 << src.precision) - 1) as f64;
            for (&a, &b) in src.samples.iter().zip(&dst.samples) {
                error += ((a as i64 - b as i64) as f64 / peak).powi(2);
            }
        }
        let score = 10. * (5120. / error).log10();
        assert!((quality.psnr[i] - score).abs() < 1e-9);
    }
    assert!(rate::encode_planar_psnr(&image, &opts, &[4., 0.]).is_err());
    assert!(rate::encode_planar_ratios(&image, &opts, &[2., 1.]).is_err());
    assert!(rate::encode_planar_layer_bytes(&image, &opts, &[native, 0]).is_err());
}
