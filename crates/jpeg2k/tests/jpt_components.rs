#![cfg(feature = "encode")]
use jpeg2k::{
    decode_components64, decode_jpt_components64, decode_jpt_planar64,
    decode_jpt_window_components64, decode_window_components64, encode_rgb, packet_index,
    tile_part_index, DecodeOptions, Jpeg2kOptions, ProgressionOrder, TileParts,
};

fn options(tile_width: u32, parts: TileParts) -> Jpeg2kOptions {
    let mut encoder = Jpeg2kOptions::default();
    encoder.precision = 8;
    encoder.multi_component_transform = true;
    encoder.num_decomp_levels = 2;
    encoder.progression = ProgressionOrder::Cprl;
    encoder.tile_width = tile_width;
    encoder.tile_parts = parts;
    encoder
}

fn encode_stream(encoder: &Jpeg2kOptions) -> Vec<u8> {
    let pixels: Vec<_> = (0..32 * 16u16)
        .map(|i| [i % 256, i * 7 % 256, (i * 13 + 11) % 256])
        .collect();
    let mut data = Vec::new();
    encode_rgb(&pixels, 32, 16, encoder, &mut data).unwrap();
    data
}

fn response(data: &[u8], end: usize, complete: bool) -> Vec<u8> {
    let start = tile_part_index(data, Default::default()).unwrap()[0]
        .range
        .start;
    let mut out = Vec::new();
    for (id, class, payload) in [
        (0x50, 6, &data[..start]),
        (if complete { 0x50 } else { 0x40 }, 4, &data[start..end]),
    ] {
        out.extend([id, class, 0]);
        assert!(payload.len() < 1 << 14);
        if payload.len() >= 128 {
            out.push(128 | (payload.len() >> 7) as u8);
        }
        out.push((payload.len() & 127) as u8);
        out.extend(payload);
    }
    out.extend([0, if complete { 1 } else { 4 }, 0]);
    out
}

fn component_end(data: &[u8], reduce: u8) -> usize {
    let packets = packet_index(data, Default::default()).unwrap();
    let p = packets
        .iter()
        .rfind(|p| p.tile == 0 && p.component == 1 && p.resolution <= 2 - reduce)
        .unwrap();
    assert!(p.range.end > p.header_end);
    p.range.end
}

#[test]
fn coded_components_stop_at_last_required_packet() {
    let opts = DecodeOptions::default();
    for parts in [TileParts::Single, TileParts::Component] {
        let data = encode_stream(&options(32, parts));
        let end = component_end(&data, 0);
        let full = response(&data, data.len() - 2, true);
        let prefix = response(&data, end, false);
        let expected = decode_components64(&data, opts, &[1, 0]).unwrap();
        // RCT of [0,0,11] yields biased B-G of 139 and luma 2.
        assert_eq!(expected.components[0].samples[0], 139);
        assert_eq!(expected.components[1].samples[0], 2);
        for input in [&full, &prefix] {
            assert_eq!(
                decode_jpt_components64(0, &[input], opts, &[1, 0]).unwrap(),
                expected
            );
        }
        assert!(decode_jpt_planar64(0, &[&prefix], opts).is_err());
        for invalid in [&[][..], &[1, 1], &[3], &[2], &[1, 0, 2]] {
            assert!(decode_jpt_components64(0, &[&prefix], opts, invalid).is_err());
        }
        let short = response(&data, end - 1, false);
        assert!(decode_jpt_components64(0, &[&short], opts, &[1]).is_err());
        assert!(decode_jpt_components64(0, &[&prefix[..prefix.len() - 1]], opts, &[1]).is_err());
    }
}

#[test]
fn reduced_component_window_omits_later_tile_and_fine_packets() {
    let data = encode_stream(&options(16, TileParts::Single));
    let mut opts = DecodeOptions::default();
    opts.reduce = 1;
    let prefix = response(&data, component_end(&data, 1), false);
    let decode = |x| decode_jpt_window_components64(0, &[&prefix], opts, &[1, 0], x, 1..7);
    assert_eq!(
        decode(2..8).unwrap(),
        decode_window_components64(&data, opts, &[1, 0], 2..8, 1..7).unwrap()
    );
    assert!(decode(2..9).is_err());
    assert!(decode(2..2).is_err());
    assert!(decode_jpt_components64(0, &[&prefix], opts, &[1]).is_err());
}

#[test]
fn component_prefix_survives_every_cut_in_next_header() {
    use jpeg2k::{Comment, PacketHeaders, TilePartComment};
    let opts = DecodeOptions::default();
    for placement in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        let mut encoder = options(32, TileParts::Component);
        encoder.packet_headers = placement;
        encoder.plt = true;
        encoder.tile_part_comments.push(TilePartComment {
            tile: 0,
            part: 2,
            comment: Comment::Binary(vec![0xff, 0x93, 0xff, 0xd9, 0xff, 0x90, 0]),
        });
        let data = encode_stream(&encoder);
        let parts = tile_part_index(&data, opts).unwrap();
        let next = &parts[2];
        assert_eq!(component_end(&data, 0), next.range.start);
        let expected = decode_components64(&data, opts, &[1, 0]).unwrap();
        for end in next.range.start..=next.header_end {
            let prefix = response(&data, end, false);
            let selected = decode_jpt_components64(0, &[&prefix], opts, &[1, 0])
                .unwrap_or_else(|e| panic!("{placement:?} cut {}: {e}", end - next.range.start));
            assert_eq!(selected, expected);
            assert!(decode_jpt_components64(0, &[&prefix], opts, &[2]).is_err());
        }
    }
}
