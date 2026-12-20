use super::{dataset, transcode};
use dicos::{tag, transfer, GrayImage, PixelData, Value};

// Hand-built SOF3 with DC codes 0 (zero difference) and 10 (category 16).
fn check(width: u8, height: u8, predictor: u8, entropy: &[u8], flag: &str, expected: &[u16]) {
    let mut jpeg = vec![
        0xff, 0xd8, 0xff, 0xc3, 0, 11, 16, 0, height, 0, width, 1, 1, 0x11, 0, 0xff, 0xc4, 0, 21,
        0, 1, 1,
    ];
    jpeg.extend([0; 14]);
    jpeg.extend([0, 16, 0xff, 0xda, 0, 8, 1, 1, 0, predictor, 0, 0]);
    jpeg.extend_from_slice(entropy);
    jpeg.extend([0xff, 0xd9]);

    let (w, h) = (u32::from(width), u32::from(height));
    let mut ds = dataset();
    ds.set_gray_frames(&[GrayImage::new(w, h, 0)], 16, transfer::JPEG_LOSSLESS)
        .unwrap();
    ds.get_mut(tag::PIXEL_DATA).unwrap().value =
        Value::PixelData(PixelData::encapsulated(vec![jpeg.clone()], vec![]));
    let reference = transcode("dcmdjpeg", &[flag], &ds).gray_frame(0).unwrap();
    assert_eq!(reference.data(), expected);

    let mut options = jpegli::DecodeOptions::default();
    if let Ok(normal) = options.decode_image(&jpeg, w, h) {
        assert_ne!(normal.planes[0].samples, expected);
    }
    options.predictor_overflow = flag == "+w6";
    options.cornell = flag == "+wc";
    let decoded = options.decode_image(&jpeg, w, h).unwrap();
    assert_eq!(decoded.planes[0].samples, reference.data());
    assert_eq!(
        ds.jpeg_lossless_frame_with_options(0, &options)
            .unwrap()
            .planes[0]
            .samples,
        reference.data()
    );
    if predictor != 1 {
        ds.put_string(
            tag::TRANSFER_SYNTAX_UID,
            dicos::Vr::UI,
            transfer::JPEG_LOSSLESS_FIRST_ORDER,
        );
        assert!(ds.jpeg_lossless_frame_with_options(0, &options).is_err());
    }
}

#[test]
#[ignore = "requires dcmdjpeg with predictor overflow workaround"]
fn signed_predictor_arithmetic() {
    // 10 0 10 0 followed by two pad bits. The fourth predictor uses
    // the signed interpretation of the left sample (0x8000).
    for predictor in [6, 7] {
        check(2, 2, predictor, &[0x93], "+w6", &[0, 0, 32768, 49152]);
    }
    // For predictor 5 put 0x8000 above the last sample instead.
    check(2, 2, 5, &[0xa3], "+w6", &[0, 32768, 0, 49152]);
}

#[test]
#[ignore = "requires dcmdjpeg with Cornell workaround"]
fn cornell_extra_category_bits() {
    // Category 16 followed by an illicit 0x8000 amplitude, then fourteen
    // unchanged samples. Standard decoding reads the amplitude as more codes.
    check(15, 1, 1, &[0xa0, 0, 0, 0], "+wc", &[0; 15]);
    // Negative half-range uses 0x7fff, with an entropy stuffing byte.
    check(15, 1, 1, &[0x9f, 0xff, 0, 0xc0, 0], "+wc", &[0; 15]);
}

#[test]
#[ignore = "requires dcmdjpeg with Cornell workaround"]
fn cornell_overflow_code() {
    // A 17-bit unmatched code followed by 15 zero differences.
    check(16, 1, 1, &[0xff, 0, 0xff, 0, 0x80, 0], "+wc", &[0; 16]);
}
