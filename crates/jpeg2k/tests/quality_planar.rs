#![cfg(feature = "encode")]
use jpeg2k::{rate, ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage};

fn image() -> PlanarImage<u64> {
    PlanarImage {
        width: 32,
        height: 16,
        origin: (0, 0),
        components: vec![
            ComponentPlane {
                width: 32,
                height: 16,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: (0..512).map(|i| (i * 87) % 256).collect(),
            },
            ComponentPlane {
                width: 16,
                height: 8,
                precision: 38,
                signed: true,
                sampling: (2, 2),
                samples: (0..128i64).map(|i| (((i - 64) << 31) + 1) as u64).collect(),
            },
        ],
    }
}

#[test]
fn signed_subsampled_quality_is_normalized_per_sample() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let targets = [4., 20., 0.];
    let result = rate::encode_planar_psnr(&image, &opts, &targets).unwrap();
    assert!(result.psnr[0].is_finite());
    assert_eq!(result.psnr[2], f64::INFINITY);
    for (layer, &target) in targets.iter().enumerate() {
        let mut decode = DecodeOptions::default();
        decode.max_layers = std::num::NonZeroU16::new(layer as u16 + 1);
        let actual = jpeg2k::decode_planar64(&result.bytes, decode).unwrap();
        let mut total = 0.;
        for (p, q) in image.components.iter().zip(&actual.components) {
            let range = 2f64.powi(i32::from(p.precision)) - 1.;
            for (&x, &y) in p.samples.iter().zip(&q.samples) {
                total += ((x as i64 as f64 - y as i64 as f64) / range).powi(2);
            }
        }
        if target == 0. {
            assert_eq!(total, 0.);
        } else {
            let expected = -10. * (total / 640.).log10();
            assert!((result.psnr[layer] - expected).abs() < 1e-10);
            assert!(expected >= target);
        }
    }
}

#[test]
fn wide_scalar_search_and_invalid_targets() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let result = rate::encode_planar_psnr(&image, &opts, &[35.]).unwrap();
    assert!(result.psnr[0] >= 35.);
    for bad in [&[][..], &[f64::NAN], &[0., 2.], &[42., 31.]] {
        assert!(rate::encode_planar_psnr(&image, &opts, bad).is_err());
    }
}

#[test]
fn full_range_requires_positive_final_target() {
    let mut input = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    for signed in [true, false] {
        let plane = &mut input.components[1];
        plane.signed = signed;
        let min = if signed { -(1i64 << 37) } else { 0 };
        for pair in plane.samples.chunks_exact_mut(2) {
            pair.copy_from_slice(&[min as u64, (min + (1i64 << 38) - 1) as u64]);
        }
        assert!(matches!(
            rate::encode_planar_psnr(&input, &opts, &[12., 0.]),
            Err(jpeg2k::error::CodecError::CoefficientOverflow)
        ));
        let result = rate::encode_planar_psnr(&input, &opts, &[12., 32.]).unwrap();
        assert!(result.psnr[0] >= 12. && result.psnr[1] >= 32.);
        assert!(!matches!(
            result.quantization,
            jpeg2k::Quantization::Reversible
        ));
    }
}
