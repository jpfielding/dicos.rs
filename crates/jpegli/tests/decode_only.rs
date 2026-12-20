//! Recover abbreviated cjpeg streams without invoking the encoder.
#[test]
fn abbreviated_sv1() {
    let jpeg = include_bytes!("fixtures/interop/g16_psv1.jpg");
    let (tables, image) = jpegli::split_jpeg_tables(jpeg).unwrap();
    let mut decoder = jpegli::HuffmanTables::default();
    decoder.install(&tables).unwrap();
    let joined = decoder.join_image(&image, 16, 16).unwrap();
    let pixels = jpegli::decode_sv1(&joined, 16, 16).unwrap().0;
    let expected = include_bytes!("fixtures/interop/g16.pgm")
        .strip_prefix(b"P5\n16 16\n65535\n")
        .unwrap();
    assert!(pixels
        .into_iter()
        .flat_map(u16::to_be_bytes)
        .eq(expected.iter().copied()));
}
