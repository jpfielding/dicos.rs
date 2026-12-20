#![cfg(feature = "encode")]
use jpeg2k::{Jpeg2kOptions, Quantization, VisualComponent};
use std::{fs, process::Command};

#[test]
fn weighted_color_matches_external_decoder() {
    let pixels: Vec<[u16; 3]> = (0..63 * 51)
        .map(|i| {
            let (x, y) = (i % 63, i / 63);
            [x * 4, y * 5, (x * 3 + y * 4) % 256]
        })
        .collect();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 3;
        opts.high_throughput = ht;
        opts.tile_width = 32;
        opts.tile_height = 32;
        let mut previous = u64::MAX;
        for quality in [50., 85., 100.] {
            opts.set_rgb_quality_factor(quality).unwrap();
            let mut data = Vec::new();
            jpeg2k::encode_rgb(&pixels, 63, 51, &opts, &mut data).unwrap();
            let mut decode = jpeg2k::DecodeOptions::default();
            decode.high_throughput = ht;
            let decoded = jpeg2k::decode_rgb(&data, 63, 51, decode).unwrap();
            let error = decoded
                .iter()
                .flatten()
                .zip(pixels.iter().flatten())
                .map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2))
                .sum::<u64>();
            assert!(error < previous, "quality {quality}: {error} >= {previous}");
            previous = error;
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let dir = std::env::temp_dir().join(format!("dicos-visual-{}", std::process::id()));
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join("input.j2k"), data).unwrap();
                let peer = Command::new("opj_decompress")
                    .current_dir(&dir)
                    .args(["-i", "input.j2k", "-o", "output.ppm"])
                    .output()
                    .unwrap();
                let output = fs::read(dir.join("output.ppm"));
                fs::remove_dir_all(dir).unwrap();
                assert!(peer.status.success(), "{peer:?}");
                let output = output.unwrap();
                let rgb = &output[output.len() - pixels.len() * 3..];
                let peak = decoded
                    .iter()
                    .flatten()
                    .zip(rgb)
                    .map(|(a, b)| a.abs_diff(u16::from(*b)))
                    .max()
                    .unwrap();
                assert!(peak <= 1, "peak {peak}");
            }
        }
    }
}

#[test]
fn invalid_controls_fail_before_output() {
    for step in [0., f32::NAN, 0.51, f32::INFINITY] {
        assert!(Quantization::from_step_size(step, 3).is_err());
    }
    assert!(Quantization::from_step_size(0.00001, 32).is_err());
    assert!(Quantization::from_quality_factor(100., 38, VisualComponent::Luma, (1, 1), 0).is_err());
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.set_rgb_quality_factor(80.).unwrap();
    let old = opts.component_quantization.clone();
    assert!(opts.set_rgb_quality_factor(101.).is_err());
    assert_eq!(old, opts.component_quantization);
    let mut out = Vec::new();
    assert!(jpeg2k::encode(&[0; 16], 4, 4, &opts, &mut out).is_err());
    opts.component_quantization[1] = Some(vec![]);
    assert!(jpeg2k::encode_rgb(&[[0; 3]; 16], 4, 4, &opts, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn component_depths_and_derived_default() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    for (c, depth) in [1, 3, 0].into_iter().enumerate() {
        let mut style = opts.default_coding();
        style.num_decomp_levels = depth;
        opts.component_coding[c] = Some(style);
    }
    opts.set_rgb_quality_factor(90.).unwrap();
    for (table, len) in opts.component_quantization.iter().zip([4, 10, 1]) {
        assert_eq!(table.as_ref().unwrap().len(), len);
    }
    let pixels = vec![[45, 88, 159]; 32 * 32];
    let fit = jpeg2k::rate::encode_rgb(&pixels, 32, 32, &opts, 10000).unwrap();
    assert_eq!(fit.component_quantization, opts.component_quantization);
    for derived in [false, true] {
        if derived {
            opts.quantization = Quantization::ScalarDerived(jpeg2k::QuantizationStep {
                exponent: 8,
                mantissa: 0,
            });
            opts.component_quantization[0] = None;
        }
        let mut data = Vec::new();
        jpeg2k::encode_rgb(&pixels, 32, 32, &opts, &mut data).unwrap();
        let decoded = jpeg2k::decode_rgb(&data, 32, 32, Default::default()).unwrap();
        assert!(decoded
            .iter()
            .flatten()
            .zip(pixels.iter().flatten())
            .all(|(a, b)| a.abs_diff(*b) <= 3));
    }
}

#[test]
fn native_quality_uses_plane_precisions_and_rejects_bad_layouts_atomically() {
    use jpeg2k::{ComponentPlane, PlanarImage, VisualComponent::*};
    let mut image = PlanarImage {
        width: 33,
        height: 25,
        origin: (1, 3),
        components: [8, 12, 16]
            .into_iter()
            .enumerate()
            .map(|(i, precision)| {
                let (width, height, sampling) = if i == 0 {
                    (33, 25, (1, 1))
                } else {
                    (16, 12, (2, 2))
                };
                ComponentPlane {
                    width,
                    height,
                    sampling,
                    precision,
                    signed: false,
                    samples: (0..u64::from(width * height))
                        .map(|k| k * 137 % (1 << precision))
                        .collect(),
                }
            })
            .collect(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.set_rgb_quality_factor(75.).unwrap();
    let before = opts.clone();
    for (c, sampling) in [(0, (2, 1)), (1, (2, 1)), (2, (0, 0))] {
        let original = image.components[c].sampling;
        image.components[c].sampling = sampling;
        assert!(opts.set_ycbcr_quality_factor(90., &image).is_err());
        image.components[c].sampling = original;
    }
    let cr = image.components.pop().unwrap();
    assert!(opts.set_ycbcr_quality_factor(90., &image).is_err());
    image.components.push(cr);
    image.components[2].precision = 0;
    assert!(opts.set_ycbcr_quality_factor(90., &image).is_err());
    image.components[2].precision = 16;
    assert!(opts.multi_component_transform);
    assert_eq!(opts.quantization, before.quantization);
    assert_eq!(opts.component_quantization, before.component_quantization);

    opts.set_ycbcr_quality_factor(100., &image).unwrap();
    assert!(!opts.multi_component_transform);
    for (i, role) in [Luma, Cb, Cr].into_iter().enumerate() {
        let plane = &image.components[i];
        let expected =
            Quantization::from_quality_factor(100., plane.precision, role, plane.sampling, 2)
                .unwrap();
        let actual = opts.component_quantization[i]
            .clone()
            .map(Quantization::ScalarExpounded)
            .unwrap_or_else(|| opts.quantization.clone());
        assert_eq!(actual, expected);
    }
    let result = jpeg2k::rate::encode_planar_psnr(&image, &opts, &[30.]).unwrap();
    assert!(result.psnr[0] >= 30.);
    opts.quantization = result.quantization;
    opts.component_quantization = result.component_quantization;
    let mut replay = Vec::new();
    jpeg2k::encode_planar64(&image, &opts, &mut replay).unwrap();
    assert!(replay == result.bytes);
}
