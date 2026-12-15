use dicos::{
    parse_dataset, tag, transfer::*, write_dataset, Dataset, GrayImage, ModalityTransform,
    PresentationTransform, Rescale, SupplementalPalette, VoiTransform, Vr,
};

fn table() -> SupplementalPalette {
    SupplementalPalette {
        first: -1,
        entries: vec![[1, 2, 3], [65535, 0, 12000]],
    }
}

fn signed(uid: &str) -> Dataset {
    let frame = GrayImage::from_data(5, 1, vec![-2048, -2, -1, 0, 2047]).unwrap();
    let mut ds = Dataset::new();
    ds.set_signed_gray_frames(&[frame.clone(), frame], 12, uid)
        .unwrap();
    ds
}

fn roundtrip(ds: &Dataset, uid: &str) -> Dataset {
    let mut bytes = vec![];
    write_dataset(&mut bytes, ds, uid).unwrap();
    parse_dataset(&bytes[..], uid).unwrap()
}

#[test]
fn threshold_precedes_modality_window_and_polarity() {
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        IMPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        ENCAPSULATED_UNCOMPRESSED,
        DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "rle")]
        RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        JPEG_LOSSLESS,
        #[cfg(feature = "jpegls")]
        JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_LOSSLESS,
    ] {
        let mut ds = signed(
            if matches!(uid, IMPLICIT_VR_LITTLE_ENDIAN | EXPLICIT_VR_BIG_ENDIAN) {
                EXPLICIT_VR_LITTLE_ENDIAN
            } else {
                uid
            },
        );
        ds.set_modality_transform(&ModalityTransform::Rescale(Rescale {
            slope: 2.,
            intercept: 100.,
            units: Some("US".into()),
        }))
        .unwrap();
        ds.set_presentation_transform(Some(&PresentationTransform::Inverse))
            .unwrap();
        ds.set_supplemental_palette(&table()).unwrap();
        let ds = roundtrip(&ds, uid);
        assert_eq!(ds.supplemental_palette().unwrap(), table());
        assert_eq!(
            ds.get(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR).unwrap().vr,
            Vr::SS
        );
        assert_eq!(
            ds.gray_frame(0).unwrap().data(),
            [-2048i16, -2, -1, 0, 2047].map(|v| v as u16)
        );
        let rgb = ds
            .supplemental_rgb_frame(1, Some(&VoiTransform::window(95., 1.)))
            .unwrap();
        assert_eq!(
            rgb.data(),
            [
                [65535; 3],
                [0; 3],
                [1, 2, 3],
                [65535, 0, 12000],
                [65535, 0, 12000]
            ],
            "{uid}"
        );
    }
}

fn frame_type(key: dicos::Tag, mode: &str) -> Dataset {
    let mut item = Dataset::new();
    item.put_string(tag::PIXEL_PRESENTATION, Vr::CS, mode);
    let mut group = Dataset::new();
    group.put_sequence(key, vec![item]);
    group
}

#[test]
fn mixed_frames_use_selected_presentation() {
    for key in [
        tag::CT_IMAGE_FRAME_TYPE_SEQUENCE,
        tag::MR_IMAGE_FRAME_TYPE_SEQUENCE,
    ] {
        let mut ds = signed(EXPLICIT_VR_LITTLE_ENDIAN);
        ds.put_sequence(
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![frame_type(key, "COLOR"), frame_type(key, "MONOCHROME")],
        );
        ds.set_supplemental_palette(&table()).unwrap();
        let ds = roundtrip(&ds, IMPLICIT_VR_LITTLE_ENDIAN);
        assert_eq!(ds.get_string(tag::PIXEL_PRESENTATION), Some("MIXED"));
        assert_eq!(
            ds.supplemental_rgb_frame(0, None).unwrap().data()[2],
            [1, 2, 3]
        );
        let gray = ds.presentation_frame(1, None).unwrap();
        for (&v, &p) in gray
            .data()
            .iter()
            .zip(ds.supplemental_rgb_frame(1, None).unwrap().data())
        {
            assert_eq!(p, [(v * 65535.).round_ties_even() as u16; 3]);
        }
        assert!(ds.supplemental_rgb_frame(2, None).is_err());
    }
}

#[test]
fn unsigned_threshold_and_full_table() {
    let mut ds = Dataset::new();
    ds.set_gray_frames(
        &[GrayImage::from_data(3, 1, vec![0, 40000, 65535]).unwrap()],
        16,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let mut p = table();
    p.first = 40000;
    ds.set_supplemental_palette(&p).unwrap();
    assert_eq!(
        ds.supplemental_rgb_frame(0, None).unwrap().data(),
        [[0; 3], p.entries[0], p.entries[1]]
    );
    let mut ds = signed(EXPLICIT_VR_LITTLE_ENDIAN);
    p.first = -32768;
    p.entries = (0..=65535).map(|v| [v; 3]).collect();
    ds.set_supplemental_palette(&p).unwrap();
    let ds = roundtrip(&ds, EXPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(ds.supplemental_palette().unwrap(), p);
    assert_eq!(
        ds.supplemental_rgb_frame(0, None).unwrap().data()[2],
        [32767; 3]
    );
}

#[test]
fn inconsistent_or_lossy_inputs_are_rejected() {
    let mut ds = signed(EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_supplemental_palette(&table()).unwrap();
    let mut bad = table();
    bad.first = 32768;
    assert!(ds.set_supplemental_palette(&bad).is_err());
    assert_eq!(ds.supplemental_palette().unwrap(), table());
    ds.put_string(tag::PIXEL_PRESENTATION, Vr::CS, "MIXED");
    assert!(ds.supplemental_rgb_frame(0, None).is_err());
    ds.put_sequence(
        tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![frame_type(tag::CT_IMAGE_FRAME_TYPE_SEQUENCE, "COLOR")],
    );
    ds.set_supplemental_palette(&table()).unwrap();
    ds.get_mut(tag::GREEN_PALETTE_COLOR_LUT_DESCRIPTOR)
        .unwrap()
        .vr = Vr::US;
    assert!(ds.supplemental_rgb_frame(0, None).is_err());
    ds.put_string(tag::LOSSY_IMAGE_COMPRESSION, Vr::CS, "01");
    assert!(ds.set_supplemental_palette(&table()).is_err());
}

#[test]
fn replacing_pixels_removes_the_table_and_top_level_color_selection() {
    let mut ds = signed(EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_supplemental_palette(&table()).unwrap();
    ds.set_gray_frames(&[GrayImage::new(2, 1, 1)], 8, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert!(!ds.contains(tag::PIXEL_PRESENTATION));
    assert!(!ds.contains(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR));
    assert!(!ds.contains(tag::RED_PALETTE_COLOR_LUT_DATA));
}

#[test]
fn supplemental_palette_rejects_prior_loss_even_without_a_flag() {
    for (key, vr, value) in [
        (tag::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::CS, "ISO_10918_1"),
        (tag::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::DS, "2.5"),
    ] {
        let mut ds = signed(EXPLICIT_VR_LITTLE_ENDIAN);
        ds.put_string(key, vr, value);
        let before = ds.clone();
        assert!(ds.set_supplemental_palette(&table()).is_err());
        assert_eq!(ds, before);
    }
}
