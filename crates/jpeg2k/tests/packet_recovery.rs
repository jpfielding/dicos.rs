#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64_with_report, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions, PacketHeaders,
};

#[test]
fn packet_damage_stops_at_the_next_tile_boundary() {
    let pixels: Vec<u16> = (0..48 * 8).map(|i| (i * 37 + 5) % 256).collect();
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        // Three precincts per tile. At level zero each maps to eight columns.
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 0;
        opts.tile_width = 24;
        opts.cb_width_exp = 3;
        opts.cb_height_exp = 3;
        opts.precinct_exponents = vec![(3, 3)];
        opts.packet_headers = headers;
        opts.eph = true;
        let mut stream = Vec::new();
        encode(&pixels, 48, 8, &opts, &mut stream).unwrap();
        let strict = DecodeOptions::default();
        assert!(!strict.conceal_packet_errors);
        let mut preview = strict;
        preview.conceal_packet_errors = true;
        let packets = packet_index(&stream, strict).unwrap();
        let parts = tile_part_index(&stream, strict).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(packets.len(), 6);
        let check = |bytes: &[u8], start: usize| {
            assert!(decode_planar64_with_report(bytes, strict).is_err());
            assert!(packet_index(bytes, preview).is_err());
            assert!(jpeg2k::decode_partial_planar64(bytes, preview).is_err());
            for threads in [1, 2] {
                let mut options = preview;
                options.threads = std::num::NonZeroUsize::new(threads);
                let (image, report) = decode_planar64_with_report(bytes, options).unwrap();
                assert_eq!(report.incomplete_tiles, 1);
                assert_eq!(report.concealed_blocks, 0);
                let actual = &image.components[0].samples;
                assert_eq!(actual.len(), pixels.len());
                for (i, &value) in actual.iter().enumerate() {
                    let expected = if (start..24).contains(&(i % 48)) {
                        128
                    } else {
                        pixels[i]
                    };
                    assert_eq!(value, u64::from(expected), "{headers:?} pixel {i}");
                }
            }
        };
        // Damage the second packet's EPH without touching the third packet.
        let mut damaged = stream.clone();
        let second = &packets[1];
        let end = second
            .packed_header
            .as_ref()
            .map_or(second.header_end, |r| r.end);
        assert_eq!(&damaged[end - 2..end], &[0xff, 0x92]);
        damaged[end - 1] = 0;
        check(&damaged, 8);

        // Shorten the last body, preserving the following tile's SOT.
        let mut shortened = stream.clone();
        let part = &parts[0].range;
        assert_eq!(part.end, packets[2].range.end);
        shortened.remove(part.end - 1);
        shortened[part.start + 6..part.start + 10]
            .copy_from_slice(&((part.len() - 1) as u32).to_be_bytes());
        check(&shortened, 16);

        // Damaged tile framing must never be guessed.
        stream[part.start + 2..part.start + 4].copy_from_slice(&9u16.to_be_bytes());
        assert!(decode_planar64_with_report(&stream, preview).is_err());
    }
}

#[test]
fn absent_headers_are_counted_once_per_tile() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.tile_width = 8;
    opts.tile_height = 8;
    let mut stream = Vec::new();
    encode(&[55; 32 * 8], 32, 8, &opts, &mut stream).unwrap();
    let mut preview = DecodeOptions::default();
    let parts = tile_part_index(&stream, preview).unwrap();
    let packets = packet_index(&stream, preview).unwrap();
    assert_eq!(packets.len(), 4);
    for i in [2, 0] {
        stream.drain(packets[i].range.clone());
        let start = parts[i].range.start;
        let remaining = parts[i].range.len() - packets[i].range.len();
        stream[start + 6..start + 10].copy_from_slice(&(remaining as u32).to_be_bytes());
    }
    assert!(decode_planar64_with_report(&stream, preview).is_err());
    preview.conceal_packet_errors = true;
    preview.threads = std::num::NonZeroUsize::new(4);
    let (image, report) = decode_planar64_with_report(&stream, preview).unwrap();
    assert_eq!(report.incomplete_tiles, 2);
    for row in image.components[0].samples.chunks_exact(16) {
        assert_eq!(row, [[128; 8], [55; 8]].concat());
    }
}
