#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar, encode_planar, ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage,
};

// T.801 Tables G.2 and H.4, both assigned index 2.
const WS53: &[u8] = &[255, 0x79, 0, 13, 0x58, 2, 2, 1, 1, 1, 255, 2, 2, 1, 1];
const HAAR: &[u8] = &[255, 0x79, 0, 15, 0x10, 2, 2, 0, 0, 0, 1, 255, 0, 1, 1, 1, 1];

fn stream(kernel: u8, origin: u8, levels: u8, definition: &[u8]) -> Vec<u8> {
    let image = PlanarImage {
        width: 2,
        height: 1,
        origin: (0, 0),
        components: [12i16, 20, 5, -5]
            .map(|v| ComponentPlane {
                width: 2,
                height: 1,
                precision: 9,
                signed: true,
                sampling: (1, 1),
                samples: vec![v as u16; 2],
            })
            .into(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.tile_width = 1;
    let mut bytes = Vec::new();
    encode_planar(&image, &opts, &mut bytes).unwrap();
    let cod = bytes.windows(2).position(|w| w == [255, 0x52]).unwrap();
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    bytes[6..8].copy_from_slice(&[0x81, 0xc0]);
    bytes[cod + 8] = 4;
    let mut header = vec![
        255, 0x77, 0, 4, 1, 1, 255, 0x78, 0, 5, 128, 4, 0x8f, 255, 0x75, 0, 29, 0, 0, 1, 0, 0, 0,
        1, 3, 0, 4, 0, 1, 2, 3, 0, 4, 0, 1, 2, 3, levels, 0, kernel, 0, 0, 0, origin,
    ];
    header.extend_from_slice(definition);
    bytes.splice(sot..sot, header);
    bytes
}

fn strict() -> DecodeOptions {
    let mut options = DecodeOptions::default();
    options.require_reversible = true;
    options
}

#[test]
fn symmetric_lifting_matches_builtin_53() {
    for origin in 0..4 {
        for levels in 1..=2 {
            let reference = decode_planar(&stream(1, origin, levels, &[]), strict()).unwrap();
            let actual = decode_planar(&stream(2, origin, levels, WS53), strict()).unwrap();
            assert_eq!(actual, reference);
        }
    }
}

#[test]
fn tile_kernel_overrides_inherited_collection() {
    let mut bytes = stream(2, 0, 1, WS53);
    let reference = decode_planar(&bytes, strict()).unwrap();
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    let len = u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap());
    bytes[sot + 6..sot + 10].copy_from_slice(&(len + HAAR.len() as u32).to_be_bytes());
    bytes.splice(sot + 12..sot + 12, HAAR.iter().copied());
    let actual = decode_planar(&bytes, strict()).unwrap();
    for (i, haar) in [9, 14, 22, 17].into_iter().enumerate() {
        assert_eq!(
            actual.components[i].samples,
            [haar, reference.components[i].samples[1]]
        );
    }
}

#[test]
fn irreversible_scaling_and_constant_extension() {
    // K=2, update even from the preceding odd sample, clamped at the left.
    let mut marker = vec![255, 0x79, 0, 15, 2, 2];
    marker.extend(2f32.to_be_bytes());
    marker.extend([1, 255, 1]);
    marker.extend(2f32.to_be_bytes());
    let bytes = stream(2, 0, 1, &marker);
    assert!(decode_planar(&bytes, strict()).is_err());
    let actual = decode_planar(&bytes, Default::default()).unwrap();
    for (plane, value) in actual.components.iter().zip([19, 2, 35, -2i16]) {
        assert_eq!(plane.samples, [value as u16; 2]);
    }
}

#[test]
fn reject_invalid_kernels() {
    let decode = |bytes: &[u8]| decode_planar(bytes, Default::default());
    assert!(decode(&stream(2, 0, 1, &[])).is_err());
    assert!(decode(&stream(2, 0, 1, &[WS53, WS53].concat())).is_err());
    for (pos, value) in [
        (3, 12),
        (3, 14),
        (4, 0x18),
        (4, 0xd8),
        (5, 1),
        (6, 3),
        (9, 255),
    ] {
        let mut marker = WS53.to_vec();
        marker[pos] = value;
        assert!(decode(&stream(2, 0, 1, &marker)).is_err());
    }
    let mut bytes = stream(2, 0, 1, HAAR);
    bytes[7] = 0;
    assert!(decode(&bytes).is_err());
}

fn spatial_stream(lossy: bool) -> Vec<u8> {
    encode_spatial(lossy, None, false)
}

fn odd_grid_options() -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.image_origin = (3, 5);
    opts.tile_origin = (1, 2);
    opts.tile_width = 12;
    opts.tile_height = 10;
    opts
}

