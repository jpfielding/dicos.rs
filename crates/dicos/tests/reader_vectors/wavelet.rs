use dicos::{
    codec_registry::{decode_frame, decode_frame_sniffed},
    transfer,
};

#[test]
fn part1_pixels() {
    // SOC and SIZ: one unsigned 8-bit component in a single 3 × 1 tile.
    let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
    for field in [3u32, 1, 0, 0, 3, 1, 0, 0] {
        data.extend(field.to_be_bytes());
    }
    data.extend([0, 1, 7, 1, 1]);
    // COD and QCD: one reversible layer, no decomposition, two guard bits.
    data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
    data.extend([0xff, 0x5c, 0, 4, 0x40, 0x40]);
    // SOT, SOD and a single cleanup pass. OpenJPEG 2.5.4 encodes the
    // level-shifted coefficients [0, 1, -1] as MQ bytes 0x0a, 0x7f.
    data.extend([0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 18, 0, 1, 0xff, 0x93]);
    data.extend([0xc0, 0x22, 0x0a, 0x7f, 0xff, 0xd9]);
    let expected = [128, 129, 127];
    assert_eq!(
        decode_frame(&data, 3, 1, transfer::JPEG_2000_LOSSLESS).unwrap(),
        expected
    );
    assert_eq!(decode_frame_sniffed(&data, 3, 1).unwrap(), expected);
}
