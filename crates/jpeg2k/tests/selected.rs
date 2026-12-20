#![cfg(feature = "encode")]
use jpeg2k::{
    decode_components64, decode_planar64, encode_planar64, ComponentPlane, DecodeOptions,
    Jpeg2kOptions, PacketHeaders, PlanarImage, ProgressionOrder,
};

fn fixture() -> PlanarImage<u64> {
    // Absolute grid [3, 38) × [5, 30). Round both endpoints for each plane.
    let plane = |width: u32, height: u32, sampling, precision: u8, signed: bool| ComponentPlane {
        width,
        height,
        sampling,
        precision,
        signed,
        samples: (0..i64::from(width * height))
            .map(|i| {
                let v = (i * 113 + 17) % (1 << precision);
                (v - if signed { 1 << (precision - 1) } else { 0 }) as u64
            })
            .collect(),
    };
    PlanarImage {
        width: 35,
        height: 25,
        origin: (3, 5),
        components: vec![
            plane(35, 25, (1, 1), 8, false),
            plane(17, 25, (2, 1), 12, true),
            plane(17, 12, (2, 2), 16, false),
            plane(35, 12, (1, 2), 10, true),
        ],
    }
}

#[test]
fn reordered_native_planes_across_tiles_and_packet_layouts() {
    let image = fixture();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::Main,
            PacketHeaders::TilePart,
        ] {
            let mut encoder = Jpeg2kOptions::default();
            encoder.high_throughput = ht;
            encoder.packet_headers = headers;
            encoder.num_decomp_levels = 2;
            encoder.tile_width = 20;
            encoder.tile_height = 17;
            encoder.progression = ProgressionOrder::Rpcl;
            let mut data = vec![];
            encode_planar64(&image, &encoder, &mut data).unwrap();
            for reduce in 0..=2 {
                let mut opts = DecodeOptions::default();
                opts.high_throughput = ht;
                opts.reduce = reduce;
                let full = decode_planar64(&data, opts).unwrap();
                if reduce == 0 {
                    assert_eq!(full, image);
                }
                for indices in [&[3, 1][..], &[2], &[1, 0, 3, 2]] {
                    let actual = decode_components64(&data, opts, indices).unwrap();
                    let expected = PlanarImage {
                        components: indices
                            .iter()
                            .map(|&i| full.components[i].clone())
                            .collect(),
                        ..full
                    };
                    assert_eq!(actual, expected, "{headers:?} ht={ht} reduce={reduce}");
                }
            }
        }
    }
}

#[test]
fn selection_validates_indices_and_full_source_budget() {
    let image = fixture();
    let mut data = vec![];
    let mut encoder = Jpeg2kOptions::default();
    encoder.num_decomp_levels = 1;
    encode_planar64(&image, &encoder, &mut data).unwrap();
    let mut opts = DecodeOptions::default();
    for invalid in [&[][..], &[2, 2], &[1, 0, 1], &[4], &[usize::MAX]] {
        assert!(decode_components64(&data, opts, invalid).is_err());
    }
    let samples = image
        .components
        .iter()
        .map(|p| p.samples.len())
        .sum::<usize>();
    opts.max_samples = Some(samples - 1);
    assert!(decode_components64(&data, opts, &[2]).is_err());
    opts.max_samples = Some(samples);
    let selected = decode_components64(&data, opts, &[2]).unwrap();
    assert_eq!(selected.components, [image.components[2].clone()]);
}

#[test]
fn selection_preserves_prediction_residuals() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.signed = true;
    opts.part2_transform = jpeg2k::ComponentTransform::PreviousFrame;
    opts.tile_width = 2;
    let mut data = vec![];
    jpeg2k::encode_component_planes(
        vec![vec![-100, 120, 10], vec![120, -100, 12]],
        3,
        1,
        1,
        &opts,
        &mut data,
    )
    .unwrap();
    let got = decode_components64(&data, Default::default(), &[1, 0]).unwrap();
    assert_eq!(got.components[0].samples, [220, -220i64 as u64, 2]);
    assert_eq!(got.components[1].samples, [-100i64 as u64, 120, 10]);
    assert_eq!(
        decode_planar64(&data, Default::default())
            .unwrap()
            .components[1]
            .samples,
        [120, -100i64 as u64, 12]
    );
}

#[test]
fn selection_bypasses_sign_magnitude() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.signed = true;
    opts.tile_width = 3;
    opts.point_transforms
        .insert(0, jpeg2k::PointTransform::SignMagnitude);
    let words = [0x80000000, 0x80000001, 0xffffffff, 0, 1, 0x7fffffff];
    let mut data = vec![];
    jpeg2k::encode_gray32(&words, 6, 1, &opts, &mut data).unwrap();
    let got = decode_components64(&data, Default::default(), &[0]).unwrap();
    assert_eq!(
        got.components[0].samples,
        [-1i64, -2, i32::MIN as i64, 0, 1, i32::MAX as i64].map(|x| x as u64)
    );
}

#[test]
fn selected_window_uses_reduced_grid_and_native_sampling() {
    let mut encoder = Jpeg2kOptions::default();
    encoder.num_decomp_levels = 2;
    encoder.tile_width = 20;
    encoder.tile_height = 17;
    let mut data = vec![];
    encode_planar64(&fixture(), &encoder, &mut data).unwrap();
    let mut opts = DecodeOptions::default();
    opts.reduce = 1;
    // The reduced grid spans [2, 19) × [3, 15). Crop across both tile seams.
    let mut expected = jpeg2k::decode_window64(&data, opts, 3..16, 2..11).unwrap();
    expected.components.truncate(2);
    expected.components.reverse();
    let selected = jpeg2k::decode_window_components64(&data, opts, &[1, 0], 3..16, 2..11).unwrap();
    assert_eq!(selected.origin, (5, 5));
    assert_eq!(selected, expected);
    for (x, y) in [(3..18, 2..11), (3..16, 2..13), (3..3, 2..11)] {
        assert!(jpeg2k::decode_window_components64(&data, opts, &[1, 0], x, y).is_err());
    }
}