fn encode_spatial(lossy: bool, kernel: Option<jpeg2k::WaveletKernel>, roi: bool) -> Vec<u8> {
    let mut opts = odd_grid_options();
    opts.spatial_kernel = kernel;
    if roi {
        opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
            x: 3..11,
            y: 2..10,
            component: None,
        });
    }
    if lossy {
        opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
            exponent: 9,
            mantissa: 0,
        });
    }
    let samples: Vec<_> = (0..19 * 15)
        .map(|i| ((i * 109 + 23) % 256) as u16)
        .collect();
    let mut bytes = vec![];
    jpeg2k::encode(&samples, 19, 15, &opts, &mut bytes).unwrap();
    bytes
}

fn use_spatial_kernel(bytes: &mut Vec<u8>, definition: &[u8]) {
    let cod = bytes.windows(2).position(|w| w == [255, 0x52]).unwrap();
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    bytes[6..8].copy_from_slice(&[0x80, 0xc0]);
    bytes[cod + 13] = 2;
    bytes.splice(sot..sot, definition.iter().copied());
}

#[test]
fn spatial_53_matches_builtin_across_tiles_and_reductions() {
    let builtin = spatial_stream(false);
    let mut custom = builtin.clone();
    use_spatial_kernel(&mut custom, WS53);
    for reduce in 0..=2 {
        let mut opts = strict();
        opts.reduce = reduce;
        assert_eq!(
            decode_planar(&custom, opts).unwrap(),
            decode_planar(&builtin, opts).unwrap()
        );
    }
}

#[test]
fn spatial_97_matches_builtin_with_scalar_quantization() {
    // T.801 Table G.6, binary64 parameters.
    let mut marker = vec![255, 0x79, 0, 49, 0x4b, 2];
    marker.extend(1.230174104914001f64.to_be_bytes());
    marker.push(4);
    for tap in [
        -1.586134342059924f64,
        -0.052980118572961,
        0.882911075530934,
        0.443506852043971,
    ] {
        marker.push(1);
        marker.extend(tap.to_be_bytes());
    }
    let builtin = spatial_stream(true);
    let mut custom = builtin.clone();
    use_spatial_kernel(&mut custom, &marker);
    assert!(decode_planar(&custom, strict()).is_err());
    for reduce in 0..=2 {
        let mut opts = DecodeOptions::default();
        opts.reduce = reduce;
        let reference = decode_planar(&builtin, opts).unwrap();
        let actual = decode_planar(&custom, opts).unwrap();
        let peak = actual.components[0]
            .samples
            .iter()
            .zip(&reference.components[0].samples)
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(peak <= 1, "peak {peak} at reduction {reduce}");
    }
}

#[test]
fn spatial_override_is_local_to_one_tile() {
    let mut bytes = spatial_stream(false);
    use_spatial_kernel(&mut bytes, WS53);
    let reference = decode_planar(&bytes, strict()).unwrap();
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    let len = u32::from_be_bytes(bytes[sot + 6..sot + 10].try_into().unwrap());
    bytes[sot + 6..sot + 10].copy_from_slice(&(len + HAAR.len() as u32).to_be_bytes());
    bytes.splice(sot + 12..sot + 12, HAAR.iter().copied());
    let actual = decode_planar(&bytes, strict()).unwrap();
    let mut changed = false;
    for (i, (a, b)) in actual.components[0]
        .samples
        .iter()
        .zip(&reference.components[0].samples)
        .enumerate()
    {
        if i % 19 < 10 && i / 19 < 7 {
            changed |= a != b;
        } else {
            assert_eq!(a, b);
        }
    }
    assert!(changed);
}

#[test]
fn missing_or_incompatible_spatial_kernel_fails() {
    for (lossy, definition) in [(true, WS53), (false, &[][..])] {
        let mut bytes = spatial_stream(lossy);
        use_spatial_kernel(&mut bytes, definition);
        assert!(decode_planar(&bytes, Default::default()).is_err());
    }
}

