use dicos::{
    tag, transfer::*, Dataset, GrayImage, ModalityLut, ModalityTransform, Rescale, VoiTransform,
    Vr, WindowFunction,
};

fn image() -> Dataset {
    let mut ds = Dataset::new();
    let frame = GrayImage::from_data(4, 1, vec![0, 1023, 1024, 4095]).unwrap();
    ds.set_gray_frames(&[frame.clone(), frame], 12, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    ds
}

fn table(first: i32) -> VoiTransform {
    VoiTransform::Lut {
        first,
        bits: 8,
        entries: vec![0, 51, 255],
        explanation: Some("Contrast".into()),
    }
}

fn named(function: WindowFunction) -> VoiTransform {
    VoiTransform::Window {
        center: 0.,
        width: 2.,
        function,
        explanation: Some("Detail".into()),
    }
}

fn scale(intercept: f64) -> Rescale {
    Rescale {
        slope: 1.,
        intercept,
        units: Some("US".into()),
    }
}

fn roundtrip(ds: &Dataset, uid: &str) -> Dataset {
    let mut bytes = vec![];
    dicos::write_dataset(&mut bytes, ds, uid).unwrap();
    dicos::parse_dataset(bytes.as_slice(), uid).unwrap()
}

#[test]
fn window_boundaries_and_table_clamping() {
    let mut values = [-1., 0., 127.5, 255., 256.];
    VoiTransform::window(128., 256.).apply(&mut values).unwrap();
    assert_eq!(values, [0., 0., 0.5, 1., 1.]);
    let mut values = [-1., 0., 0.01, 1., 2.];
    VoiTransform::window(0.5, 1.).apply(&mut values).unwrap();
    assert_eq!(values, [0., 0., 1., 1., 1.]);
    let mut values = [-1., -0.5, 0., 0.5, 1.];
    named(WindowFunction::LinearExact)
        .apply(&mut values)
        .unwrap();
    assert_eq!(values, [0., 0.25, 0.5, 0.75, 1.]);
    let mut values = [-1., 0., 1.];
    named(WindowFunction::Sigmoid).apply(&mut values).unwrap();
    assert!((values[0] - 0.11920292202211755).abs() < 1e-14);
    assert_eq!(values[1], 0.5);
    assert!((values[2] + values[0] - 1.).abs() < 1e-14);
    let mut values = [-100., -1., -0.5, 0., 0.9, 1., 2.];
    table(-1).apply(&mut values).unwrap();
    assert_eq!(values, [0., 0., 0., 0.2, 0.2, 1., 1.]);
}

#[test]
fn classic_alternatives_use_rescaled_input_domain() {
    let mut ds = image();
    ds.set_modality_transform(&ModalityTransform::Rescale(scale(-1024.)))
        .unwrap();
    let choices = [
        VoiTransform::window(128., 256.),
        named(WindowFunction::Linear),
        table(-1),
        table(7),
    ];
    ds.set_voi_transforms(&choices).unwrap();
    for uid in [
        IMPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let parsed = roundtrip(&ds, uid);
        assert_eq!(parsed.voi_transforms(0).unwrap(), choices);
        let tables = parsed.get_sequence(tag::VOI_LUT_SEQUENCE).unwrap();
        assert_eq!(tables[0].get(tag::LUT_DESCRIPTOR).unwrap().vr, Vr::SS);
        assert_eq!(
            parsed.voi_frame(1, &choices[2]).unwrap().data(),
            [0., 0., 0.2, 1.]
        );
        assert_eq!(parsed.gray_frame(1).unwrap().data(), [0, 1023, 1024, 4095]);
    }
    ds.set_voi_transforms(&[]).unwrap();
    assert!(ds.voi_transforms(0).unwrap().is_empty());
}

#[test]
fn unsigned_modality_output_with_signed_pixels() {
    let mut ds = Dataset::new();
    ds.set_signed_gray_frames(
        &[GrayImage::from_data(2, 1, vec![-1, 0]).unwrap()],
        12,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.set_modality_transform(&ModalityTransform::Lut(ModalityLut {
        first: -1,
        bits: 16,
        entries: vec![40000, 40002],
        units: "US".into(),
        explanation: None,
    }))
    .unwrap();
    ds.set_voi_transforms(&[table(40000)]).unwrap();
    let parsed = roundtrip(&ds, IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(parsed.voi_transforms(0).unwrap(), [table(40000)]);
    assert_eq!(parsed.voi_frame(0, &table(40000)).unwrap().data(), [0., 1.]);
}

#[test]
fn shared_to_local_removes_stale_fields_and_preserves_rescale() {
    let mut ds = image();
    let shared = vec![named(WindowFunction::Sigmoid), table(0)];
    ds.set_frame_voi_transforms(&[shared.clone(), shared.clone()])
        .unwrap();
    assert!(ds
        .get_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()[0]
        .contains(tag::FRAME_VOI_LUT_SEQUENCE));
    assert!(ds.set_voi_transforms(&shared).is_err());
    ds.set_frame_rescales(&[scale(-1024.), scale(0.)]).unwrap();
    let choices = [
        vec![table(-1)],
        vec![VoiTransform::window(1., 1.), table(40000)],
    ];
    ds.set_frame_voi_transforms(&choices).unwrap();
    let parsed = roundtrip(&ds, IMPLICIT_VR_LITTLE_ENDIAN);
    for (i, row) in choices.iter().enumerate() {
        assert_eq!(parsed.voi_transforms(i).unwrap(), *row);
    }
    assert_eq!(
        parsed.voi_frame(0, &choices[0][0]).unwrap().data(),
        [0., 0., 0.2, 1.]
    );
    let original = ds.clone();
    assert!(ds
        .set_frame_voi_transforms(&[shared, vec![VoiTransform::window(0., 0.)]])
        .is_err());
    assert_eq!(ds, original);
}

#[test]
fn malformed_choices_are_rejected() {
    let mut ds = image();
    assert!(ds.set_voi_transforms(&[table(-1)]).is_err());
    assert!(ds
        .set_voi_transforms(&[
            named(WindowFunction::Linear),
            named(WindowFunction::Sigmoid)
        ])
        .is_err());
    assert!(ds
        .set_voi_transforms(&[VoiTransform::window(f64::NAN, 1.)])
        .is_err());
    ds.put_string(tag::VOI_LUT_FUNCTION, Vr::CS, "LINEAR");
    assert!(ds.voi_transforms(0).is_err());
    ds.put_string(tag::WINDOW_CENTER, Vr::DS, "1\\2");
    ds.put_string(tag::WINDOW_WIDTH, Vr::DS, "3");
    assert!(ds.voi_transforms(0).is_err());
    ds.put_string(tag::WINDOW_WIDTH, Vr::DS, "3\\0.5");
    assert!(ds.voi_transforms(0).is_err());
    ds.put_string(tag::VOI_LUT_FUNCTION, Vr::CS, "LINEAR_EXACT");
    assert_eq!(ds.voi_transforms(0).unwrap().len(), 2);
    assert!(ds
        .set_frame_voi_transforms(&[vec![table(1)], vec![table(2)]])
        .is_err());
}

#[test]
fn float_threshold_preserves_nan() {
    for double in [false, true] {
        let mut ds = Dataset::new();
        if double {
            ds.set_double_float_frames(&[
                GrayImage::from_data(3, 1, vec![0., 0.1, f64::NAN]).unwrap()
            ])
            .unwrap();
        } else {
            ds.set_float_frames(&[GrayImage::from_data(3, 1, vec![0., 0.1, f32::NAN]).unwrap()])
                .unwrap();
        }
        let result = ds.voi_frame(0, &VoiTransform::window(0.5, 1.)).unwrap();
        assert_eq!(&result.data()[..2], &[0., 1.]);
        assert!(result.data()[2].is_nan());
    }
}

#[test]
fn nested_image_uses_its_own_modality_output_for_implicit_voi() {
    let mut outer = Dataset::new();
    outer
        .set_signed_gray_frames(&[GrayImage::new(1, 1, -1)], 12, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut inner = image();
    inner.set_voi_transforms(&[table(0)]).unwrap();
    inner.remove(tag::TRANSFER_SYNTAX_UID);
    outer.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![inner]);
    let parsed = roundtrip(&outer, IMPLICIT_VR_LITTLE_ENDIAN);
    let item = &parsed.get_sequence(tag::ICON_IMAGE_SEQUENCE).unwrap()[0];
    assert_eq!(item.voi_transforms(0).unwrap(), [table(0)]);

    // The stored samples are unsigned but a local rescale can cross zero.
    let mut inner = image();
    inner
        .set_frame_rescales(&[scale(-1024.), scale(0.)])
        .unwrap();
    inner
        .set_frame_voi_transforms(&[vec![table(-2)], vec![table(0)]])
        .unwrap();
    inner.remove(tag::TRANSFER_SYNTAX_UID);
    outer.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![inner]);
    let parsed = roundtrip(&outer, IMPLICIT_VR_LITTLE_ENDIAN);
    let item = &parsed.get_sequence(tag::ICON_IMAGE_SEQUENCE).unwrap()[0];
    assert_eq!(item.voi_transforms(0).unwrap(), [table(-2)]);
    assert_eq!(item.voi_transforms(1).unwrap(), [table(0)]);
}

#[test]
fn checked_descriptors_distinguish_stored_modality_and_presentation_values() {
    use dicos::{DicosStorage, PresentationTransform, Value};
    let mut ds = image();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.10", "2.25.11")
        .unwrap();
    ds.set_modality_transform(&ModalityTransform::Rescale(scale(-100.)))
        .unwrap();
    ds.set_voi_transforms(&[table(-1)]).unwrap();
    ds.set_presentation_transform(Some(&PresentationTransform::Lut {
        bits: 8,
        entries: vec![0, 255],
        explanation: None,
    }))
    .unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    for (key, expected, wrong) in [
        (tag::VOI_LUT_SEQUENCE, Vr::SS, Vr::US),
        (tag::PRESENTATION_LUT_SEQUENCE, Vr::US, Vr::SS),
    ] {
        let mut bad = parsed.clone();
        let Value::Sequence(items) = &mut bad.get_mut(key).unwrap().value else {
            panic!()
        };
        let descriptor = items[0].get_mut(tag::LUT_DESCRIPTOR).unwrap();
        assert_eq!(descriptor.vr, expected);
        descriptor.vr = wrong;
        assert!(bad.validate_dicos_file().is_err());
        let mut out = vec![];
        assert!(dicos::write_implicit_vr(&mut out, &bad).is_err());
        assert!(out.is_empty());
    }
}
