//! Test unmodified codestreams against an independent decoder.
//! See annex_j.rs for adapted streams. jpeg2000-decoder 0.3.2 rejects
//! COD multiple-component transform values other than 0 and 1.
use jpeg2000_decoder::{decode_codestream, TypedSamples};
use jpeg2k::{
    encode_gray64, encode_rgb64, Jpeg2kOptions, LiftingStep, PointTransform, WaveletExtension,
    WaveletKernel,
};

fn options() -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 2;
    opts.precision = 10;
    opts.image_origin = (3, 5);
    opts.tile_origin = (1, 2);
    opts.tile_width = 12;
    opts.tile_height = 10;
    opts.spatial_kernel = Some(WaveletKernel {
        extension: WaveletExtension::WholeSample,
        first_odd: false,
        scale: None,
        steps: vec![
            LiftingStep {
                offset: 0,
                shift: 1,
                residue: 1,
                taps: vec![-1.],
            },
            LiftingStep {
                offset: 0,
                shift: 2,
                residue: 2,
                taps: vec![1.],
            },
        ],
    });
    opts
}

fn check_ht_kernel(data: &[u8]) {
    let cod = data
        .windows(14)
        .find(|v| v.starts_with(&[0xff, 0x52]))
        .unwrap();
    assert_eq!(cod[12] & 0x40, 0x40, "expected HT code-block coding");
    assert!(cod[13] >= 2, "expected a custom wavelet index");
}

#[test]
fn ht_custom_53_and_sign_magnitude() {
    for transform in [false, true] {
        let mut opts = options();
        opts.signed = true;
        if transform {
            opts.point_transforms
                .insert(0, PointTransform::SignMagnitude);
        }
        let samples: Vec<i64> = (0..19 * 15).map(|i| (i * 73) % 1024 - 512).collect();
        let words: Vec<_> = samples.iter().map(|&v| v as u64).collect();
        let mut data = vec![];
        encode_gray64(&words, 19, 15, &opts, &mut data).unwrap();
        check_ht_kernel(&data);
        assert_eq!(data.windows(2).any(|v| v == [0xff, 0x76]), transform);
        let image = decode_codestream(&data, &Default::default()).unwrap();
        let [plane] = image.components() else {
            panic!("expected gray")
        };
        let TypedSamples::Signed(values) = plane.samples() else {
            panic!("expected signed")
        };
        assert_eq!(values, &samples);
    }
}

#[test]
fn ht_custom_53_rgb_maxshift() {
    let mut opts = options();
    opts.multi_component_transform = false;
    opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 3..11,
        y: 2..10,
        component: None,
    });
    let pixels: Vec<_> = (0..19 * 15)
        .map(|i| [(i * 73) % 1024, (i * 43 + 55) % 1024, (i * 211 + 33) % 1024])
        .collect();
    let mut data = vec![];
    encode_rgb64(&pixels, 19, 15, &opts, &mut data).unwrap();
    check_ht_kernel(&data);
    assert!(data.windows(2).any(|v| v == [0xff, 0x5e]));
    let image = decode_codestream(&data, &Default::default()).unwrap();
    assert_eq!(image.components().len(), 3);
    for (c, plane) in image.components().iter().enumerate() {
        let TypedSamples::Unsigned(values) = plane.samples() else {
            panic!("expected unsigned")
        };
        assert!(values.iter().copied().eq(pixels.iter().map(|p| p[c])));
    }
}

#[test]
fn ht_custom_97() {
    let mut opts = options();
    let kernel = opts.spatial_kernel.as_mut().unwrap();
    kernel.scale = Some(1.230174104914001);
    kernel.steps = [
        -1.586134342059924,
        -0.052980118572961,
        0.882911075530934,
        0.443506852043971,
    ]
    .map(|v| LiftingStep {
        offset: 0,
        shift: 0,
        residue: 0,
        taps: vec![v],
    })
    .into();
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 16,
        mantissa: 0,
    });
    let samples: Vec<u64> = (0..19 * 15).map(|i| (i * 73) % 1024).collect();
    let mut data = vec![];
    encode_gray64(&samples, 19, 15, &opts, &mut data).unwrap();
    check_ht_kernel(&data);
    let image = decode_codestream(&data, &Default::default()).unwrap();
    let [plane] = image.components() else {
        panic!("expected gray")
    };
    let TypedSamples::Unsigned(values) = plane.samples() else {
        panic!("expected unsigned")
    };
    assert_eq!(values.len(), samples.len());
    let peak = values
        .iter()
        .zip(samples)
        .map(|(&v, s)| v.abs_diff(s))
        .max()
        .unwrap();
    assert!(peak <= 1, "{peak}");
}

#[test]
fn parallel_measured_mq_maxshift() {
    measured_maxshift(false);
}

#[test]
fn native_measured_ht_maxshift() {
    measured_stream(true);
}

#[test]
#[ignore = "jpeg2000-decoder 0.3.2 misses a noninitial HT UVLC extension"]
fn parallel_measured_ht_maxshift() {
    measured_maxshift(true);
}

fn measured_maxshift(ht: bool) {
    let (data, samples) = measured_stream(ht);
    let image = decode_codestream(&data, &Default::default()).unwrap();
    let TypedSamples::Signed(values) = image.components()[0].samples() else {
        panic!("expected signed")
    };
    assert_eq!(values, &samples);
}

fn measured_stream(ht: bool) -> (Vec<u8>, Vec<i64>) {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = ht;
    opts.precision = 30;
    opts.num_decomp_levels = 0;
    opts.tile_width = 8;
    opts.tile_height = 8;
    opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 2..22,
        y: 2..6,
        component: None,
    });
    let mut samples: Vec<i64> = (0..24 * 8).map(|i| i * 17 - 1500).collect();
    // A 28-bit magnitude in the middle tile leaves 27 of the 55 MQ
    // planes for the global shift. All other tiles need fewer bits.
    samples[3 * 24 + 12] = -(1 << 27);
    let input = jpeg2k::PlanarImage {
        width: 24,
        height: 8,
        origin: (0, 0),
        components: vec![jpeg2k::ComponentPlane {
            width: 24,
            height: 8,
            precision: 30,
            signed: true,
            sampling: (1, 1),
            samples: samples.iter().map(|&v| v as u64).collect(),
        }],
    };
    let mut data = vec![];
    jpeg2k::encode_planar64_parallel(&input, &opts, 3, &mut data).unwrap();
    let rgn = data
        .windows(7)
        .find(|v| v.starts_with(&[0xff, 0x5e]))
        .unwrap();
    assert_eq!(rgn[6], if ht { 28 } else { 27 });
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = ht;
    assert_eq!(jpeg2k::decode_planar64(&data, decode).unwrap(), input);
    (data, samples)
}