#[test]
fn component_coding_can_select_a_spatial_kernel() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 1;
    opts.precision = 8;
    opts.multi_component_transform = false;
    let samples: Vec<_> = (0..64).map(|x| [x, x * 3, 255 - x]).collect();
    let mut bytes = vec![];
    jpeg2k::encode_rgb(&samples, 8, 8, &opts, &mut bytes).unwrap();
    let reference = decode_planar(&bytes, strict()).unwrap();
    let cod = bytes.windows(2).position(|w| w == [255, 0x52]).unwrap();
    let sot = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
    bytes[6..8].copy_from_slice(&[0x80, 0x40]);
    let mut header = vec![255, 0x53, 0, 9, 1, 0];
    header.extend_from_slice(&bytes[cod + 9..cod + 13]);
    header.push(2);
    header.extend_from_slice(HAAR);
    bytes.splice(sot..sot, header);
    let actual = decode_planar(&bytes, strict()).unwrap();
    assert_eq!(actual.components[0], reference.components[0]);
    assert_ne!(actual.components[1], reference.components[1]);
    assert_eq!(actual.components[2], reference.components[2]);
}

fn wavelet53() -> jpeg2k::WaveletKernel {
    jpeg2k::WaveletKernel {
        extension: jpeg2k::WaveletExtension::WholeSample,
        first_odd: false,
        scale: None,
        steps: vec![
            jpeg2k::LiftingStep {
                offset: 0,
                shift: 1,
                residue: 1,
                taps: vec![-1.],
            },
            jpeg2k::LiftingStep {
                offset: 0,
                shift: 2,
                residue: 2,
                taps: vec![1.],
            },
        ],
    }
}

fn packets(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.windows(2).position(|w| w == [255, 0x90]).unwrap()..]
}

#[test]
fn custom_53_produces_the_same_packets_including_maxshift() {
    for roi in [false, true] {
        let builtin = encode_spatial(false, None, roi);
        let custom = encode_spatial(false, Some(wavelet53()), roi);
        assert_eq!(&custom[6..8], &[0x80, 0x80]);
        assert_eq!(packets(&custom), packets(&builtin));
        assert_eq!(
            decode_planar(&custom, strict()).unwrap(),
            decode_planar(&builtin, strict()).unwrap()
        );
    }
}

#[test]
fn arbitrary_filters_round_trip_with_both_extensions() {
    for extension in [
        jpeg2k::WaveletExtension::Constant,
        jpeg2k::WaveletExtension::Reflect,
    ] {
        for first_odd in [false, true] {
            let mut kernel = wavelet53();
            kernel.extension = extension;
            kernel.first_odd = first_odd;
            kernel.steps[0].offset = -1;
            kernel.steps[1].offset = 1;
            let bytes = encode_spatial(false, Some(kernel), false);
            assert_eq!(&bytes[6..8], &[0x80, 0x40]);
            assert_eq!(
                decode_planar(&bytes, strict()).unwrap(),
                decode_planar(&spatial_stream(false), strict()).unwrap()
            );
        }
    }
}

fn wavelet97() -> jpeg2k::WaveletKernel {
    jpeg2k::WaveletKernel {
        extension: jpeg2k::WaveletExtension::WholeSample,
        first_odd: false,
        scale: Some(1.230174104914001),
        steps: [
            -1.586134342059924,
            -0.052980118572961,
            0.882911075530934,
            0.443506852043971,
        ]
        .map(|v| jpeg2k::LiftingStep {
            offset: 0,
            shift: 0,
            residue: 0,
            taps: vec![v],
        })
        .into(),
    }
}

#[test]
fn scale_only_kernel_preserves_samples_on_odd_tile_grids() {
    let mut kernel = wavelet97();
    kernel.steps.clear();
    kernel.scale = Some(1.);
    let mut opts = odd_grid_options();
    opts.spatial_kernel = Some(kernel);
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 16,
        mantissa: 0,
    });
    let input: Vec<u16> = (0..19 * 15).map(|i| (i * 109 + 23) % 256).collect();
    let mut bytes = vec![];
    jpeg2k::encode(&input, 19, 15, &opts, &mut bytes).unwrap();
    let decoded = decode_planar(&bytes, Default::default()).unwrap();
    assert_eq!(decoded.components[0].samples, input);
}

