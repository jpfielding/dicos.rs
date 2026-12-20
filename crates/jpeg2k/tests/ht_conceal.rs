#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar, encode, packet_index, DecodeOptions, Jpeg2kOptions};
use std::{fs, process::Command};

#[test]
fn damaged_cleanup_is_confined_to_one_block() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.precinct_exponents = vec![(5, 5)];
    opts.cb_width_exp = 5;
    opts.cb_height_exp = 5;
    let mut expected: Vec<u16> = (0..96 * 32)
        .map(|i| ((i * 17 + i / 96) % 256) as u16)
        .collect();
    let mut data = Vec::new();
    encode(&expected, 96, 32, &opts, &mut data).unwrap();

    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    let packets = packet_index(&data, decode).unwrap();
    assert_eq!(packets.len(), 3);
    // One cleanup per packet. Set the middle block's 12-bit Scup to zero
    // while preserving the packet framing and the other two blocks.
    let end = packets[1].range.end;
    data[end - 2] &= 0xf0;
    data[end - 1] = 0;
    assert!(decode_planar(&data, decode).is_err());
    decode.conceal_block_errors = true;
    for row in expected.chunks_exact_mut(96) {
        row[32..64].fill(128); // unsigned level shift of zero coefficients
    }
    let (_, report) = jpeg2k::decode_planar64_with_report(&data, decode).unwrap();
    assert_eq!(report.concealed_blocks, 1);
    let image = decode_planar(&data, decode).unwrap();
    assert!(image.components[0].samples == expected);
    assert!(decode_planar(&data[..end - 1], decode).is_err());

    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_some() {
        let dir = std::env::temp_dir().join(format!("ojph-conceal-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("damaged.j2c"), data).unwrap();
        let output = Command::new("ojph_expand")
            .current_dir(&dir)
            .args(["-i", "damaged.j2c", "-o", "out.pgm", "-resilient", "true"])
            .output();
        let pgm = fs::read(dir.join("out.pgm"));
        fs::remove_dir_all(dir).unwrap();
        let output = output.expect("run ojph_expand");
        assert!(output.status.success(), "{output:?}");
        let pgm = pgm.unwrap();
        let pixels = pgm.strip_prefix(b"P5\n96 32\n255\n").unwrap();
        assert!(pixels.iter().copied().map(u16::from).eq(expected));
    }
}
