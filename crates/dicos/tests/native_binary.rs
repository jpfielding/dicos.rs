use dicos::{
    deflate, parse_dataset, parse_dicos, tag, transfer::*, write_dataset, write_dicos,
    BinaryColorLayout::*, Dataset, DicosStorage, RgbImage,
};

fn frames() -> [RgbImage; 2] {
    [vec![[1, 0, 0], [1, 1, 0]], vec![[0, 1, 1], [1, 0, 1]]]
        .map(|data| RgbImage::from_data(2, 1, data).unwrap())
}

fn shared_chroma() -> [RgbImage; 2] {
    [vec![[1, 0, 1], [0, 0, 1]], vec![[0, 1, 0], [1, 1, 0]]]
        .map(|data| RgbImage::from_data(2, 1, data).unwrap())
}

#[test]
fn native_rgb_shares_bytes_across_frames() {
    let frames = frames();
    let mut ds = Dataset::new();
    ds.set_binary_color_frames(&frames, Rgb, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    for uid in [
        IMPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = Vec::new();
        write_dataset(&mut bytes, &ds, uid).unwrap();
        // Six low-bit-first samples per frame, with no inter-frame padding.
        assert!(bytes.ends_with(&[0x99, 0x0b]), "{uid}");
        let parsed = parse_dataset(bytes.as_slice(), uid).unwrap();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(&parsed.rgb_frame(index).unwrap(), frame, "{uid}");
        }
    }
}

#[test]
fn packed_ybr_422_counts_shared_chroma_once() {
    let frames = shared_chroma();
    let mut ds = Dataset::new();
    ds.set_binary_color_frames(&frames, YbrFull422, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut bytes = Vec::new();
    write_dataset(&mut bytes, &ds, EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
    assert!(bytes.ends_with(&[0x69, 0]));
    let parsed = parse_dataset(bytes.as_slice(), EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
    for (index, frame) in frames.iter().enumerate() {
        assert_eq!(&parsed.ybr_frame(index).unwrap(), frame);
    }
}

#[test]
fn packed_color_layouts_and_item_boundaries() {
    let shared = shared_chroma();
    let rgb = frames();
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
    ] {
        for (layout, photo, planar, packed) in [
            (Rgb, "RGB", 0, [0x19, 0x2e]),
            (PlanarRgb, "RGB", 1, [0x0b, 0x36]),
            (YbrFull, "YBR_FULL", 0, [0x19, 0x2e]),
            (PlanarYbrFull, "YBR_FULL", 1, [0x0b, 0x36]),
            (YbrFull422, "YBR_FULL_422", 0, [0x09, 0x06]),
        ] {
            let frames = if layout == YbrFull422 { &shared } else { &rgb };
            let mut ds = Dataset::new();
            ds.set_dicos_identity(DicosStorage::Ct, "2.25.12", "2.25.13")
                .unwrap();
            ds.set_binary_color_frames(frames, layout, uid).unwrap();
            let mut bytes = Vec::new();
            write_dicos(&mut bytes, &ds).unwrap();
            let parsed = parse_dicos(bytes.as_slice()).unwrap();
            assert_eq!(parsed.bits_allocated(), Some(1));
            assert_eq!(parsed.get_u16(tag::PLANAR_CONFIGURATION), Some(planar));
            assert_eq!(
                parsed.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some(photo)
            );
            for (index, frame) in frames.iter().enumerate() {
                if let Some(item) = parsed.pixel_data().unwrap().encapsulated_frame(index) {
                    if uid == DEFLATED_IMAGE_FRAME {
                        assert_eq!(deflate::decode_frame(item, 1).unwrap(), [packed[index]]);
                    } else {
                        assert_eq!(item, [packed[index]]);
                    }
                }
                let decoded = if photo == "RGB" {
                    parsed.rgb_frame(index)
                } else {
                    parsed.ybr_frame(index)
                };
                assert_eq!(&decoded.unwrap(), frame, "{uid} {layout:?}");
            }
        }
    }
}

#[test]
fn invalid_binary_color_does_not_replace_pixels() {
    let mut ds = Dataset::new();
    let uid = ENCAPSULATED_UNCOMPRESSED;
    ds.set_rgb_frames(&frames(), 1, uid).unwrap();
    let before = ds.clone();
    assert_eq!(ds.bits_allocated(), Some(8));
    assert!(ds
        .set_binary_color_frames(&frames(), YbrFull422, uid)
        .is_err());
    assert!(ds
        .set_binary_color_frames(&[RgbImage::new(1, 1, [0; 3])], YbrFull422, uid)
        .is_err());
    assert!(ds
        .set_binary_color_frames(&[RgbImage::new(2, 1, [0, 2, 0])], PlanarRgb, uid)
        .is_err());
    assert!(ds
        .set_binary_color_frames(&frames(), Rgb, JPEG_BASELINE)
        .is_err());
    assert_eq!(ds, before);
}
