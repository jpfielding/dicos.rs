#![cfg(feature = "encode")]
use jpeg2k::{
    decode_partial_window64, decode_window64, encode_planar64, tile_part_index, ComponentPlane,
    DecodeOptions, Jpeg2kOptions, PacketHeaders, PlanarImage,
};

fn tiled(ht: bool, headers: PacketHeaders) -> (Vec<u8>, DecodeOptions) {
    let image = PlanarImage {
        origin: (5, 7),
        width: 51,
        height: 33,
        components: vec![ComponentPlane {
            width: 51,
            height: 33,
            sampling: (1, 1),
            precision: 12,
            signed: false,
            samples: (0..51 * 33).map(|n| n * 37 % 4096).collect(),
        }],
    };
    let mut encoder = Jpeg2kOptions::default();
    encoder.tile_origin = (1, 2);
    encoder.tile_width = 20;
    encoder.tile_height = 23;
    encoder.num_decomp_levels = 2;
    encoder.high_throughput = ht;
    encoder.packet_headers = headers;
    let mut data = Vec::new();
    encode_planar64(&image, &encoder, &mut data).unwrap();
    let mut opts = DecodeOptions::default();
    opts.high_throughput = ht;
    (data, opts)
}

#[test]
fn clipped_row_on_offset_and_reduced_grids() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::TilePart,
            PacketHeaders::Main,
        ] {
            let (data, mut opts) = tiled(ht, headers);
            let parts = tile_part_index(&data, opts).unwrap();
            assert_eq!(parts.len(), 6);
            for reduce in 0..=2 {
                opts.reduce = reduce;
                let scale = |n: u32| n.div_ceil(1 << reduce);
                // Cross the second tile and include the entire clipped right edge.
                let x = scale(21) - scale(5) + 1..scale(56) - scale(5);
                let y = 1..scale(25) - scale(7);
                let expected = decode_window64(&data, opts, x.clone(), y.clone()).unwrap();
                for end in [parts[2].range.end, parts[3].header_end + 1] {
                    let prefix = &data[..end];
                    assert_eq!(
                        decode_partial_window64(prefix, opts, x.clone(), y.clone()).unwrap(),
                        expected
                    );
                    assert!(decode_window64(prefix, opts, x.clone(), y.clone()).is_err());
                    // One more row requires samples from the next row of tiles.
                    assert!(
                        decode_partial_window64(prefix, opts, x.clone(), 1..y.end + 1).is_err()
                    );
                }
                assert!(decode_partial_window64(&data[..parts[1].range.end], opts, x, y).is_err());
            }
        }
    }
}

#[test]
fn explicit_eoc_does_not_excuse_missing_tiles() {
    let (data, opts) = tiled(false, PacketHeaders::Inline);
    let parts = tile_part_index(&data, opts).unwrap();
    let mut prefix = data[..parts[0].range.end].to_vec();
    assert_eq!(
        decode_partial_window64(&prefix, opts, 0..16, 0..18).unwrap(),
        decode_window64(&data, opts, 0..16, 0..18).unwrap()
    );
    assert!(decode_partial_window64(&prefix, opts, 0..0, 0..18).is_err());
    assert!(decode_partial_window64(&prefix, opts, 0..52, 0..18).is_err());
    prefix.extend([0xff, 0xd9]);
    assert!(decode_partial_window64(&prefix, opts, 0..16, 0..18).is_err());
}

#[test]
fn stop_after_first_precinct_in_a_single_tile() {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    options.precinct_exponents = vec![(4, 4)];
    let samples = (0..4096u16).map(|v| v * 13).collect::<Vec<_>>();
    let mut data = Vec::new();
    jpeg2k::encode(&samples, 64, 64, &options, &mut data).unwrap();
    let mut opts = DecodeOptions::default();
    let packets = jpeg2k::packet_index(&data, opts).unwrap();
    assert_eq!(packets.len(), 16);
    let end = packets[0].range.end;
    let expected = decode_window64(&data, opts, 0..16, 0..16).unwrap();
    assert_eq!(
        decode_partial_window64(&data[..end], opts, 0..16, 0..16).unwrap(),
        expected
    );
    assert!(decode_partial_window64(&data[..end - 1], opts, 0..16, 0..16).is_err());
    assert!(decode_partial_window64(&data[..end], opts, 0..17, 0..16).is_err());
    opts.max_samples = Some(256);
    assert!(decode_partial_window64(&data[..end], opts, 0..16, 0..16).is_err());
    opts.reduce = u8::MAX;
    assert!(decode_partial_window64(&data[..end], opts, 0..1, 0..1).is_err());
}

