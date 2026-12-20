#![cfg(feature = "encode")]
use jpeg2k::{
    decode_components64, decode_partial_components64, decode_partial_planar64,
    decode_partial_window_components64, decode_window_components64, encode_rgb, packet_index,
    DecodeOptions, Jpeg2kOptions, ProgressionOrder, TileParts,
};

fn stream(tiled: bool, parts: TileParts) -> Vec<u8> {
    let mut encoder = Jpeg2kOptions::default();
    encoder.precision = 8;
    encoder.multi_component_transform = true;
    encoder.num_decomp_levels = 2;
    encoder.progression = ProgressionOrder::Cprl;
    encoder.tile_parts = parts;
    if tiled {
        encoder.tile_width = 32;
    }
    let pixels: Vec<_> = (0..64 * 32u16)
        .map(|i| [i % 256, (i * 7) % 256, (i * 13 + 11) % 256])
        .collect();
    let mut data = Vec::new();
    encode_rgb(&pixels, 64, 32, &encoder, &mut data).unwrap();
    data
}

// CPRL groups all resolution levels for each coded component together.
fn end_of_second_component(data: &[u8]) -> usize {
    let packets = packet_index(data, DecodeOptions::default()).unwrap();
    let last = packets
        .iter()
        .rfind(|p| p.tile == 0 && p.component == 1)
        .unwrap();
    assert!(last.range.end > last.header_end);
    last.range.end
}

#[test]
fn component_prefix_preserves_coded_order_without_inverse_rct() {
    let opts = DecodeOptions::default();
    for parts in [TileParts::Single, TileParts::Component] {
        let data = stream(false, parts);
        let end = end_of_second_component(&data);
        let prefix = &data[..end];
        let expected = decode_components64(&data, opts, &[1, 0]).unwrap();
        // First pixel is [0,0,11]. Cb is level-shifted B-G and Y is floor(11/4).
        assert_eq!(expected.components[0].samples[0], 139);
        assert_eq!(expected.components[1].samples[0], 2);
        assert_eq!(
            decode_partial_components64(prefix, opts, &[1, 0]).unwrap(),
            expected
        );
        assert_eq!(
            decode_partial_components64(&data, opts, &[1, 0]).unwrap(),
            expected
        );
        assert!(decode_partial_planar64(prefix, opts).is_err());
        assert!(decode_components64(prefix, opts, &[1, 0]).is_err());
        assert!(decode_partial_components64(&data[..end - 1], opts, &[1]).is_err());
        for invalid in [&[][..], &[1, 1], &[2], &[0, 2], &[3]] {
            assert!(decode_partial_components64(prefix, opts, invalid).is_err());
        }
    }
}

#[test]
fn component_window_needs_only_intersecting_tiles() {
    let opts = DecodeOptions::default();
    let data = stream(true, TileParts::Single);
    let end = end_of_second_component(&data);
    let prefix = &data[..end];
    let expected = decode_window_components64(&data, opts, &[1, 0], 5..32, 3..32).unwrap();
    assert_eq!(
        decode_partial_window_components64(prefix, opts, &[1, 0], 5..32, 3..32).unwrap(),
        expected
    );
    assert!(decode_partial_window_components64(prefix, opts, &[1, 0], 5..33, 3..32).is_err());
    assert!(decode_partial_window_components64(prefix, opts, &[2], 5..32, 3..32).is_err());
    assert!(
        decode_partial_window_components64(&data[..end - 1], opts, &[1], 0..32, 0..32).is_err()
    );
    assert!(decode_partial_components64(prefix, opts, &[0]).is_err());
}

#[test]
fn tile_selection_can_stop_before_the_last_coded_component() {
    use jpeg2k::{
        decode_partial_tile64, decode_partial_tile_components64, decode_tile_components64,
    };
    let opts = DecodeOptions::default();
    for parts in [TileParts::Single, TileParts::Component] {
        let data = stream(true, parts);
        let end = end_of_second_component(&data);
        let prefix = &data[..end];
        let expected = decode_tile_components64(&data, opts, 0, &[1, 0]).unwrap();
        for bytes in [prefix, &data[..]] {
            assert_eq!(
                decode_partial_tile_components64(bytes, opts, 0, &[1, 0]).unwrap(),
                expected
            );
        }
        assert!(decode_partial_tile64(prefix, opts, 0).is_err());
        assert!(decode_partial_tile_components64(prefix, opts, 1, &[0]).is_err());
        assert!(decode_partial_tile_components64(&data[..end - 1], opts, 0, &[1]).is_err());
        for invalid in [&[][..], &[1, 1], &[2], &[3]] {
            assert!(decode_partial_tile_components64(prefix, opts, 0, invalid).is_err());
        }
    }
}
