#![cfg(feature = "encode")]
use jpeg2k::{
    decode_partial_window64, decode_partial_window_components64, decode_window64,
    decode_window_components64, encode_planar64, tile_part_index, ComponentPlane, DecodeOptions,
    Jpeg2kOptions, PacketHeaders, PlanarImage,
};
use std::num::NonZeroUsize;

#[test]
fn parallel_reduced_windows_skip_tiles_and_preserve_native_sampling() {
    let plane = |width, height, sampling, seed: u32| ComponentPlane {
        width,
        height,
        sampling,
        precision: 12,
        signed: false,
        samples: (0..width * height)
            .map(|i| u64::from((i * seed + 7) % 4096))
            .collect(),
    };
    // Reference grid [5,56) x [7,40). Round both endpoints up independently.
    let image = PlanarImage {
        origin: (5, 7),
        width: 51,
        height: 33,
        components: vec![
            plane(51, 33, (1, 1), 37),
            plane(25, 33, (2, 1), 11),
            plane(25, 16, (2, 2), 83),
        ],
    };
    let mut encoder = Jpeg2kOptions::default();
    encoder.tile_origin = (1, 2);
    encoder.tile_width = 20;
    encoder.tile_height = 23;
    encoder.num_decomp_levels = 2;
    encoder.packet_headers = PacketHeaders::Main;
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        encoder.high_throughput = ht;
        let mut data = Vec::new();
        encode_planar64(&image, &encoder, &mut data).unwrap();
        let mut serial = DecodeOptions::default();
        serial.high_throughput = ht;
        let parts = tile_part_index(&data, serial).unwrap();
        assert_eq!(parts.len(), 6);
        let prefix = &data[..parts[2].range.end];
        for reduce in 0..=2 {
            serial.reduce = reduce;
            let scale = |n: u32| n.div_ceil(1 << reduce);
            // Only tiles 1 and 2 contribute. Tile 0 is present but outside
            // the crop and the second row of tiles is missing in the prefix.
            let x = scale(21) - scale(5) + 1..scale(56) - scale(5);
            let y = 1..scale(25) - scale(7);
            let expected = decode_window64(&data, serial, x.clone(), y.clone()).unwrap();
            let mut selected = expected.clone();
            selected.components = vec![
                expected.components[2].clone(),
                expected.components[0].clone(),
            ];
            for threads in [2, 3, usize::MAX] {
                let mut opts = serial;
                opts.threads = NonZeroUsize::new(threads);
                assert_eq!(
                    decode_window64(&data, opts, x.clone(), y.clone()).unwrap(),
                    expected
                );
                assert_eq!(
                    decode_partial_window64(prefix, opts, x.clone(), y.clone()).unwrap(),
                    expected
                );
                assert_eq!(
                    decode_window_components64(&data, opts, &[2, 0], x.clone(), y.clone()).unwrap(),
                    selected
                );
                assert_eq!(
                    decode_partial_window_components64(prefix, opts, &[2, 0], x.clone(), y.clone())
                        .unwrap(),
                    selected
                );
                assert!(decode_partial_window_components64(
                    prefix,
                    opts,
                    &[2, 0],
                    x.clone(),
                    1..y.end + 1
                )
                .is_err());
            }
        }
    }
}