#[test]
fn tile_prefix_uses_absolute_reduced_bounds_and_requires_requested_packets() {
    use jpeg2k::{decode_partial_tile64, decode_tile64};
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::TilePart,
            PacketHeaders::Main,
        ] {
            let (data, mut opts) = tiled(ht, headers);
            let parts = tile_part_index(&data, opts).unwrap();
            for index in [0, 2, 4, 5] {
                let part = &parts[index];
                let prefix = &data[..part.range.end];
                assert!(decode_partial_tile64(&data[..part.header_end], opts, index).is_err());
                for reduce in 0..=2 {
                    opts.reduce = reduce;
                    let expected = decode_tile64(&data, opts, index).unwrap();
                    assert_eq!(
                        decode_partial_tile64(prefix, opts, index).unwrap(),
                        expected
                    );
                    assert_eq!(decode_partial_tile64(&data, opts, index).unwrap(), expected);
                    assert!(decode_partial_tile64(prefix, opts, index + 1).is_err());
                }
                opts.reduce = 0;
            }
            let mut early = data[..parts[0].range.end].to_vec();
            assert!(decode_partial_tile64(&early, opts, usize::MAX).is_err());
            early.extend([0xff, 0xd9]);
            assert!(decode_partial_tile64(&early, opts, 0).is_err());
        }
    }
}

#[test]
fn tile_prefix_respects_full_image_budget() {
    let (data, mut opts) = tiled(false, PacketHeaders::Inline);
    let parts = tile_part_index(&data, opts).unwrap();
    let prefix = &data[..parts[0].range.end];
    opts.max_samples = Some(51 * 33 - 1);
    assert!(jpeg2k::decode_partial_tile64(prefix, opts, 0).is_err());
    assert!(jpeg2k::decode_partial_tile_components64(prefix, opts, 0, &[0]).is_err());
    opts.max_samples = Some(51 * 33);
    assert!(jpeg2k::decode_partial_tile64(prefix, opts, 0).is_ok());
}

#[test]
fn trailing_header_does_not_invalidate_a_complete_tile() {
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        let mut options = Jpeg2kOptions::default();
        options.num_decomp_levels = 1;
        options.tile_width = 16;
        options.plt = true;
        options.tile_part_comments.push(jpeg2k::TilePartComment {
            tile: 1,
            part: 0,
            comment: jpeg2k::Comment::Binary(vec![0xff, 0x93, 0xff, 0xd9, 42]),
        });
        options.packet_headers = mode;
        let samples = (0..512u16).map(|v| v * 91).collect::<Vec<_>>();
        let mut data = Vec::new();
        jpeg2k::encode(&samples, 32, 16, &options, &mut data).unwrap();
        let opts = DecodeOptions::default();
        let parts = tile_part_index(&data, opts).unwrap();
        let expected = jpeg2k::decode_tile64(&data, opts, 0).unwrap();
        let start = parts[1].range.start;
        assert!(parts[1].header_end > start + 14);
        for end in start..=parts[1].header_end {
            let prefix = &data[..end];
            let tile = jpeg2k::decode_partial_tile64(prefix, opts, 0)
                .unwrap_or_else(|e| panic!("{mode:?} cut {}: {e}", end - start));
            assert_eq!(tile, expected);
            assert!(jpeg2k::decode_partial_tile64(prefix, opts, 1).is_err());
        }
        for (pos, value) in [(3, 9), (10, 1), (12, 0), (13, 0x90), (14, 0xff)] {
            let mut broken = data[..start + 16].to_vec();
            broken[start + pos] = value;
            assert!(
                jpeg2k::decode_partial_tile64(&broken, opts, 0).is_err(),
                "{mode:?} at {pos}"
            );
        }
    }
}
