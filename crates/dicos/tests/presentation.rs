use dicos::{
    tag, transfer::*, Dataset, GrayImage, ModalityLut, ModalityTransform,
    PresentationTransform as P, Rescale, Value, VoiTransform, Vr,
};

fn signed() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_signed_gray_frames(
        &[GrayImage::from_data(4, 1, vec![-2048, -1, 0, 2047]).unwrap()],
        12,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds
}

fn lut(bits: u16, entries: Vec<u16>) -> P {
    P::Lut {
        bits,
        entries,
        explanation: Some("Output".into()),
    }
}

#[test]
fn full_range_polarity_and_override() {
    let mut ds = signed();
    let window = VoiTransform::window(0., 1.);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME1");
    for p in [None, Some(&P::Inverse), Some(&P::Identity), None] {
        ds.set_presentation_transform(p).unwrap();
        let image = ds.presentation_frame(0, Some(&window)).unwrap();
        if p == Some(&P::Identity) {
            assert_eq!(image.data(), [0., 0., 1., 1.]);
        } else {
            assert_eq!(image.data(), [1., 1., 0., 0.]);
        }
    }
    assert!(!ds.contains(tag::PRESENTATION_LUT_SHAPE));
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
    assert_eq!(
        ds.presentation_frame(0, None).unwrap().data(),
        [0., 2047. / 4095., 2048. / 4095., 1.]
    );
    ds.set_modality_transform(&ModalityTransform::Rescale(Rescale {
        slope: -2.,
        intercept: 42.,
        units: Some("US".into()),
    }))
    .unwrap();
    assert_eq!(
        ds.presentation_frame(0, None).unwrap().data(),
        [1., 2048. / 4095., 2047. / 4095., 0.]
    );
    ds.set_modality_transform(&ModalityTransform::Lut(ModalityLut {
        first: -1,
        bits: 8,
        entries: vec![17, 51],
        units: "US".into(),
        explanation: None,
    }))
    .unwrap();
    assert_eq!(
        ds.presentation_frame(0, None).unwrap().data(),
        [17. / 255., 17. / 255., 0.2, 0.2]
    );
}

#[test]
fn table_matches_pydicom_and_preserves_nan() {
    // pydicom 3.0.1 apply_presentation_lut on linspace(0,1,9).
    let transform = lut(12, vec![4095, 3000, 255, 17, 0]);
    let mut values: Vec<_> = (0..9).map(|x| f64::from(x) / 8.).collect();
    values.extend([-1., 2., f64::NAN]);
    transform.apply(&mut values).unwrap();
    let expected = [4095, 4095, 3000, 3000, 255, 255, 17, 17, 0, 4095, 0];
    assert_eq!(&values[..11], expected.map(|n| f64::from(n) / 4095.));
    assert!(values[11].is_nan());
}

#[test]
fn table_wire_precision_and_signed_images() {
    for bits in 8..=16 {
        let max = ((1u32 << bits) - 1) as u16;
        let table = lut(bits, vec![max, 7, 0]);
        let mut ds = signed();
        ds.set_presentation_transform(Some(&P::Inverse)).unwrap();
        ds.set_presentation_transform(Some(&table)).unwrap();
        assert!(!ds.contains(tag::PRESENTATION_LUT_SHAPE));
        for uid in [
            IMPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_BIG_ENDIAN,
        ] {
            let mut bytes = vec![];
            dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
            let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
            assert_eq!(parsed.presentation_transform().unwrap(), table);
            assert_eq!(
                parsed.presentation_frame(0, None).unwrap().data(),
                [1., 1., 7. / f64::from(max), 0.]
            );
        }
        ds.set_presentation_transform(Some(&P::Identity)).unwrap();
        assert!(!ds.contains(tag::PRESENTATION_LUT_SEQUENCE));
    }
}

#[test]
fn full_length_and_single_entry() {
    let mut ds = signed();
    let transform = lut(16, (0..=u16::MAX).collect());
    ds.set_presentation_transform(Some(&transform)).unwrap();
    let item = &ds.get_sequence(tag::PRESENTATION_LUT_SEQUENCE).unwrap()[0];
    assert_eq!(
        item.get(tag::LUT_DESCRIPTOR).unwrap().value,
        Value::U16s(vec![0, 0, 16])
    );
    assert_eq!(ds.presentation_transform().unwrap(), transform);
    ds.set_presentation_transform(Some(&lut(8, vec![51])))
        .unwrap();
    assert_eq!(ds.presentation_frame(0, None).unwrap().data(), [0.2; 4]);
}

#[test]
fn malformed_tables_and_shapes_do_not_silently_fall_back() {
    let mut ds = signed();
    for bad in [
        lut(7, vec![0]),
        lut(17, vec![1]),
        lut(10, vec![1024]),
        lut(8, vec![]),
    ] {
        let before = ds.clone();
        assert!(ds.set_presentation_transform(Some(&bad)).is_err());
        assert_eq!(ds, before);
        let mut values = [0., 1.];
        assert!(bad.apply(&mut values).is_err());
        assert_eq!(values, [0., 1.]);
    }
    ds.put_string(tag::PRESENTATION_LUT_SHAPE, Vr::CS, "LIN OD");
    assert!(ds.presentation_transform().is_err());
    ds.set_presentation_transform(Some(&lut(8, vec![0, 1])))
        .unwrap();
    ds.put_string(tag::PRESENTATION_LUT_SHAPE, Vr::CS, "IDENTITY");
    assert!(ds.presentation_transform().is_err());
    ds.remove(tag::PRESENTATION_LUT_SHAPE);
    let mut item = ds.get_sequence(tag::PRESENTATION_LUT_SEQUENCE).unwrap()[0].clone();
    ds.put_sequence(
        tag::PRESENTATION_LUT_SEQUENCE,
        vec![item.clone(), item.clone()],
    );
    assert!(ds.presentation_transform().is_err());
    item.get_mut(tag::LUT_DESCRIPTOR).unwrap().value = Value::U16s(vec![2, 1, 8]);
    ds.put_sequence(tag::PRESENTATION_LUT_SEQUENCE, vec![item]);
    assert!(ds.presentation_transform().is_err());
}

#[test]
fn floating_input_needs_explicit_range() {
    let mut ds = Dataset::new();
    ds.set_float_frames(&[GrayImage::from_data(2, 1, vec![0., f32::NAN]).unwrap()])
        .unwrap();
    assert!(ds.presentation_frame(0, None).is_err());
    ds.set_presentation_transform(Some(&P::Inverse)).unwrap();
    let image = ds
        .presentation_frame(0, Some(&VoiTransform::window(0.5, 1.)))
        .unwrap();
    assert_eq!(image.data()[0], 1.);
    assert!(image.data()[1].is_nan());
}
