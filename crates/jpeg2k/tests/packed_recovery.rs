#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64_with_report, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions, PacketHeaders, ProgressionOrder, TileParts,
};

fn check_recovery(mode: PacketHeaders, sop: bool, ht: bool) {
    // Four precincts per layer. The third has an empty body without SOP.
    let pixels: Vec<u16> = (0..32 * 8)
        .map(|i| {
            if (16..24).contains(&(i % 32)) {
                128
            } else {
                (i * 37 + 5) % 256
            }
        })
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = ht;
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.cb_width_exp = 3;
    opts.cb_height_exp = 3;
    opts.precinct_exponents = vec![(3, 3)];
    opts.progression = ProgressionOrder::Lrcp;
    opts.plt = true;
    opts.sop = sop;
    opts.eph = true;
    opts.packet_headers = mode;
    opts.preview_layers = vec![2];
    opts.tile_parts = TileParts::Layer;
    let mut stream = Vec::new();
    encode(&pixels, 32, 8, &opts, &mut stream).unwrap();
    let mut strict = DecodeOptions::default();
    strict.high_throughput = ht;
    let packets = packet_index(&stream, strict).unwrap();
    assert_eq!(tile_part_index(&stream, strict).unwrap().len(), 2);
    assert_eq!(packets.len(), 8);
    let mut preview = strict;
    preview.conceal_packet_errors = true;
    let (clean, report) = decode_planar64_with_report(&stream, preview).unwrap();
    assert_eq!(report.incomplete_tiles, 0);
    assert!(clean.components[0]
        .samples
        .iter()
        .copied()
        .eq(pixels.iter().copied().map(u64::from)));

    // Damage the second precinct in the first layer. Its later layer must
    // be skipped without losing either independent nonempty precinct.
    let header = packets[1].packed_header.clone().unwrap();
    assert_eq!(&stream[header.end - 2..header.end], &[0xff, 0x92]);
    // Missing EPH disqualifies the entire table. No precinct has completed
    // its final layer at the point where the damaged header is encountered.
    let mut missing = stream.clone();
    missing[header.end - 1] = 0;
    assert!(decode_planar64_with_report(&missing, strict).is_err());
    let (fallback, report) = decode_planar64_with_report(&missing, preview).unwrap();
    assert_eq!(report.incomplete_tiles, 1);
    assert!(fallback.components[0].samples.iter().all(|&v| v == 128));
    if sop {
        let start = packets[1].range.start;
        assert_eq!(&stream[start..start + 4], &[0xff, 0x91, 0, 4]);
        stream[start + 3] = 0;
    } else {
        assert!(packets[2].range.is_empty());
        assert!(header.len() > 3);
        // A false empty flag makes the expected EPH position invalid.
        stream[header.start] = 0;
    }
    assert!(decode_planar64_with_report(&stream, strict).is_err());
    assert!(packet_index(&stream, preview).is_err());
    let (image, report) = decode_planar64_with_report(&stream, preview).unwrap();
    assert_eq!(report.incomplete_tiles, 1);
    assert_eq!(report.concealed_blocks, 0);
    for (i, &pixel) in pixels.iter().enumerate() {
        let expected = if (8..16).contains(&(i % 32)) {
            128
        } else {
            pixel
        };
        assert_eq!(
            image.components[0].samples[i],
            u64::from(expected),
            "{mode:?}, sop={sop}, pixel {i}"
        );
    }
}

#[test]
fn packed_damaged_sop() {
    for mode in [PacketHeaders::Main, PacketHeaders::TilePart] {
        check_recovery(mode, true, false);
        #[cfg(feature = "htj2k")]
        check_recovery(mode, true, true);
    }
}

#[test]
fn packed_damaged_header_with_empty_bodies() {
    for mode in [PacketHeaders::Main, PacketHeaders::TilePart] {
        check_recovery(mode, false, false);
        #[cfg(feature = "htj2k")]
        check_recovery(mode, false, true);
    }
}
