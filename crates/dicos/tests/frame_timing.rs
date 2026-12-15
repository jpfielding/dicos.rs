use dicos::{
    tag::*, transfer, Dataset, DicomDateTime, DimensionIndex, Element, FrameTiming, StackPosition,
    Value, Vr,
};

fn timing() -> FrameTiming<'static> {
    FrameTiming {
        acquisition_start: DicomDateTime::parse("20260301000300.000020+0530"),
        reference_time: DicomDateTime::parse("20260228183259.91+0000"),
        acquisition_number: Some(0),
        temporal_position: Some(2),
        duration_ms: Some(123.125),
    }
}

#[test]
fn frame_timing_preserves_dimensions_and_precision() {
    let mut ds = Dataset::new();
    ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "2");
    let stack = StackPosition {
        id: "A",
        position: 1,
    };
    ds.set_frame_stack_positions(&[stack; 2]).unwrap();
    ds.set_frame_dimensions(&[DimensionIndex::new(
        "2.25.456",
        TEMPORAL_POSITION_INDEX,
        Some(FRAME_CONTENT_SEQUENCE),
        &[2, 1],
    )])
    .unwrap();
    let frames = [
        timing(),
        FrameTiming {
            temporal_position: Some(1),
            acquisition_number: Some(u16::MAX),
            reference_time: DicomDateTime::parse("2026"),
            ..Default::default()
        },
    ];
    ds.set_frame_timings(&[timing(); 2]).unwrap();
    ds.set_frame_timings(&frames).unwrap();
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = vec![];
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        parsed.validate_functional_groups().unwrap();
        for (i, expected) in frames.into_iter().enumerate() {
            assert_eq!(parsed.frame_timing(i).unwrap(), expected);
            assert_eq!(parsed.frame_stack_position(i).unwrap(), Some(stack));
            assert_eq!(
                parsed.frame_dimensions(i).unwrap()[0].index,
                expected.temporal_position.unwrap()
            );
        }
        assert!(parsed.frame_timing(2).is_err());
    }
}

#[test]
fn invalid_late_frame_is_atomic() {
    let mut ds = Dataset::new();
    ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "2");
    ds.set_frame_timings(&[timing(); 2]).unwrap();
    let before = ds.clone();
    let mut invalid = timing();
    invalid.acquisition_start.as_mut().unwrap().month = Some(13);
    for bad in [
        invalid,
        FrameTiming {
            temporal_position: Some(0),
            ..timing()
        },
        FrameTiming {
            duration_ms: Some(-1.),
            ..timing()
        },
        FrameTiming {
            duration_ms: Some(f64::NAN),
            ..timing()
        },
        FrameTiming {
            duration_ms: Some(f64::INFINITY),
            ..timing()
        },
    ] {
        assert!(ds
            .set_frame_timings(&[FrameTiming::default(), bad])
            .is_err());
        assert_eq!(ds, before);
    }
    assert!(ds.set_frame_timings(&[timing()]).is_err());
    assert_eq!(ds, before);
}

#[test]
fn invalid_frame_content_is_rejected_on_read() {
    for field in [
        Element::new(FRAME_ACQUISITION_NUMBER, Vr::US, Value::U16s(vec![1, 2])),
        Element::new(FRAME_ACQUISITION_DURATION, Vr::FD, Value::F64(-0.001)),
        Element::new(
            FRAME_ACQUISITION_DURATION,
            Vr::FD,
            Value::F64s(vec![1., 2.]),
        ),
        Element::new(FRAME_ACQUISITION_DURATION, Vr::FL, Value::F32(1.)),
        Element::new(TEMPORAL_POSITION_INDEX, Vr::UL, Value::U32(0)),
        Element::new(
            FRAME_REFERENCE_DATE_TIME,
            Vr::DT,
            Value::Str("20260230".into()),
        ),
    ] {
        let mut ds = Dataset::new();
        ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "1");
        ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
        let mut content = Dataset::new();
        content.insert(field);
        let mut frame = Dataset::new();
        frame.put_sequence(FRAME_CONTENT_SEQUENCE, vec![content]);
        ds.put_sequence(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![frame]);
        assert!(ds.frame_timing(0).is_err());
        assert!(ds.validate_functional_groups().is_err());
    }
}

#[test]
fn original_frames_require_all_three_acquisition_fields() {
    for shared in [true, false] {
        let mut ds = Dataset::new();
        ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "1");
        let mut kind = Dataset::new();
        kind.put_string(FRAME_TYPE, Vr::CS, "ORIGINAL\\PRIMARY\\VOLUME\\NONE");
        let mut group = Dataset::new();
        group.put_sequence(CT_IMAGE_FRAME_TYPE_SEQUENCE, vec![kind]);
        ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
        ds.put_sequence(
            if shared {
                SHARED_FUNCTIONAL_GROUPS_SEQUENCE
            } else {
                PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE
            },
            vec![group],
        );
        assert!(ds.validate_functional_groups().is_err());
        let mut legacy = ds.clone();
        legacy.put_string(SOP_CLASS_UID, Vr::UI, "1.2.840.10008.5.1.4.1.1.2.2");
        legacy.validate_functional_groups().unwrap();
        ds.set_frame_timings(&[timing()]).unwrap();
        for missing in [
            FrameTiming {
                acquisition_start: None,
                ..timing()
            },
            FrameTiming {
                reference_time: None,
                ..timing()
            },
            FrameTiming {
                duration_ms: None,
                ..timing()
            },
        ] {
            assert!(ds.set_frame_timings(&[missing]).is_err());
            assert_eq!(ds.frame_timing(0).unwrap(), timing());
        }
        ds.validate_functional_groups().unwrap();
    }
}

#[test]
fn temporal_images_require_position_and_stack() {
    for group in [
        None,
        Some(SHARED_FUNCTIONAL_GROUPS_SEQUENCE),
        Some(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE),
    ] {
        let mut ds = Dataset::new();
        if let Some(key) = group {
            let mut item = Dataset::new();
            item.put_sequence(FUNCTIONAL_MR_SEQUENCE, vec![Dataset::new()]);
            ds.put_sequence(key, vec![item]);
        } else {
            ds.put_string(SOP_CLASS_UID, Vr::UI, "1.2.840.10008.5.1.4.1.1.130");
        }
        assert!(ds.set_frame_timings(&[FrameTiming::default()]).is_err());
        ds.set_frame_timings(&[timing()]).unwrap();
        assert!(ds.validate_functional_groups().is_err());
        ds.set_frame_stack_positions(&[StackPosition {
            id: "A",
            position: 1,
        }])
        .unwrap();
        ds.validate_functional_groups().unwrap();
    }
}
