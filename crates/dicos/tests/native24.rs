use dicos::{
    parse, parse_dataset, tag, transfer::*, write, write_dataset, Dataset, GrayImage, RgbImage32,
    Vr,
};

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    write(&mut bytes, ds).unwrap();
    parse(bytes.as_slice()).unwrap()
}

#[test]
fn packed_ow_crosses_frame_boundaries() {
    let frames = [0x030201, 0x060504, 0x090807].map(|v| GrayImage::new(1, 1, v));
    let mut ds = Dataset::new();
    for count in 1..=3 {
        ds.set_gray24_frames(&frames[..count], 24, EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        for uid in [
            IMPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_BIG_ENDIAN,
        ] {
            let mut bytes = Vec::new();
            write_dataset(&mut bytes, &ds, uid).unwrap();
            let mut expected: Vec<u8> = (1..=3 * count as u8).collect();
            if expected.len() % 2 != 0 {
                expected.push(0);
            }
            if uid == EXPLICIT_VR_BIG_ENDIAN {
                for pair in expected.chunks_exact_mut(2) {
                    pair.reverse();
                }
            }
            assert!(bytes.ends_with(&expected), "{uid} {count}");
            let decoded = parse_dataset(bytes.as_slice(), uid).unwrap();
            for (i, frame) in frames[..count].iter().enumerate() {
                assert_eq!(&decoded.gray32_frame(i).unwrap(), frame);
            }
        }
    }
}

#[test]
fn wide_multiframe_storage() {
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "jpeg-xl")]
        JPEG_XL_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_LOSSLESS,
        #[cfg(feature = "htj2k")]
        HTJ2K_LOSSLESS,
    ] {
        for bits in [17, 20, 24] {
            let max = (1u32 << bits) - 1;
            let gray = [0, 1].map(|k| {
                GrayImage::from_data(
                    65,
                    43,
                    (0..65 * 43).map(|i| (i * 97331 + k) & max).collect(),
                )
                .unwrap()
            });
            let signed = [&gray[0], &gray[1]].map(|f| {
                GrayImage::from_data(
                    65,
                    43,
                    f.data()
                        .iter()
                        .map(|&v| v as i32 - (1 << (bits - 1)))
                        .collect(),
                )
                .unwrap()
            });
            let rgb = [&gray[0], &gray[1]].map(|f| {
                RgbImage32::from_data(
                    65,
                    43,
                    f.data().iter().map(|&v| [v, max - v, v / 2]).collect(),
                )
                .unwrap()
            });
            let mut ds = Dataset::new();
            ds.set_gray24_frames(&gray, bits, uid).unwrap();
            let parsed = roundtrip(&ds);
            assert_eq!(parsed.bits_allocated(), Some(24));
            for (i, frame) in gray.iter().enumerate() {
                assert_eq!(&parsed.gray32_frame(i).unwrap(), frame, "{uid} {bits}");
            }
            ds.set_signed_gray24_frames(&signed, bits, uid).unwrap();
            let parsed = roundtrip(&ds);
            for (i, frame) in signed.iter().enumerate() {
                assert!(
                    parsed
                        .gray32_frame(i)
                        .unwrap()
                        .data()
                        .iter()
                        .map(|&v| v as i32)
                        .eq(frame.data().iter().copied()),
                    "{uid} {bits}"
                );
            }
            ds.set_rgb24_frames(&rgb, bits, uid).unwrap();
            let parsed = roundtrip(&ds);
            for (i, frame) in rgb.iter().enumerate() {
                assert_eq!(&parsed.rgb32_frame(i).unwrap(), frame, "{uid} {bits}");
            }
        }
    }
}

#[test]
fn planar_rgb_and_invalid_values() {
    let mut ds = Dataset::new();
    let uid = EXPLICIT_VR_LITTLE_ENDIAN;
    let image = RgbImage32::from_data(2, 1, vec![[1, 2, 3], [4, 5, 6]]).unwrap();
    ds.set_rgb24_frames(&[image], 24, uid).unwrap();
    ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
    assert_eq!(
        roundtrip(&ds).rgb32_frame(0).unwrap().data(),
        [[1, 3, 5], [2, 4, 6]]
    );
    let before = ds.clone();
    assert!(ds
        .set_gray24_frames(&[GrayImage::new(1, 1, 1 << 24)], 24, uid)
        .is_err());
    assert!(ds
        .set_signed_gray24_frames(&[GrayImage::new(1, 1, -65537)], 17, uid)
        .is_err());
    assert!(ds
        .set_rgb24_frames(&[RgbImage32::new(1, 1, [0, 1, 1 << 20])], 20, uid)
        .is_err());
    assert!(ds
        .set_gray24_frames(&[GrayImage::new(1, 1, 1)], 24, RLE_LOSSLESS)
        .is_err());
    assert_eq!(ds, before);
    ds.put_u16(tag::COLUMNS, Vr::US, 3);
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    assert!(parse(bytes.as_slice()).is_err());
}

#[test]
fn packed_expansion_is_bounded_and_writer_rejects_lost_bits() {
    use dicos::{DicosError, Element, PixelData, Value};
    let mut ds = Dataset::new();
    ds.set_gray24_frames(
        &[GrayImage::new(128, 1, 0xabcdef)],
        24,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    // 384 encoded bytes expand to 512 bytes of words plus the frame descriptor.
    assert!(
        matches!(dicos::parse_with_limit(bytes.as_slice(), 400),Err(DicosError::LengthExceedsLimit {length, ..}) if length >= 512)
    );
    for words in [vec![123], vec![0, 256]] {
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OW,
            Value::PixelData(PixelData::native_single(words)),
        ));
        assert!(write(&mut Vec::new(), &ds).is_err());
    }
}
