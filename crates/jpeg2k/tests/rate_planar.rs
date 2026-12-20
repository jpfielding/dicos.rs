#![cfg(feature = "encode")]
use jpeg2k::{rate, ComponentPlane, Jpeg2kOptions, PlanarImage};

fn image() -> PlanarImage<u64> {
    PlanarImage {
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
                samples: (0..4096u64).map(|i| (i * 3571 + i * i) % 4096).collect(),
            },
            ComponentPlane {
                width: 32,
                height: 32,
                precision: 24,
                signed: true,
                sampling: (2, 2),
                samples: (0..1024i64)
                    .map(|i| ((i * 357113 + i * i) % (1 << 24) - (1 << 23)) as u64)
                    .collect(),
            },
        ],
    }
}

#[test]
fn mixed_native_budgets_and_replay() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.tile_width = 32;
    let mut original = Vec::new();
    jpeg2k::encode_planar64(&image, &opts, &mut original).unwrap();
    assert_eq!(
        rate::encode_planar(&image, &opts, original.len())
            .unwrap()
            .bytes,
        original
    );
    let native = (4096 * 12 + 1024 * 24) / 8;
    let result = rate::encode_planar_ratio(&image, &opts, 2.).unwrap();
    assert!(result.bytes.len() <= native / 2);
    assert_eq!(
        result.bytes,
        rate::encode_planar(&image, &opts, native / 2)
            .unwrap()
            .bytes
    );
    assert!(rate::encode_planar_ratio(&image, &opts, f64::NAN).is_err());
    assert!(rate::encode_planar_ratios(&image, &opts, &[1., 2.]).is_err());
    for ratios in [[6., 2.], [6., 1.]] {
        let layers = rate::encode_planar_ratios(&image, &opts, &ratios).unwrap();
        assert!(layers.layer_bytes[0] <= native / 6);
        assert_eq!(layers.layer_bytes[1], layers.bytes.len());
        let decoded = jpeg2k::decode_planar64(&layers.bytes, Default::default()).unwrap();
        if ratios[1] == 1. {
            assert_eq!(decoded, image);
        } else {
            assert!(layers.bytes.len() <= native / 2);
        }
        let mut replay = Vec::new();
        let mut settings = opts.clone();
        settings.quantization = layers.quantization;
        settings.preview_layers = layers.preview_layers;
        jpeg2k::encode_planar64(&image, &settings, &mut replay).unwrap();
        assert_eq!(replay, layers.bytes);
        let later: usize = jpeg2k::packet_index(&layers.bytes, Default::default())
            .unwrap()
            .into_iter()
            .filter(|p| p.layer > 0)
            .map(|p| p.range.len())
            .sum();
        assert_eq!(layers.layer_bytes[0], layers.bytes.len() - later);
    }
}

#[test]
fn wide_precision_caps_quantizer_exponents() {
    let mut image = image();
    image.components.remove(0);
    image.width = 32;
    image.height = 32;
    let plane = &mut image.components[0];
    plane.sampling = (1, 1);
    plane.precision = 38;
    for sample in &mut plane.samples {
        *sample <<= 14;
    }
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.quantization = jpeg2k::Quantization::ScalarExpounded(vec![jpeg2k::QuantizationStep {
        exponent: 31,
        mantissa: 0,
    }]);
    let result = rate::encode_planar_ratios(&image, &opts, &[4., 2.]).unwrap();
    assert!(result.layer_bytes[0] <= 1024 * 38 / 32);
    assert!(result.bytes.len() <= 1024 * 38 / 16);
    jpeg2k::decode_planar64(&result.bytes, Default::default()).unwrap();
}

