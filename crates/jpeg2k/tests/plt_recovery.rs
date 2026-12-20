#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64_with_report, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions, ProgressionOrder, TileParts,
};

fn check_recovery(ht: bool, split: bool) {
    let pixels: Vec<u16> = (0..32 * 8).map(|i| (i * 37 + 5) % 256).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.cb_width_exp = 3;
    opts.cb_height_exp = 3;
    opts.precinct_exponents = vec![(3, 3)];
    opts.progression = ProgressionOrder::Lrcp;
    opts.high_throughput = ht;
    opts.plt = true;
    opts.sop = true;
    opts.eph = true;
    if split {
        opts.preview_layers = vec![2];
        opts.tile_parts = TileParts::Layer;
    }
    let mut stream = Vec::new();
    encode(&pixels, 32, 8, &opts, &mut stream).unwrap();
    let mut strict = DecodeOptions::default();
    strict.high_throughput = ht;
    let (pristine, _) = decode_planar64_with_report(&stream, strict).unwrap();
    assert!(pristine.components[0]
        .samples
        .iter()
        .copied()
        .eq(pixels.iter().copied().map(u64::from)));
    let packets = packet_index(&stream, strict).unwrap();
    let parts = tile_part_index(&stream, strict).unwrap();
    assert_eq!(parts.len(), if split { 2 } else { 1 });
    assert_eq!(packets.len(), 4 * parts.len());
    let check = |bytes: &[u8], lost: std::ops::Range<usize>| {
        assert!(decode_planar64_with_report(bytes, strict).is_err());
        let mut preview = strict;
        preview.conceal_packet_errors = true;
        let (image, report) = decode_planar64_with_report(bytes, preview).unwrap();
        assert_eq!(report.incomplete_tiles, 1);
        assert_eq!(report.concealed_blocks, 0);
        for (i, &pixel) in pixels.iter().enumerate() {
            let expected = if lost.contains(&(i % 32)) { 128 } else { pixel };
            assert_eq!(
                image.components[0].samples[i],
                u64::from(expected),
                "ht={ht} split={split} pixel {i}"
            );
        }
    };

    // One level-zero precinct per eight columns. The second precinct's
    // subsequent layers must be skipped even across a tile-part boundary.
    let start = packets[1].range.start;
    let end = packets[1].header_end;
    assert_eq!(stream[start..start + 4], [0xff, 0x91, 0, 4]);
    assert_eq!(stream[end - 2..end], [0xff, 0x92]);
    let plt = stream.windows(2).position(|m| m == [0xff, 0x58]).unwrap();
    if !split {
        // Move one byte between adjacent packets without changing the total.
        let mut inconsistent = stream.clone();
        assert!((1..127).contains(&inconsistent[plt + 5]));
        assert!((2..128).contains(&inconsistent[plt + 6]));
        inconsistent[plt + 5] += 1;
        inconsistent[plt + 6] -= 1;
        let mut preview = strict;
        preview.conceal_packet_errors = true;
        let err = decode_planar64_with_report(&inconsistent, preview)
            .err()
            .unwrap();
        assert!(err.to_string().contains("PLT packet length mismatch"));
    }
    for offset in [start + 3, end - 1] {
        let mut damaged = stream.clone();
        damaged[offset] = 0;
        check(&damaged, 8..16);
        if split {
            // Two independent losses in this tile still count only once.
            damaged[packets[2].header_end - 1] = 0;
            check(&damaged, 8..24);
        } else {
            // Bad Zplt prevents resynchronization. Keep just the prefix.
            damaged[plt + 4] = 1;
            check(&damaged, 8..32);
        }
    }
}

#[test]
fn inline_packet_recovery() {
    check_recovery(false, true);
    check_recovery(false, false);
}

#[cfg(feature = "htj2k")]
#[test]
fn inline_ht_packet_recovery() {
    check_recovery(true, true);
    check_recovery(true, false);
}
