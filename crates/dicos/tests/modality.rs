use dicos::{
    tag, transfer::*, Dataset, Element, GrayImage, ModalityLut, ModalityTransform, Rescale, Value,
    Vr,
};

fn signed() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_signed_gray_frames(
        &[GrayImage::from_data(5, 1, vec![-2048, -1, 0, 1, 2047]).unwrap()],
        12,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds
}

fn rescale(slope: f64, intercept: f64) -> Rescale {
    Rescale {
        slope,
        intercept,
        units: Some("HU".into()),
    }
}

fn lut() -> ModalityLut {
    ModalityLut {
        first: -1,
        bits: 8,
        entries: vec![7, 130, 250],
        units: "US".into(),
        explanation: Some("Calibration".into()),
    }
}

#[test]
fn signed_table_endpoints_and_word_order() {
    let mut ds = signed();
    let transform = ModalityTransform::Lut(lut());
    ds.set_modality_transform(&transform).unwrap();
    let item = &ds.get_sequence(tag::MODALITY_LUT_SEQUENCE).unwrap()[0];
    assert_eq!(item.get(tag::LUT_DESCRIPTOR).unwrap().vr, Vr::SS);
    assert_eq!(
        item.get(tag::LUT_DATA).unwrap().value,
        Value::Bytes(vec![7, 130, 250, 0])
    );
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        IMPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut data = vec![];
        dicos::write_dataset(&mut data, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(data.as_slice(), uid).unwrap();
        assert_eq!(parsed.modality_transform(0).unwrap(), transform);
        assert_eq!(
            parsed.modality_frame(0).unwrap().data(),
            [7., 7., 130., 250., 250.]
        );
        assert_eq!(parsed.gray_frame(0).unwrap().data()[1], u16::MAX);
    }
}

#[test]
fn full_table_uses_zero_count_and_unsigned_output() {
    let mut ds = signed();
    let table = ModalityLut {
        first: -32768,
        bits: 16,
        entries: (0..=u16::MAX).collect(),
        ..lut()
    };
    ds.set_modality_transform(&ModalityTransform::Lut(table))
        .unwrap();
    let mut data = Vec::new();
    dicos::write_implicit_vr(&mut data, &ds).unwrap();
    let parsed = dicos::parse(data.as_slice()).unwrap();
    let item = &parsed.get_sequence(tag::MODALITY_LUT_SEQUENCE).unwrap()[0];
    assert_eq!(
        item.get(tag::LUT_DESCRIPTOR).unwrap().value,
        Value::U16s(vec![0, 32768, 16])
    );
    assert_eq!(
        parsed.modality_frame(0).unwrap().data(),
        [30720., 32767., 32768., 32769., 34815.]
    );
}

#[test]
fn switching_transforms_does_not_mutate_pixels_or_windowing() {
    let mut ds = signed();
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    ds.put_string(tag::WINDOW_CENTER, Vr::DS, "10");
    let original = ds.clone();
    ds.set_modality_transform(&ModalityTransform::Lut(lut()))
        .unwrap();
    ds.set_modality_transform(&ModalityTransform::Rescale(rescale(-0.5, 10.)))
        .unwrap();
    assert!(!ds.contains(tag::MODALITY_LUT_SEQUENCE));
    assert_eq!(
        ds.modality_frame(0).unwrap().data(),
        [1034., 10.5, 10., 9.5, -1013.5]
    );
    ds.set_modality_transform(&ModalityTransform::Identity)
        .unwrap();
    assert_eq!(
        ds.modality_frame(0).unwrap().data(),
        [-2048., -1., 0., 1., 2047.]
    );
    assert!(ds == original);
}

