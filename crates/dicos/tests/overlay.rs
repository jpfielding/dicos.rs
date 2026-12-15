use dicos::{tag, transfer, Dataset, Element, GrayImage, OverlayKind::*, Tag, Value, Vr};

fn image() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_gray_frames(
        &vec![GrayImage::new(7, 4, 315); 4],
        12,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds
}

#[test]
fn shared_and_partial_overlays() {
    let mut ds = image();
    let shared = GrayImage::new(1, 1, true);
    ds.set_overlay(0x6000, Graphics, [1, 1], None, &[shared])
        .unwrap();
    let masks = [0, 1, 2]
        .map(|k| GrayImage::from_data(3, 3, (0..9).map(|i| i == k || i == 8).collect()).unwrap());
    ds.set_overlay(0x601e, RegionOfInterest, [-4, 0], Some(1), &masks)
        .unwrap();
    let key = Tag::new(0x601e, 0x3000);
    assert_eq!(key.name(), "OverlayData");
    assert_eq!(ds.get(key).unwrap().value, Value::Bytes(vec![1, 5, 18, 4]));
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        assert_eq!(
            parsed.overlay_groups().collect::<Vec<_>>(),
            [0x6000, 0x601e]
        );
        let plane = parsed.overlay(0x601e).unwrap();
        assert_eq!(plane.kind, RegionOfInterest);
        assert_eq!(plane.origin, [-4, 0]);
        assert_eq!(plane.first_frame(), Some(1));
        assert_eq!(plane.frame_count(), 3);
        assert!(plane.frame(0).is_none());
        assert!(plane.frame(4).is_none());
        for (i, expected) in masks.iter().enumerate() {
            assert!(plane
                .frame(i + 1)
                .unwrap()
                .eq(expected.data().iter().copied()));
        }
        let shared = parsed.overlay(0x6000).unwrap();
        assert_eq!(shared.first_frame(), None);
        assert!(shared.frame(3).unwrap().eq([true]));
        assert!(shared.frame(4).is_none());
        assert_eq!(parsed.gray_frame(1).unwrap(), ds.gray_frame(1).unwrap());
    }
}

#[test]
fn byte_overlay_and_default_frame_origin() {
    let mut ds = image();
    ds.set_overlay(
        0x6000,
        Graphics,
        [1, 1],
        Some(0),
        &[GrayImage::new(9, 1, true)],
    )
    .unwrap();
    ds.remove(tag::IMAGE_FRAME_ORIGIN);
    ds.get_mut(tag::OVERLAY_DATA).unwrap().vr = Vr::OB;
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        let plane = parsed.overlay(0x6000).unwrap();
        assert!(plane.frame(0).unwrap().eq([true; 9]));
        assert!(plane.frame(1).is_none());
    }
}

#[test]
fn invalid_overlay_is_rejected() {
    let mut ds = image();
    let masks = vec![GrayImage::new(2, 2, false); 2];
    for (group, first) in [
        (0x6001, None),
        (0x6020, Some(0)),
        (0x6000, None),
        (0x6000, Some(3)),
        (0x6000, Some(usize::MAX)),
    ] {
        assert!(ds
            .set_overlay(group, Graphics, [1, 1], first, &masks)
            .is_err());
        assert_eq!(ds, image());
    }
    ds.set_overlay(0x6000, Graphics, [1, 1], Some(0), &masks)
        .unwrap();
    for invalid in [
        Element::new(tag::OVERLAY_ORIGIN, Vr::SS, Value::I16(-1)),
        Element::new(tag::OVERLAY_DATA, Vr::OW, Value::Bytes(vec![0])),
        Element::new(tag::OVERLAY_BIT_POSITION, Vr::US, Value::U16(7)),
        Element::new(tag::IMAGE_FRAME_ORIGIN, Vr::US, Value::U16(0)),
        Element::new(
            tag::NUMBER_OF_FRAMES_IN_OVERLAY,
            Vr::IS,
            Value::Str("5".into()),
        ),
    ] {
        let mut bad = ds.clone();
        bad.insert(invalid);
        assert!(bad.overlay(0x6000).is_err());
    }
}

#[test]
fn signed_long_arrays_keep_wire_order() {
    let key = Tag::new(0x7777, 0x1010);
    let mut ds = Dataset::new();
    ds.insert(Element::new(
        key,
        Vr::SL,
        Value::I32s(vec![i32::MIN, -1, 0, i32::MAX]),
    ));
    let uid = transfer::EXPLICIT_VR_BIG_ENDIAN;
    let mut bytes = vec![];
    dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
    assert_eq!(&bytes[8..12], &i32::MIN.to_be_bytes());
    assert_eq!(
        dicos::parse_dataset(bytes.as_slice(), uid)
            .unwrap()
            .get(key),
        ds.get(key)
    );
}