#[test]
fn openjpeg_reads_native_layers() {
    use std::{fs, num::NonZeroU16, process::Command};
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-native-rate-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.tile_width = 32;
    for bytes in [
        rate::encode_planar_layer_bytes(&input, &opts, &[1601, 0])
            .unwrap()
            .bytes,
        rate::encode_planar_ratios(&input, &opts, &[6., 1.])
            .unwrap()
            .bytes,
        rate::encode_planar_psnr(&input, &opts, &[18., 0.])
            .unwrap()
            .bytes,
    ] {
        fs::write(dir.join("native.j2k"), &bytes).unwrap();
        for layer in 1..=2 {
            let mut options = jpeg2k::DecodeOptions::default();
            options.max_layers = NonZeroU16::new(layer);
            let decoded = jpeg2k::decode_planar64(&bytes, options).unwrap();
            if layer == 2 {
                assert_eq!(decoded, input);
            }
            let out = Command::new("opj_decompress")
                .current_dir(&dir)
                .args([
                    "-i",
                    "native.j2k",
                    "-o",
                    "plane.pgx",
                    "-l",
                    &layer.to_string(),
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            for (index, plane) in decoded.components.iter().enumerate() {
                let sign = if plane.signed { "-" } else { "+" };
                let mut expected = format!(
                    "PG ML {sign} {} {} {}\n",
                    plane.precision, plane.width, plane.height
                )
                .into_bytes();
                for &v in &plane.samples {
                    if plane.precision <= 16 {
                        expected.extend((v as u16).to_be_bytes());
                    } else {
                        expected.extend((v as u32).to_be_bytes());
                    }
                }
                let path = dir.join(format!("plane_{index}.pgx"));
                let actual = fs::read(&path).unwrap();
                fs::remove_file(path).unwrap();
                assert_eq!(actual.len(), expected.len());
                assert_eq!(
                    actual.iter().zip(&expected).position(|(a, b)| a != b),
                    None,
                    "component {index}, layer {layer}"
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn overflow_retries_only_for_lossy_budgets() {
    use jpeg2k::{error::CodecError, Quantization};
    let mut image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let native = (4096 * 12 + 1024 * 38) / 8;
    for signed in [true, false] {
        let plane = &mut image.components[1];
        plane.signed = signed;
        plane.precision = 38;
        let min = if signed { (-(1i64 << 37)) as u64 } else { 0 };
        let max = if signed {
            (1u64 << 37) - 1
        } else {
            (1u64 << 38) - 1
        };
        for (i, v) in plane.samples.iter_mut().enumerate() {
            *v = if i % 2 == 0 { min } else { max };
        }
        assert!(matches!(
            rate::encode_planar_ratios(&image, &opts, &[4., 1.]),
            Err(CodecError::CoefficientOverflow)
        ));
        let result = rate::encode_planar(&image, &opts, native / 2).unwrap();
        assert!(!matches!(result.quantization, Quantization::Reversible));
        assert!(result.bytes.len() <= native / 2);
        assert_eq!(
            rate::encode_planar_ratio(&image, &opts, 2.).unwrap().bytes,
            result.bytes
        );
        let layers = rate::encode_planar_ratios(&image, &opts, &[4., 2.]).unwrap();
        assert!(layers.layer_bytes[0] <= native / 4);
        assert!(layers.bytes.len() <= native / 2);
        jpeg2k::decode_planar64(&layers.bytes, Default::default()).unwrap();
    }
    let mut calls = 0;
    let result = rate::select(&opts, 1000, |_, _| {
        calls += 1;
        Err(CodecError::CoefficientOverflow)
    });
    assert!(matches!(result, Err(CodecError::CoefficientOverflow)));
    assert_eq!(calls, 1);
}

#[test]
fn parallel_search_matches_serial_with_packed_tile_headers() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.tile_width = 32;
    opts.tile_height = 32;
    opts.plt = true;
    opts.tlm = true;
    let budget = (4096 * 12 + 1024 * 24) / 16;
    for headers in [jpeg2k::PacketHeaders::Main, jpeg2k::PacketHeaders::TilePart] {
        opts.packet_headers = headers;
        let expected = rate::encode_planar(&image, &opts, budget).unwrap();
        for result in [
            rate::encode_planar_parallel(&image, &opts, budget, 2).unwrap(),
            rate::encode_planar_ratio_parallel(&image, &opts, 2., 3).unwrap(),
        ] {
            assert_eq!(result.quantization, expected.quantization);
            assert_eq!(result.bytes, expected.bytes);
        }

        let ratios = [4., 2., 1.];
        let serial = rate::encode_planar_ratios(&image, &opts, &ratios).unwrap();
        let parallel = rate::encode_planar_ratios_parallel(&image, &opts, &ratios, 3).unwrap();
        assert_eq!(parallel.bytes, serial.bytes);
        assert_eq!(parallel.layer_bytes, serial.layer_bytes);
        assert_eq!(parallel.preview_layers, serial.preview_layers);
        assert_eq!(parallel.quantization, serial.quantization);
        let packets = jpeg2k::packet_index(&parallel.bytes, Default::default()).unwrap();
        for (layer, &size) in parallel.layer_bytes.iter().enumerate() {
            let later: usize = packets
                .iter()
                .filter(|p| usize::from(p.layer) > layer)
                .map(|p| p.range.len())
                .sum();
            assert_eq!(size, parallel.bytes.len() - later);
        }

        let targets = [18., 0.];
        let serial = rate::encode_planar_psnr(&image, &opts, &targets).unwrap();
        let parallel = rate::encode_planar_psnr_parallel(&image, &opts, &targets, 3).unwrap();
        assert_eq!(parallel.bytes, serial.bytes);
        assert_eq!(parallel.preview_layers, serial.preview_layers);
        assert_eq!(parallel.quantization, serial.quantization);
        assert_eq!(parallel.psnr, serial.psnr);
        assert!(parallel.psnr[0] >= targets[0]);
        assert_eq!(parallel.psnr[1], f64::INFINITY);
    }
}

#[test]
fn parallel_rate_rejects_zero_threads() {
    let image = image();
    let opts = Jpeg2kOptions::default();
    assert!(rate::encode_planar_parallel(&image, &opts, 8192, 0).is_err());
    assert!(rate::encode_planar_ratio_parallel(&image, &opts, 2., 0).is_err());
    assert!(rate::encode_planar_ratios_parallel(&image, &opts, &[4., 1.], 0).is_err());
    assert!(rate::encode_planar_psnr_parallel(&image, &opts, &[18., 0.], 0).is_err());
}

#[test]
fn cumulative_bytes_on_mixed_native_grids() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.tile_width = 32;
    opts.packet_headers = jpeg2k::PacketHeaders::Main;
    for limits in [[1511, 2333, 0], [1511, 2333, 3559]] {
        let layers = rate::encode_planar_layer_bytes(&image, &opts, &limits).unwrap();
        let threaded = rate::encode_planar_layer_bytes_parallel(&image, &opts, &limits, 2).unwrap();
        assert_eq!(threaded.bytes, layers.bytes);
        assert_eq!(threaded.layer_bytes, layers.layer_bytes);
        assert_eq!(layers.layer_bytes.len(), limits.len());
        assert_eq!(layers.layer_bytes[2], layers.bytes.len());
        for (&cost, limit) in layers.layer_bytes.iter().zip(limits) {
            assert!(limit == 0 || cost <= limit);
        }
        let decoded = jpeg2k::decode_planar64(&layers.bytes, Default::default()).unwrap();
        if limits[2] == 0 {
            assert_eq!(decoded, image);
        }
    }
    assert!(rate::encode_planar_layer_bytes_parallel(&image, &opts, &[1511, 0], 0).is_err());
    assert!(rate::encode_planar_layer_bytes(&image, &opts, &[1, 0]).is_err());
}

#[test]
fn signed_subsampled_override_scales_with_derived_default() {
    use jpeg2k::{Quantization, QuantizationStep, VisualComponent};
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.tile_width = 32;
    opts.quantization = Quantization::ScalarDerived(QuantizationStep {
        exponent: 14,
        mantissa: 317,
    });
    let Quantization::ScalarExpounded(chroma) =
        Quantization::from_quality_factor(100., 24, VisualComponent::Cb, (2, 2), 2).unwrap()
    else {
        unreachable!()
    };
    opts.component_quantization = vec![None, Some(chroma)];
    let serial = rate::encode_planar(&image, &opts, 3100).unwrap();
    let result = rate::encode_planar_parallel(&image, &opts, 3100, 2).unwrap();
    assert!(result.bytes.len() <= 3100);
    assert!(serial.bytes == result.bytes);
    assert_ne!(opts.component_quantization, result.component_quantization);
    assert!(matches!(
        result.quantization,
        Quantization::ScalarDerived(_)
    ));
    assert!(result.component_quantization[0].is_none());
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    let mut replay = Vec::new();
    jpeg2k::encode_planar64(&image, &opts, &mut replay).unwrap();
    assert!(result.bytes == replay);
}

#[cfg(feature = "htj2k")]
#[test]
fn capacity_retry_preserves_explicit_block_shape() {
    let mut image = image();
    image.components.truncate(1);
    image.width = 128;
    image.height = 32;
    let plane = &mut image.components[0];
    plane.width = 128;
    plane.height = 32;
    plane.precision = 27;
    plane.samples.fill(0);
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.cb_width_exp = 7;
    opts.cb_height_exp = 5;
    opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..128,
        y: 0..32,
        component: None,
    });
    let result = rate::encode_planar(&image, &opts, 32768).unwrap();
    assert!(result.bytes.len() <= 32768);
    let cod = result
        .bytes
        .windows(2)
        .position(|v| v == [255, 82])
        .unwrap();
    assert_eq!(&result.bytes[cod + 10..cod + 12], &[5, 3]);

    let exact = rate::encode_planar_psnr(&image, &opts, &[0.]).unwrap();
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    assert_eq!(
        jpeg2k::decode_planar64(&exact.bytes, decode)
            .unwrap()
            .components[0]
            .samples,
        image.components[0].samples
    );
    let measured = rate::encode_planar_psnr(&image, &opts, &[60.]).unwrap();
    assert!(measured.psnr[0] >= 60.);
    let layers = rate::encode_planar_layer_bytes(&image, &opts, &[4096, 32768]).unwrap();
    assert!(layers.layer_bytes[0] <= 4096 && layers.bytes.len() <= 32768);
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    jpeg2k::decode_planar64(&layers.bytes, decode).unwrap();
}
