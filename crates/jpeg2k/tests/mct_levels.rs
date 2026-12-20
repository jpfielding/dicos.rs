#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, encode_component_planes, ComponentTransform::MultilevelWavelet, Jpeg2kOptions,
    Quantization, QuantizationStep,
};

fn round_trip(count: usize, channels: usize, width: usize, options: &Jpeg2kOptions) -> Vec<u8> {
    let planes: Vec<Vec<i64>> = (0..count)
        .map(|i| {
            (0..width)
                .map(|x| ((i * 71 + x * 39) % 256) as i64)
                .collect()
        })
        .collect();
    let mut bytes = Vec::new();
    encode_component_planes(
        planes.clone(),
        width as u32,
        1,
        channels,
        options,
        &mut bytes,
    )
    .unwrap();
    let decoded = decode_planar64(&bytes, Default::default()).unwrap();
    assert_eq!(decoded.components.len(), count);
    for (actual, expected) in decoded.components.iter().zip(planes) {
        let tolerance = u64::from(matches!(
            options.quantization,
            Quantization::ScalarDerived(_)
        ));
        assert_eq!(actual.samples.len(), expected.len());
        for (&v, x) in actual.samples.iter().zip(expected) {
            assert!(
                v.abs_diff(x as u64) <= tolerance,
                "{v} vs {x}, tolerance {tolerance}"
            );
        }
    }
    bytes
}

fn options(levels: u8, origin: u32) -> Jpeg2kOptions {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    options.part2_transform = MultilevelWavelet { levels, origin };
    options
}

#[test]
fn odd_origin_and_tile_override() {
    let mut opts = options(3, 5);
    opts.tile_width = 4;
    opts.tile_height = 1;
    opts.part2_tile_transforms.insert(
        1,
        MultilevelWavelet {
            levels: 32,
            origin: 2,
        },
    );
    let bytes = round_trip(26, 2, 7, &opts);
    let markers: Vec<_> = bytes
        .windows(2)
        .enumerate()
        .filter_map(|(i, w)| (w == [255, 0x75]).then_some(i))
        .collect();
    // MCC header, type, two counts and two lists of 13 component indices.
    for (i, expected) in [(0, [3, 1, 1, 0, 0, 0, 5]), (1, [32, 1, 1, 0, 0, 0, 2])] {
        let start = markers[i] + 11 + 1 + 2 * (2 + 13);
        assert_eq!(&bytes[start..start + 7], &expected);
    }
    opts.quantization = Quantization::ScalarDerived(QuantizationStep {
        exponent: 17,
        mantissa: 0,
    });
    round_trip(26, 2, 7, &opts);
}

#[test]
fn wide_indices_and_segmented_offsets() {
    let bytes = round_trip(16384, 1, 1, &options(6, 0));
    for marker in [0x75, 0x74] {
        let first = bytes.windows(2).position(|w| w == [255, marker]).unwrap();
        let next = first + 2 + u16::from_be_bytes([bytes[first + 2], bytes[first + 3]]) as usize;
        assert_eq!(&bytes[next..next + 2], &[255, marker]);
        assert_eq!(&bytes[next + 4..next + 6], &[0, 1]);
    }
}

#[test]
fn invalid_geometry_writes_nothing() {
    for opts in [options(0, 0), options(33, 0), options(1, u32::MAX)] {
        let mut bytes = Vec::new();
        assert!(encode_component_planes(vec![vec![0]], 1, 1, 1, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
fn tile_transform_repeats_wide_coding_override() {
    let mut opts = options(2, 0);
    opts.tile_width = 4;
    opts.tile_height = 1;
    opts.part2_tile_transforms
        .insert(1, jpeg2k::ComponentTransform::PreviousFrame);
    let mut coding = opts.default_coding();
    coding.cb_width_exp = 4;
    opts.set_component_coding(256, Some(coding)).unwrap();
    let bytes = round_trip(257, 1, 7, &opts);
    // The changed tile COD requires the COC to be repeated at full width.
    let tile = bytes
        .windows(2)
        .enumerate()
        .filter(|(_, w)| *w == [0xff, 0x90])
        .nth(1)
        .unwrap()
        .0;
    assert_eq!(&bytes[tile + 12..tile + 14], &[0xff, 0x52]);
    let start = tile
        + bytes[tile..]
            .windows(2)
            .position(|m| m == [0xff, 0x53])
            .unwrap();
    assert_eq!(&bytes[start + 4..start + 6], &[1, 0]);
}
