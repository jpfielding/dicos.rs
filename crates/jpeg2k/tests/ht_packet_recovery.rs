#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar64_with_report, encode, packet_index, tile_part_index, DecodeOptions,
    Jpeg2kOptions,
};
use std::{fs, process::Command};

#[test]
fn damaged_packet_preserves_completed_precinct_and_following_tile() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.tile_width = 64;
    opts.tile_height = 32;
    opts.num_decomp_levels = 0;
    opts.precinct_exponents = vec![(5, 5)];
    opts.cb_width_exp = 5;
    opts.cb_height_exp = 5;
    let mut expected: Vec<u16> = (0..192 * 32)
        .map(|i| ((i * 17 + i / 192) % 256) as u16)
        .collect();
    let mut data = Vec::new();
    encode(&expected, 192, 32, &opts, &mut data).unwrap();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    let packets = packet_index(&data, decode).unwrap();
    let parts = tile_part_index(&data, decode).unwrap();
    assert_eq!(packets.len(), 6);
    assert_eq!(parts.len(), 3);

    // Keep the last packet header in the middle tile but remove its body.
    // Psot must point exactly to the next SOT.
    let part = &parts[1].range;
    let packet = &packets[3];
    assert_eq!(packet.range.end, part.end);
    data.drain(packet.header_end..part.end);
    let len = (packet.header_end - part.start) as u32;
    data[part.start + 6..part.start + 10].copy_from_slice(&len.to_be_bytes());
    for row in expected.chunks_exact_mut(192) {
        row[96..128].fill(128);
    }

    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_some() {
        let dir = std::env::temp_dir().join(format!("ojph-packet-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("damaged.j2c"), &data).unwrap();
        let output = Command::new("ojph_expand")
            .current_dir(&dir)
            .args(["-i", "damaged.j2c", "-o", "out.pgm", "-resilient", "true"])
            .output();
        let pgm = fs::read(dir.join("out.pgm"));
        fs::remove_dir_all(dir).unwrap();
        let output = output.expect("run ojph_expand");
        assert!(output.status.success(), "{output:?}");
        let pgm = pgm.unwrap();
        let pixels = pgm.strip_prefix(b"P5\n192 32\n255\n").unwrap();
        assert!(pixels
            .iter()
            .copied()
            .map(u16::from)
            .eq(expected.iter().copied()));
    }
    assert!(decode_planar64_with_report(&data, decode).is_err());
    decode.conceal_block_errors = true;
    assert!(decode_planar64_with_report(&data, decode).is_err());
    decode.conceal_packet_errors = true;
    let (image, report) = decode_planar64_with_report(&data, decode).unwrap();
    assert_eq!(report.incomplete_tiles, 1);
    assert_eq!(report.concealed_blocks, 0);
    assert!(image.components[0]
        .samples
        .iter()
        .copied()
        .eq(expected.into_iter().map(u64::from)));
}