#[test]
fn custom_97_reconstructs_like_builtin() {
    let bytes = encode_spatial(true, Some(wavelet97()), false);
    let custom = decode_planar(&bytes, Default::default()).unwrap();
    let reference = decode_planar(&spatial_stream(true), Default::default()).unwrap();
    let peak = custom.components[0]
        .samples
        .iter()
        .zip(&reference.components[0].samples)
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap();
    assert!(peak <= 2, "peak {peak}");
}

#[test]
fn invalid_kernel_options_do_not_write_output() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    let mut bytes = vec![];
    for k in 0..7 {
        let mut kernel = wavelet53();
        match k {
            0 => kernel.steps.clear(),
            1 => kernel.steps[0].offset = 1,
            2 => kernel.steps[0].taps[0] = 0.5,
            3 => kernel.steps[0].taps[0] = f64::NAN,
            4 => kernel.steps[0].taps = vec![0.; 256],
            5 => kernel.scale = Some(1.),
            _ => {
                kernel.steps = vec![
                    jpeg2k::LiftingStep {
                        offset: 0,
                        shift: 0,
                        residue: 0,
                        taps: vec![1.; 255]
                    };
                    255
                ]
            }
        }
        opts.spatial_kernel = Some(kernel);
        assert!(jpeg2k::encode(&[1], 1, 1, &opts, &mut bytes).is_err());
    }
    opts.spatial_kernel = Some(wavelet53());
    assert!(jpeg2k::encode_jp2_rgba(&[[1, 2, 3, 4]], 1, 1, &opts, &mut bytes).is_err());
    opts.high_throughput = true;
    assert!(jpeg2k::encode_jp2_rgba(&[[1, 2, 3, 4]], 1, 1, &opts, &mut bytes).is_err());
    #[cfg(not(feature = "htj2k"))]
    assert!(jpeg2k::encode(&[1], 1, 1, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

fn collection(opts: &Jpeg2kOptions) -> Vec<u8> {
    let planes = (0..15)
        .map(|c| (0..18).map(|i| (c * 43 + i * 97) % 256).collect())
        .collect();
    let mut bytes = vec![];
    jpeg2k::encode_component_planes(planes, 9, 2, 3, opts, &mut bytes).unwrap();
    bytes
}

#[test]
fn custom_component_wavelet_matches_builtin_packets() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    let builtin = collection(&opts);
    opts.part2_transform = jpeg2k::ComponentTransform::CustomWavelet {
        kernel: wavelet53(),
        levels: 1,
        origin: 0,
    };
    let custom = collection(&opts);
    fn packets(b: &[u8]) -> &[u8] {
        &b[b.windows(2).position(|w| w == [255, 0x90]).unwrap()..]
    }
    assert_eq!(packets(&custom), packets(&builtin));
    assert_eq!(
        decode_planar(&custom, strict()).unwrap(),
        decode_planar(&builtin, strict()).unwrap()
    );
}

#[test]
fn multilevel_component_and_spatial_kernels_have_independent_tile_scope() {
    use jpeg2k::ComponentTransform::*;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 3;
    let reference = decode_planar(&collection(&opts), strict()).unwrap();
    opts.spatial_kernel = Some(wavelet53());
    opts.part2_transform = CustomWavelet {
        kernel: wavelet53(),
        levels: 3,
        origin: 3,
    };
    let mut haar = wavelet53();
    haar.extension = jpeg2k::WaveletExtension::Constant;
    haar.steps[0].shift = 0;
    haar.steps[0].residue = 0;
    haar.steps[1].shift = 1;
    haar.steps[1].residue = 1;
    opts.part2_tile_transforms.insert(
        1,
        CustomWavelet {
            kernel: haar,
            levels: 2,
            origin: 1,
        },
    );
    opts.part2_tile_transforms.insert(2, PreviousFrame);
    for packing in [
        jpeg2k::PacketHeaders::Inline,
        jpeg2k::PacketHeaders::Main,
        jpeg2k::PacketHeaders::TilePart,
    ] {
        opts.packet_headers = packing;
        let bytes = collection(&opts);
        assert_eq!(&bytes[6..8], &[0x81, 0xc0]);
        assert_eq!(decode_planar(&bytes, strict()).unwrap(), reference);
    }
}

#[test]
fn lossy_custom_component_wavelet_is_applied_once() {
    use jpeg2k::ComponentTransform::*;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 3;
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 13,
        mantissa: 0,
    });
    let reference = decode_planar(&collection(&opts), Default::default()).unwrap();
    opts.part2_tile_transforms.insert(
        1,
        CustomWavelet {
            kernel: wavelet97(),
            levels: 1,
            origin: 0,
        },
    );
    let bytes = collection(&opts);
    assert_eq!(&bytes[6..8], &[0x81, 0x80]);
    assert!(decode_planar(&bytes, strict()).is_err());
    let custom = decode_planar(&bytes, Default::default()).unwrap();
    for (a, b) in custom.components.iter().zip(&reference.components) {
        for (i, (&x, &y)) in a.samples.iter().zip(&b.samples).enumerate() {
            if (3..6).contains(&(i % 9)) {
                assert!(x.abs_diff(y) <= 1, "{x} vs {y}");
            } else {
                assert_eq!(x, y);
            }
        }
    }
}

