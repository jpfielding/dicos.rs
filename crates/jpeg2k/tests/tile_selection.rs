#![cfg(feature = "encode")]
use jpeg2k::{
    decode_tile64, decode_window64, encode_planar64, ComponentPlane, DecodeOptions, Jpeg2kOptions,
    PacketHeaders, PlanarImage, TileDecoder64,
};

#[test]
fn clipped_tiles_in_raster_order_match_reduced_windows() {
    // The image and tile grids have different origins. Both the first and
    // last tile in each direction are clipped before resolution reduction.
    let image = PlanarImage {
        origin: (5, 7),
        width: 51,
        height: 33,
        components: vec![
            ComponentPlane {
                width: 51,
                height: 33,
                sampling: (1, 1),
                precision: 12,
                signed: false,
                samples: (0..51 * 33).map(|n| n * 37 % 4096).collect(),
            },
            ComponentPlane {
                width: 25,
                height: 16,
                sampling: (2, 2),
                precision: 10,
                signed: true,
                samples: (-200i64..200).map(|n| n as u64).collect(),
            },
        ],
    };
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut encoder = Jpeg2kOptions::default();
        encoder.tile_origin = (1, 2);
        encoder.tile_width = 20;
        encoder.tile_height = 23;
        encoder.num_decomp_levels = 2;
        encoder.high_throughput = ht;
        encoder.packet_headers = PacketHeaders::Main;
        let mut data = Vec::new();
        encode_planar64(&image, &encoder, &mut data).unwrap();
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        for index in [6, usize::MAX] {
            assert!(decode_tile64(&data, opts, index).is_err());
        }
        for reduce in 0..=2 {
            opts.reduce = reduce;
            let decoder = TileDecoder64::new(&data, opts).unwrap();
            assert_eq!(decoder.tile_count(), 6);
            assert!(decoder.tile_bounds(6).is_none());
            assert!(decoder.decode(usize::MAX).is_err());
            let scale = |n: u32| n.div_ceil(1 << reduce);
            let xs = [5, 21, 41, 56].map(scale);
            let ys = [7, 25, 40].map(scale);
            for index in [5, 0, 3, 4, 1, 2, 5] {
                let (x, y) = (index % 3, index / 3);
                assert_eq!(
                    decoder.tile_bounds(index),
                    Some((xs[x]..xs[x + 1], ys[y]..ys[y + 1]))
                );
                let expected = decode_window64(
                    &data,
                    opts,
                    xs[x] - xs[0]..xs[x + 1] - xs[0],
                    ys[y] - ys[0]..ys[y + 1] - ys[0],
                )
                .unwrap();
                let tile = decode_tile64(&data, opts, index).unwrap();
                assert_eq!(decoder.decode(index).unwrap(), tile);
                assert_eq!(tile.origin, (xs[x], ys[y]));
                assert_eq!(tile, expected, "index={index} reduce={reduce} ht={ht}");
            }
        }
        opts.max_samples = Some(51 * 33 + 25 * 16 - 1);
        assert!(decode_tile64(&data, opts, 5).is_err());
    }
}

#[test]
fn reduction_keeps_empty_edge_tile_indices() {
    let mut options = Jpeg2kOptions::default();
    options.tile_width = 9;
    options.tile_height = 8;
    options.num_decomp_levels = 1;
    let mut bytes = Vec::new();
    jpeg2k::encode(&[17; 160], 10, 16, &options, &mut bytes).unwrap();
    let mut opts = DecodeOptions::default();
    opts.reduce = 1;
    let decoder = TileDecoder64::new(&bytes, opts).unwrap();
    assert_eq!(decoder.tile_count(), 4);
    assert_eq!(decoder.tile_bounds(1), Some((5..5, 0..4)));
    assert!(decoder.decode(1).is_err());
    let next = decoder.decode(2).unwrap();
    assert_eq!(next.origin, (0, 4));
    assert_eq!(next.components[0].samples, [17; 20]);
}
