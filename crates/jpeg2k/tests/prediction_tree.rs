#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, encode_component_planes, ComponentTransform, Jpeg2kOptions, Quantization,
    QuantizationStep,
};

fn run(frames: usize, channels: usize, opts: &Jpeg2kOptions) -> Vec<u8> {
    let width = if opts.tile_width > 0 { 3 } else { 1 };
    let planes: Vec<Vec<i64>> = (0..frames * channels)
        .map(|i| {
            (0..width)
                .map(|x| ((i * 71 + x * 31) % 256) as i64 - if opts.signed { 128 } else { 0 })
                .collect()
        })
        .collect();
    let mut data = Vec::new();
    encode_component_planes(planes.clone(), width as u32, 1, channels, opts, &mut data).unwrap();
    let image = decode_planar64(&data, Default::default()).unwrap();
    assert_eq!(image.components.len(), planes.len());
    for (plane, expected) in image.components.iter().zip(planes) {
        // The scalar quantizer can move a sample by one even for the
        // single-stage 256-frame control. Reversible paths are exact.
        let tolerance = u64::from(matches!(opts.quantization, Quantization::ScalarDerived(_)));
        assert_eq!(plane.samples.len(), expected.len());
        for (&word, sample) in plane.samples.iter().zip(expected) {
            assert!((word as i64).abs_diff(sample) <= tolerance);
        }
    }
    data
}

fn options() -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.part2_transform = ComponentTransform::PreviousFrame;
    opts
}

#[test]
fn full_plane_count() {
    let data = run(16384, 1, &options());
    assert!(data.len() < 3 * 1024 * 1024);
    assert!(data.windows(5).any(|v| v == [0xff, 0x77, 0, 30, 27]));
}

#[test]
fn non_power_of_two_and_tile_order() {
    let mut opts = options();
    run(257, 3, &opts);
    opts.signed = true;
    opts.tile_width = 2;
    opts.tile_height = 1;
    opts.part2_tile_transforms
        .insert(1, ComponentTransform::Wavelet);
    run(511, 2, &opts);
    opts.part2_transform = ComponentTransform::Wavelet;
    opts.part2_tile_transforms
        .insert(1, ComponentTransform::PreviousFrame);
    run(513, 1, &opts);
}

#[test]
fn irreversible_zero_offset() {
    let mut opts = options();
    opts.quantization = Quantization::ScalarDerived(QuantizationStep {
        exponent: 20,
        mantissa: 0,
    });
    run(256, 1, &opts);
    run(257, 1, &opts);
    opts.signed = true;
    run(256, 2, &opts);
    run(258, 2, &opts);
}
