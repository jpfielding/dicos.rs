use dicos::{codec_registry::decode_frame, transfer};

#[test]
fn lossless_pixels() {
    // One 16-bit SOF3 row with predictor 1, initialized to 32768.
    let mut frame = vec![0xff, 0xd8, 0xff, 0xc3, 0, 11, 16, 0, 1, 0, 4, 1, 1, 0x11, 0];
    // DC table 0 has a single one-bit code (0) for category 1.
    frame.extend([0xff, 0xc4, 0, 20, 0, 1]);
    frame.extend([0; 15]);
    frame.push(1);
    frame.extend([0xff, 0xda, 0, 8, 1, 1, 0, 1, 0, 0]);
    // Each code is followed by the sign bit for +1, +1, -1, +1.
    frame.extend([0b0101_0001, 0xff, 0xd9]);
    for uid in [transfer::JPEG_LOSSLESS, transfer::JPEG_LOSSLESS_FIRST_ORDER] {
        let pixels = decode_frame(&frame, 4, 1, uid).unwrap();
        assert_eq!(pixels, [32769, 32770, 32769, 32770]);
    }
}
