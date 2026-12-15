use dicos::{
    codec_registry::{decode_typed_frame, encode_typed_frames, Frame},
    img::Image,
    transfer, Dataset,
};

#[test]
fn dispatch_by_sample_type_and_metadata() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        macro_rules! roundtrip {
            ($kind:ident, $bits:expr, $a:expr, $b:expr) => {{
                let input = [Image::new(3, 1, $a), Image::new(3, 1, $b)];
                encode_typed_frames(&mut ds, &input, $bits, uid).unwrap();
                let parsed;
                let dataset = if matches!(
                    uid,
                    transfer::IMPLICIT_VR_LITTLE_ENDIAN | transfer::EXPLICIT_VR_BIG_ENDIAN
                ) {
                    let mut file = Vec::new();
                    dicos::write_dataset(&mut file, &ds, uid).unwrap();
                    parsed = dicos::parse_dataset(file.as_slice(), uid).unwrap();
                    &parsed
                } else {
                    &ds
                };
                for (i, image) in input.into_iter().enumerate() {
                    assert_eq!(
                        decode_typed_frame(dataset, i).unwrap(),
                        Frame::$kind(image),
                        "{uid}"
                    );
                }
                assert!(decode_typed_frame(&ds, 2).is_err());
            }};
        }
        roundtrip!(Gray, 1, 0u16, 1);
        roundtrip!(Gray, 8, 5u16, 255);
        roundtrip!(SignedGray, 12, -2048i16, 2047);
        roundtrip!(Gray32, 32, u32::MAX, 1234);
        roundtrip!(SignedGray32, 32, i32::MIN, -1);
        roundtrip!(Rgb, 8, [10u16, 20, 30], [250, 0, 33]);
        roundtrip!(Rgb32, 32, [u32::MAX, 0, 42], [1, 2, 3]);
        if uid != transfer::RLE_LOSSLESS {
            roundtrip!(Rgb, 1, [1u16, 0, 1], [0, 1, 0]);
            roundtrip!(Gray64, 64, 0u64, u64::MAX);
            roundtrip!(SignedGray64, 64, i64::MIN, i64::MAX);
            roundtrip!(Rgb64, 48, [1u64 << 47, 10, 0], [0, 2, 1]);
        }
    }
}

#[test]
fn reject_bad_layout() {
    let mut ds = Dataset::new();
    assert!(decode_typed_frame(&ds, 0).is_err());
    assert!(encode_typed_frames(
        &mut ds,
        &[Image::new(1, 1, 0u16)],
        17,
        transfer::DEFLATED_IMAGE_FRAME
    )
    .is_err());
}

#[cfg(all(feature = "color-jpeg", feature = "jpeg-extended"))]
#[test]
fn typed_dct_keeps_the_requested_process() {
    for (uid, bits) in [
        (transfer::JPEG_BASELINE, 8),
        (transfer::JPEG_EXTENDED, 12),
        (transfer::JPEG_FULL_PROGRESSION, 8),
    ] {
        let mut ds = Dataset::new();
        encode_typed_frames(&mut ds, &[Image::new(16, 16, 50u16)], bits, uid).unwrap();
        assert_eq!(ds.transfer_syntax().uid(), uid);
        assert!(matches!(decode_typed_frame(&ds, 0), Ok(Frame::Gray(_))));
        if uid != transfer::JPEG_EXTENDED {
            encode_typed_frames(&mut ds, &[Image::new(16, 16, [4u16, 18, 90])], bits, uid).unwrap();
            assert_eq!(ds.transfer_syntax().uid(), uid);
            assert!(matches!(decode_typed_frame(&ds, 0), Ok(Frame::Rgb(_))));
        }
    }
}