#[test]
fn shared_rescale_moves_to_frames_with_other_fields_intact() {
    let mut ds = Dataset::new();
    ds.set_signed_gray32_frames(
        &[
            GrayImage::new(1, 1, -123456),
            GrayImage::new(1, 1, i32::MIN),
        ],
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let a = rescale(0.5, -20.);
    let b = rescale(2., 1.);
    ds.set_frame_rescales(&[a.clone(), a.clone()]).unwrap();
    let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
    let key = tag::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
    let mut common = ds.get_sequence(shared).unwrap()[0].clone();
    let mut item = common.get_sequence(key).unwrap()[0].clone();
    item.put_string(tag::LUT_EXPLANATION, Vr::LO, "Retained");
    common.put_sequence(key, vec![item]);
    ds.put_sequence(shared, vec![common]);
    ds.set_frame_rescales(&[a.clone(), b.clone()]).unwrap();
    assert!(!ds.get_sequence(shared).unwrap()[0].contains(key));
    let mut bytes = vec![];
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    for (i, scale) in [a, b].into_iter().enumerate() {
        let item = &parsed.functional_group(i, key).unwrap().unwrap()[0];
        assert_eq!(item.get_string(tag::LUT_EXPLANATION), Some("Retained"));
        assert_eq!(
            parsed.modality_transform(i).unwrap(),
            ModalityTransform::Rescale(scale)
        );
    }
    assert_eq!(parsed.modality_frame(0).unwrap().data(), [-61748.]);
    assert_eq!(parsed.modality_frame(1).unwrap().data(), [-4294967295.]);
    assert!(parsed.modality_frame(2).is_err());
    let old = ds.clone();
    assert!(ds
        .set_frame_rescales(&[rescale(2., 4.), rescale(3., f64::NAN)])
        .is_err());
    assert!(ds
        .set_modality_transform(&ModalityTransform::Lut(lut()))
        .is_err());
    assert!(ds == old);
}

#[test]
fn unsigned_wide_input_and_invalid_writes() {
    let mut ds = Dataset::new();
    ds.set_gray32_frames(&[GrayImage::new(1, 1, u32::MAX)], EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut table = lut();
    let original = ds.clone();
    assert!(ds
        .set_modality_transform(&ModalityTransform::Lut(table.clone()))
        .is_err());
    table.first = 65535;
    table.entries = vec![256];
    assert!(ds
        .set_modality_transform(&ModalityTransform::Lut(table.clone()))
        .is_err());
    assert!(ds == original);
    assert_eq!(ds.modality_frame(0).unwrap().data(), [4294967295.]);
    table.entries = vec![11];
    ds.set_modality_transform(&ModalityTransform::Lut(table))
        .unwrap();
    assert_eq!(ds.modality_frame(0).unwrap().data(), [11.]);
}

#[test]
fn malformed_or_conflicting_encodings_are_errors() {
    let mut ds = signed();
    ds.set_modality_transform(&ModalityTransform::Lut(lut()))
        .unwrap();
    let mut item = ds.get_sequence(tag::MODALITY_LUT_SEQUENCE).unwrap()[0].clone();
    for b in [vec![1, 0], vec![1, 0, 2, 0, 3, 1]] {
        item.insert(Element::new(tag::LUT_DATA, Vr::OW, Value::Bytes(b)));
        ds.put_sequence(tag::MODALITY_LUT_SEQUENCE, vec![item.clone()]);
        assert!(ds.modality_frame(0).is_err());
    }
    item.insert(Element::new(
        tag::LUT_DATA,
        Vr::OW,
        Value::Bytes(vec![1, 0, 2, 0, 3, 0]),
    ));
    ds.put_sequence(tag::MODALITY_LUT_SEQUENCE, vec![item]);
    assert_eq!(ds.modality_frame(0).unwrap().data(), [1., 1., 2., 3., 3.]);
    ds.put_string(tag::RESCALE_SLOPE, Vr::DS, "2");
    assert!(ds.modality_frame(0).is_err());
    ds.remove(tag::MODALITY_LUT_SEQUENCE);
    assert!(ds.modality_frame(0).is_err());
    for s in ["1e999", "NaN", r"2\4"] {
        ds.put_string(tag::RESCALE_INTERCEPT, Vr::DS, s);
        assert!(ds.modality_frame(0).is_err());
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn forty_bit_allocations_preserve_signed_values() {
    let mut opts = dicos::Jpeg2kOptions::default();
    opts.precision = 38;
    opts.signed = true;
    opts.num_decomp_levels = 0;
    let mut ds = Dataset::new();
    let n = -(1_i64 << 35);
    ds.set_jpeg2k_gray64_frames(&[GrayImage::new(2, 2, n as u64)], &opts)
        .unwrap();
    ds.set_modality_transform(&ModalityTransform::Rescale(rescale(0.5, 1.)))
        .unwrap();
    assert_eq!(ds.modality_frame(0).unwrap().data(), [-17179869183.; 4]);
}

#[test]
fn packed_us_words_preserve_the_low_byte_first_and_ignore_odd_padding() {
    let mut ds = signed();
    ds.set_modality_transform(&ModalityTransform::Lut(lut()))
        .unwrap();
    let mut item = ds.get_sequence(tag::MODALITY_LUT_SEQUENCE).unwrap()[0].clone();
    item.insert(Element::new(
        tag::LUT_DATA,
        Vr::US,
        Value::U16s(vec![0x8207, 0x00fa]),
    ));
    ds.put_sequence(tag::MODALITY_LUT_SEQUENCE, vec![item]);
    assert_eq!(
        ds.modality_transform(0).unwrap(),
        ModalityTransform::Lut(lut())
    );
}
