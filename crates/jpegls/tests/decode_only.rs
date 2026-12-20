use jpegls::decode_image;

#[test]
fn baseline_scan() {
    let mut data = [
        255, 216, 255, 247, 0, 11, 8, 0, 1, 0, 2, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 0, 0,
        90, 255, 217,
    ];
    assert_eq!(decode_image(&data).unwrap().samples, [1, 2]);
    // SOF57 permits baseline scan coding but requires Part 2 support.
    data[3] = 0xf9;
    #[cfg(feature = "part2")]
    assert_eq!(decode_image(&data).unwrap().samples, [1, 2]);
    #[cfg(not(feature = "part2"))]
    assert!(matches!(
        decode_image(&data),
        Err(jpegls::CodecError::Unsupported(_))
    ));
}
