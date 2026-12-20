#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar, encode_component_planes, ComponentTransform::*, Jpeg2kOptions, Quantization,
    QuantizationStep,
};

#[test]
fn wide_component_indices_in_all_explicit_transforms() {
    let n = 257;
    let mut matrix = vec![0; n * (n + 1)];
    for (i, row) in matrix.chunks_exact_mut(n).enumerate() {
        row[n - 1 - i % n] = 1;
    }
    let mut dependency = Vec::new();
    for j in 1..n {
        dependency.extend(vec![0; j]);
        dependency.push(1);
    }
    let mut identity = vec![0.; n * n];
    for i in 0..n {
        identity[i * n + i] = 1.;
    }
    for transform in [
        ReversibleMatrix(matrix),
        ReversibleDependency(dependency),
        IrreversibleDependency(vec![0.; n * (n - 1) / 2]),
        IrreversibleMatrix {
            frames: n,
            analysis: identity.clone(),
            synthesis: identity,
        },
    ] {
        assert_eq!(transform.frames_per_collection().unwrap(), Some(n));
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 10;
        opts.signed = true;
        opts.num_decomp_levels = 0;
        if matches!(
            transform,
            IrreversibleDependency(_) | IrreversibleMatrix { .. }
        ) {
            opts.quantization = Quantization::ScalarDerived(QuantizationStep {
                exponent: 17,
                mantissa: 0,
            });
        }
        opts.part2_transform = transform;
        let planes = (0..n).map(|i| vec![i as i64 - 128]).collect();
        let mut encoded = Vec::new();
        encode_component_planes(planes, 1, 1, 1, &opts, &mut encoded).unwrap();
        let image = decode_planar(&encoded, Default::default()).unwrap();
        assert_eq!(image.components.len(), n);
        for (i, plane) in image.components.iter().enumerate() {
            assert_eq!(plane.samples, [(i as i16 - 128) as u16]);
        }
    }
}

#[test]
fn rectangular_matrix_limits_each_axis_independently() {
    for (frames, coded) in [(16384, 1), (1, 16384), (16385, 1), (1, 16385)] {
        let transform = IrreversibleMatrix {
            frames,
            analysis: vec![1.; frames * coded],
            synthesis: vec![1.; frames * coded],
        };
        if frames.max(coded) == 16384 {
            assert_eq!(transform.frames_per_collection().unwrap(), Some(frames));
        } else {
            assert!(transform.frames_per_collection().is_err());
        }
    }
}