#[test]
fn checked_compressed_image_keeps_the_mask_separate() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    let source = GrayImage::new(4, 3, 0xaaa);
    ds.set_gray_frames(
        std::slice::from_ref(&source),
        12,
        transfer::DEFLATED_IMAGE_FRAME,
    )
    .unwrap();
    ds.put_string(tag::ROI_MEAN, Vr::DS, "22");
    ds.put_string(tag::OVERLAY_LABEL, Vr::LO, "Sample");
    ds.set_overlay(
        0x6000,
        RegionOfInterest,
        [2, 3],
        None,
        &[GrayImage::new(2, 2, true)],
    )
    .unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.gray_frame(0).unwrap(), source);
    assert_eq!(parsed.get_string(tag::OVERLAY_LABEL), Some("Sample"));
    assert!(!parsed.contains(tag::ROI_MEAN));
    assert!(parsed
        .overlay(0x6000)
        .unwrap()
        .frame(0)
        .unwrap()
        .eq([true; 4]));
}

fn embedded(uid: &str, bits: u16, bit: u16) -> Dataset {
    let mut ds = Dataset::new();
    let frames = [0, 1].map(|k| {
        GrayImage::from_data(
            3,
            3,
            (0..9)
                .map(|i| 4u32 | (u32::from(i == k || i == 8) << bit))
                .collect(),
        )
        .unwrap()
    });
    if bits <= 16 {
        let narrow = frames.map(|f| {
            GrayImage::from_data(3, 3, f.data().iter().map(|&v| v as u16).collect()).unwrap()
        });
        ds.set_gray_frames(&narrow, bits, uid).unwrap();
    } else {
        ds.set_gray32_frames_with_precision(&frames, bits, uid)
            .unwrap();
    }
    ds.put_u16(tag::BITS_STORED, Vr::US, bits - 1);
    ds.put_u16(tag::HIGH_BIT, Vr::US, bits - 2);
    ds.set_overlay(
        0x6000,
        Graphics,
        [1, 1],
        Some(0),
        &vec![GrayImage::new(3, 3, false); 2],
    )
    .unwrap();
    ds.remove(tag::OVERLAY_DATA);
    ds.put_u16(tag::OVERLAY_BITS_ALLOCATED, Vr::US, bits);
    ds.put_u16(tag::OVERLAY_BIT_POSITION, Vr::US, bit);
    ds
}

#[test]
fn separate_embedded_masks_without_changing_pixels() {
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
    ] {
        for bits in [8, 16, 24, 32] {
            if bits == 24 && uid == transfer::RLE_LOSSLESS {
                continue;
            }
            let mut ds = embedded(uid, bits, bits - 1);
            let before = ds.clone();
            for _ in 0..2 {
                assert_eq!(ds.overlay_groups().collect::<Vec<_>>(), [0x6000]);
                for i in 0..2 {
                    assert!(ds
                        .overlay(0x6000)
                        .unwrap()
                        .frame(i)
                        .unwrap()
                        .eq((0..9).map(|j| j == i || j == 8)));
                    if bits <= 16 {
                        assert_eq!(ds.gray_frame(i).unwrap().data(), &[4; 9]);
                    } else {
                        assert_eq!(ds.gray32_frame(i).unwrap().data(), &[4; 9]);
                    }
                }
                ds.separate_overlay(0x6000).unwrap();
                assert_eq!(ds.pixel_data(), before.pixel_data());
                assert_eq!(
                    ds.get(tag::OVERLAY_DATA).unwrap().value,
                    Value::Bytes(vec![1, 5, 2, 0])
                );
                let mut file = vec![];
                dicos::write(&mut file, &ds).unwrap();
                let parsed = dicos::parse(file.as_slice()).unwrap();
                assert!(parsed.overlay(0x6000).unwrap().frame(1).unwrap().eq(ds
                    .overlay(0x6000)
                    .unwrap()
                    .frame(1)
                    .unwrap()));
            }
        }
    }
}

#[test]
fn embedded_overlay_below_shifted_signed_samples() {
    let mut ds = embedded(transfer::EXPLICIT_VR_LITTLE_ENDIAN, 16, 0);
    ds.put_u16(tag::HIGH_BIT, Vr::US, 15);
    ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    assert_eq!(ds.gray_frame(0).unwrap().data(), &[2; 9]);
    assert!(ds
        .overlay(0x6000)
        .unwrap()
        .frame(1)
        .unwrap()
        .eq((0..9).map(|i| i == 1 || i == 8)));
    for (key, value) in [
        (tag::OVERLAY_BIT_POSITION, 1),
        (tag::OVERLAY_BIT_POSITION, 16),
        (tag::OVERLAY_BITS_ALLOCATED, 8),
        (tag::OVERLAY_ROWS, 4),
        (tag::SAMPLES_PER_PIXEL, 3),
        (tag::IMAGE_FRAME_ORIGIN, 2),
    ] {
        let mut bad = ds.clone();
        bad.put_u16(key, Vr::US, value);
        let old = bad.clone();
        assert!(bad.separate_overlay(0x6000).is_err());
        assert_eq!(bad, old);
    }
}
