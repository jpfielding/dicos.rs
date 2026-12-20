#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, encode_component_planes, error::CodecError, ComponentTransform, Jpeg2kOptions,
};

#[test]
fn spatial_lifting_can_reduce_a_38_bit_prediction_residual() {
    let half = 1i64 << 37;
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 1;
    opts.part2_transform = ComponentTransform::PreviousFrame;
    for signed in [false, true] {
        opts.signed = signed;
        opts.num_decomp_levels = 1;
        if signed {
            opts.component_coding[1] = Some(opts.default_coding());
            opts.num_decomp_levels = 0;
        }
        let center = if signed { 0 } else { half };
        let encode = |delta| {
            let mut bytes = Vec::new();
            encode_component_planes(
                vec![vec![center; 2], vec![center - half, center - half + delta]],
                2,
                1,
                1,
                &opts,
                &mut bytes,
            )?;
            Ok::<_, CodecError>(bytes)
        };
        // A 5/3 update lifts the low pass from -2^37 to -2^37+1.
        let bytes = encode(2).unwrap();
        let decoded = decode_planar64(&bytes, Default::default()).unwrap();
        assert_eq!(
            decoded.components[1].samples,
            [(center - half) as u64, (center - half + 2) as u64]
        );
        assert!(matches!(encode(0), Err(CodecError::CoefficientOverflow)));
    }
}

#[test]
fn wide_dependency_preserves_narrow_output_extremes() {
    for bits in [16, 32] {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = bits;
        opts.num_decomp_levels = 0;
        opts.part2_transform = ComponentTransform::ReversibleDependency(vec![
            if bits == 16 { 1 << 21 } else { 31 },
            1,
        ]);
        let max = (1i64 << bits) - 1;
        let mut bytes = Vec::new();
        encode_component_planes(vec![vec![max, 0], vec![0, max]], 2, 1, 1, &opts, &mut bytes)
            .unwrap();
        if bits == 16 {
            let image = jpeg2k::decode_planar(&bytes, Default::default()).unwrap();
            assert_eq!(image.components[0].samples, [u16::MAX, 0]);
            assert_eq!(image.components[1].samples, [0, u16::MAX]);
        } else {
            let image = jpeg2k::decode_planar32(&bytes, Default::default()).unwrap();
            assert_eq!(image.components[0].samples, [u32::MAX, 0]);
            assert_eq!(image.components[1].samples, [0, u32::MAX]);
        }
    }
}