#[test]
fn invalid_component_wavelet_writes_nothing() {
    for (levels, origin, kernel) in [
        (0, 0, wavelet53()),
        (33, 0, wavelet53()),
        (1, u32::MAX, wavelet53()),
        (1, 0, wavelet97()),
    ] {
        let mut opts = Jpeg2kOptions::default();
        opts.part2_transform = jpeg2k::ComponentTransform::CustomWavelet {
            levels,
            origin,
            kernel,
        };
        let mut bytes = vec![];
        assert!(jpeg2k::encode_component_planes(
            vec![vec![1], vec![2]],
            1,
            1,
            1,
            &opts,
            &mut bytes
        )
        .is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
fn binary128_reversible_parameters_require_exact_integers() {
    // Independently assemble the Table G.2 filter with 16-byte residues and taps.
    let one = 0x3fffu128 << 112;
    let two = 0x4000u128 << 112;
    let mut marker = vec![255, 0x79, 0, 73, 0x5c, 2, 2];
    for (shift, residue, tap) in [(1, one, one | (1 << 127)), (2, two, one)] {
        marker.push(shift);
        marker.extend(residue.to_be_bytes());
        marker.push(1);
        marker.extend(tap.to_be_bytes());
    }
    let reference = decode_planar(&stream(1, 1, 2, &[]), strict()).unwrap();
    assert_eq!(
        decode_planar(&stream(2, 1, 2, &marker), strict()).unwrap(),
        reference
    );
    // 1 + 2^-112 would silently become integer 1 if rounded before validation.
    *marker.last_mut().unwrap() = 1;
    assert!(decode_planar(&stream(2, 1, 2, &marker), Default::default()).is_err());
}

#[test]
fn binary128_irreversible_parameters() {
    let two = 0x4000u128 << 112;
    let mut marker = vec![255, 0x79, 0, 39, 4, 2];
    marker.extend(two.to_be_bytes());
    marker.extend([1, 255, 1]);
    marker.extend((two + 1).to_be_bytes());
    let bytes = stream(2, 0, 1, &marker);
    let actual = decode_planar(&bytes, Default::default()).unwrap();
    for (plane, value) in actual.components.iter().zip([19, 2, 35, -2i16]) {
        assert_eq!(plane.samples, [value as u16; 2]);
    }
    for scale in [0, 1, 0x7fffu128 << 112, (0x7fffu128 << 112) | 1] {
        marker[6..22].copy_from_slice(&scale.to_be_bytes());
        assert!(decode_planar(&stream(2, 0, 1, &marker), Default::default()).is_err());
    }
}

#[test]
fn parameter_formats_apply_to_spatial_and_component_kernels() {
    use jpeg2k::WaveletParameterFormat::*;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    let expected = decode_planar(&collection(&opts), strict()).unwrap();
    opts.spatial_kernel = Some(wavelet53());
    opts.part2_transform = jpeg2k::ComponentTransform::CustomWavelet {
        kernel: wavelet53(),
        levels: 1,
        origin: 0,
    };
    for (format, width) in [
        (Int8, 1),
        (Int16, 2),
        (Binary32, 4),
        (Binary64, 8),
        (Binary128, 16),
    ] {
        opts.wavelet_parameter_format = Some(format);
        let bytes = collection(&opts);
        for index in [2, 3] {
            let prefix = [255, 0x79, 0, 9 + 4 * width, 0x58 | format as u8, index];
            assert!(bytes.windows(prefix.len()).any(|w| w == prefix));
        }
        assert_eq!(decode_planar(&bytes, strict()).unwrap(), expected);
    }
}

#[test]
fn invalid_parameter_widths_do_not_truncate() {
    use jpeg2k::WaveletParameterFormat::*;
    let mut opts = Jpeg2kOptions::default();
    for (format, value) in [
        (Int8, 128.),
        (Int16, -32769.),
        (Binary32, 16777217.),
        (Binary128, 1.5),
    ] {
        let mut kernel = wavelet53();
        kernel.steps[0].taps[0] = value;
        opts.spatial_kernel = Some(kernel);
        opts.wavelet_parameter_format = Some(format);
        let mut bytes = vec![];
        assert!(jpeg2k::encode(&[1], 1, 1, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
    let mut kernel = wavelet53();
    kernel.steps = vec![
        jpeg2k::LiftingStep {
            offset: 0,
            shift: 0,
            residue: 0,
            taps: vec![1.; 255]
        };
        16
    ];
    opts.spatial_kernel = Some(kernel);
    assert!(opts.validate().is_err());
    opts.wavelet_parameter_format = Some(Int16);
    opts.validate().unwrap();
}

#[test]
fn lossy_analysis_uses_the_stored_parameter_precision() {
    use jpeg2k::WaveletParameterFormat::*;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 13,
        mantissa: 0,
    });
    opts.spatial_kernel = Some(wavelet97());
    let packets = |opts: &Jpeg2kOptions| {
        let bytes = collection(opts);
        let start = bytes.windows(2).position(|w| w == [255, 0x90]).unwrap();
        (
            bytes[start..].to_vec(),
            decode_planar(&bytes, Default::default()).unwrap(),
        )
    };
    let reference = packets(&opts);
    opts.wavelet_parameter_format = Some(Binary128);
    assert_eq!(packets(&opts), reference);
    opts.wavelet_parameter_format = Some(Binary32);
    let single = packets(&opts);
    let kernel = opts.spatial_kernel.as_mut().unwrap();
    kernel.scale = kernel.scale.map(|v| v as f32 as f64);
    for step in &mut kernel.steps {
        step.taps[0] = step.taps[0] as f32 as f64;
    }
    opts.wavelet_parameter_format = Some(Binary64);
    assert_eq!(packets(&opts), single);
}

#[test]
fn wide_component_kernels_and_point_transforms() {
    use jpeg2k::{
        decode_planar64, encode_component_planes, ComponentTransform::CustomWavelet, PointTransform,
    };
    for bits in 33..=38 {
        let half = 1i64 << (bits - 1);
        let planes: Vec<Vec<_>> = (0..4)
            .map(|c| (0..32).map(|i| -half / 2 + (i + 2 * c) * 65537).collect())
            .collect();
        for lossy in [false, true] {
            let mut opts = Jpeg2kOptions::default();
            opts.precision = bits;
            opts.signed = true;
            opts.num_decomp_levels = 1;
            opts.tile_width = 4;
            let kernel = if lossy {
                opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
                    exponent: 24,
                    mantissa: 0,
                });
                wavelet97()
            } else {
                opts.point_transforms
                    .insert(0, PointTransform::SignMagnitude);
                wavelet53()
            };
            opts.spatial_kernel = Some(kernel.clone());
            opts.part2_transform = CustomWavelet {
                kernel,
                levels: 1,
                origin: 0,
            };
            let mut stream = vec![];
            encode_component_planes(planes.clone(), 8, 4, 1, &opts, &mut stream).unwrap();
            let decoded = decode_planar64(&stream, Default::default()).unwrap();
            let tolerance = if lossy { 1u64 << (bits - 16) } else { 0 };
            assert_eq!(decoded.components.len(), planes.len());
            for (plane, expected) in decoded.components.iter().zip(&planes) {
                for (&a, &b) in plane.samples.iter().zip(expected) {
                    assert!(
                        (a as i64).abs_diff(b) <= tolerance,
                        "{bits} bits, lossy {lossy}: {} vs {b}",
                        a as i64
                    );
                }
            }
        }
    }
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_component_spatial_and_point_extensions() {
    use jpeg2k::{ComponentTransform, HtBlockCoding, PointTransform};
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 3;
    let reference = decode_planar(&collection(&opts), strict()).unwrap();
    opts.high_throughput = true;
    let mut decode = strict();
    decode.high_throughput = true;
    let raw = collection(&opts);
    assert_eq!(&raw[6..8], &[0xc1, 0]);
    assert_eq!(decode_planar(&raw, decode).unwrap(), reference);
    assert!(decode_planar(&raw, strict()).is_err());

    opts.spatial_kernel = Some(wavelet53());
    opts.part2_transform = ComponentTransform::CustomWavelet {
        kernel: wavelet53(),
        levels: 2,
        origin: 1,
    };
    opts.part2_tile_transforms
        .insert(1, ComponentTransform::PreviousFrame);
    opts.tile_point_transforms.insert(
        (2, 0),
        PointTransform::Lookup {
            min: 0.,
            max: 1.,
            precision: 8,
            values: vec![255, 0],
        },
    );
    for mode in [
        HtBlockCoding::HtOnly,
        HtBlockCoding::Mixed,
        HtBlockCoding::Part1Components(vec![1, 3]),
    ] {
        opts.ht_block_coding = mode;
        let mut bytes = collection(&opts);
        assert_eq!(&bytes[6..8], &[0xc3, 0x80]);
        let cap = 4 + usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        assert_eq!(&bytes[cap..cap + 2], &[255, 0x50]);
        assert_ne!(bytes[cap + 8] & 8, 0);
        assert!(decode_planar(&bytes, decode).is_err()); // LUT is not reversible in general.
        decode.require_reversible = false;
        assert_eq!(decode_planar(&bytes, decode).unwrap(), reference);
        for (at, mask) in [(6, 0x40), (6, 1), (6, 2), (7, 0x80)] {
            bytes[at] ^= mask;
            assert!(
                decode_planar(&bytes, decode).is_err(),
                "byte {at}, mask {mask}"
            );
            bytes[at] ^= mask;
        }
        decode.require_reversible = true;
    }
}

#[cfg(feature = "htj2k")]
fn ht_spatial_stream(kernel: Option<jpeg2k::WaveletKernel>) -> (Vec<u8>, Vec<u16>) {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.high_throughput = true;
    opts.spatial_kernel = kernel;
    let samples: Vec<_> = (0..73 * 39).map(|i| ((i * 97) % 256) as u16).collect();
    let mut data = Vec::new();
    jpeg2k::encode(&samples, 73, 39, &opts, &mut data).unwrap();
    let mut decode = strict();
    decode.high_throughput = true;
    assert_eq!(
        decode_planar(&data, decode).unwrap().components[0].samples,
        samples
    );
    (data, samples)
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_custom_53_matches_builtin_packets() {
    let (builtin, _) = ht_spatial_stream(None);
    let (custom, _) = ht_spatial_stream(Some(wavelet53()));
    assert_eq!(&custom[6..8], &[0xc0, 0x80]);
    assert_eq!(packets(&custom), packets(&builtin));
}

#[cfg(feature = "htj2k")]
fn check_openjph_atk(name: &str, kernel: jpeg2k::WaveletKernel) {
    use std::{fs, process::Command};
    let (data, samples) = ht_spatial_stream(Some(kernel));
    let dir = std::env::temp_dir().join(format!("rust-ht-atk-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("rust.j2c"), data).unwrap();
    let status = Command::new("ojph_expand")
        .current_dir(&dir)
        .args(["-i", "rust.j2c", "-o", "out.pgm"])
        .status();
    let actual = fs::read(dir.join("out.pgm"));
    fs::remove_dir_all(&dir).unwrap();
    assert!(status.unwrap().success());
    assert!(actual
        .unwrap()
        .ends_with(&samples.into_iter().map(|v| v as u8).collect::<Vec<_>>()));
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_spatial_kernel_openjph() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_some() {
        // Identical steps isolate custom tap handling from the ordering difference below.
        let mut kernel = wavelet53();
        kernel.steps[0] = kernel.steps[1].clone();
        check_openjph_atk("equal", kernel);
    }
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_custom_53_openjph() {
    // OpenJPH 0.33.0 applies the T.801 Table G.2 steps in the opposite order.
    if std::env::var_os("DICOS_OPENJPH_ATK53").is_some() {
        check_openjph_atk("53", wavelet53());
    }
}
