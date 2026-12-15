use dicos::{parse_dicos, tag, transfer, write_dicos, Dataset, DicosStorage, GrayImage, Vr};

const NATIVE: &str = transfer::EXPLICIT_VR_LITTLE_ENDIAN;

fn image(uid: &str, bits: u16) -> Dataset {
    let mut ds = Dataset::new();
    let frame = GrayImage::from_data(5, 3, (0..15).map(|i| i % 2).collect()).unwrap();
    ds.set_gray_frames(&[frame], bits, uid).unwrap();
    ds
}

#[test]
fn icons_have_independent_layouts_and_no_file_meta() {
    for syntax in [
        NATIVE,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        let mut ds = image(syntax, 12);
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.1", "2.25.2")
            .unwrap();
        assert!(ds.icon_image().unwrap().is_none());
        for (uid, bits) in [(NATIVE, 1), (NATIVE, 8), (syntax, 8)] {
            let icon = image(uid, bits);
            let expected = icon.gray_frame(0).unwrap();
            ds.set_icon_image(icon).unwrap();
            let mut file = Vec::new();
            write_dicos(&mut file, &ds).unwrap();
            let parsed = parse_dicos(file.as_slice()).unwrap();
            for source in [&ds, &parsed] {
                let item = source.icon_image().unwrap().unwrap();
                assert!(!item.tags().any(|key| key.group == 2));
                assert_eq!(item.transfer_syntax().uid(), uid);
                assert_eq!(item.gray_frame(0).unwrap(), expected);
                assert_eq!(source.bits_allocated(), Some(16));
            }
        }
    }
}

#[test]
fn reject_invalid_layouts_and_codec_changes() {
    let mut ds = image(transfer::DEFLATED_IMAGE_FRAME, 8);
    ds.set_icon_image(image(transfer::DEFLATED_IMAGE_FRAME, 8))
        .unwrap();
    let before = ds.clone();
    let mut aspect = image(NATIVE, 8);
    aspect.put_string(tag::PIXEL_ASPECT_RATIO, Vr::IS, "1\\1");
    let mut signed = image(NATIVE, 8);
    signed.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    let mut rgb = image(NATIVE, 8);
    rgb.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
    for invalid in [
        image(NATIVE, 12),
        image(transfer::ENCAPSULATED_UNCOMPRESSED, 8),
        aspect,
        signed,
        rgb,
    ] {
        assert!(ds.set_icon_image(invalid).is_err());
        assert_eq!(ds, before);
    }
    ds.set_gray_frames(&[GrayImage::new(2, 2, 0)], 8, NATIVE)
        .unwrap();
    assert!(ds.icon_image().is_err());
    let mut file = vec![];
    assert!(dicos::write(&mut file, &ds).is_err());
    assert!(file.is_empty());
    ds.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![]);
    assert!(ds.icon_image().is_err());
}

#[test]
fn native_icons_in_raw_datasets() {
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        for bits in [1, 8] {
            let mut ds = image(NATIVE, 12);
            let icon = image(NATIVE, bits);
            let expected = icon.gray_frame(0).unwrap();
            ds.set_icon_image(icon).unwrap();
            let mut raw = vec![];
            dicos::write_dataset(&mut raw, &ds, uid).unwrap();
            let parsed = dicos::parse_dataset(raw.as_slice(), uid).unwrap();
            assert_eq!(
                parsed.icon_image().unwrap().unwrap().gray_frame(0).unwrap(),
                expected
            );
        }
    }
}
