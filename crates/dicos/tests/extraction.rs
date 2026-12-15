use dicos::{tag, transfer, Dataset, DicosStorage, Element, FrameSelection::*, Value, Vr};

fn instance(uid: &str, count: &str) -> Dataset {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, uid, "2.25.99")
        .unwrap();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, count);
    ds
}

#[test]
fn frame_keys() {
    // PS3.4 Y.3.2.1.2, converted to zero-based indices.
    let ranges = Calculated(&[[2, 9, 3], [12, u32::MAX, 5]]);
    assert_eq!(
        ranges.indices(25, None).unwrap().collect::<Vec<_>>(),
        [1, 4, 7, 11, 16, 21]
    );
    assert_eq!(
        ranges.indices(10, None).unwrap().collect::<Vec<_>>(),
        [1, 4, 7]
    );
    assert_eq!(
        Calculated(&[[1, u32::MAX, 1]])
            .indices(u32::MAX, None)
            .unwrap()
            .take(2)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    for selection in [
        Simple(&[]),
        Simple(&[0]),
        Simple(&[1, 1]),
        Simple(&[2, 1]),
        Simple(&[26]),
        Calculated(&[]),
        Calculated(&[[0, 1, 1]]),
        Calculated(&[[2, 1, 1]]),
        Calculated(&[[1, 4, 0]]),
        Calculated(&[[1, 4, 1], [4, 5, 1]]),
        Calculated(&[[1, 26, 2], [27, 28, 1]]),
        TimeRange {
            start: f64::NAN,
            end: 2.0,
        },
        TimeRange {
            start: 3.0,
            end: 2.0,
        },
    ] {
        assert!(
            selection.indices(25, Some(&[0.; 25])).is_err(),
            "{selection:?}"
        );
    }
    let time = TimeRange {
        start: 0.5,
        end: 1.0,
    };
    assert_eq!(
        time.indices(4, Some(&[0., 1., 0.5, 1.5]))
            .unwrap()
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(time.indices(1, None).is_err());
    assert!(time.indices(2, Some(&[0.])).is_err());
    assert!(time.indices(1, Some(&[f64::INFINITY])).is_err());
}

#[test]
fn history_round_trips_and_preserves_extra_attributes() {
    let mut ds = instance("2.25.1", "25");
    let selections = [
        Calculated(&[[2, 9, 3], [12, u32::MAX, 5]]),
        TimeRange { start: 0., end: 1. },
        Simple(&[2]),
    ];
    for (i, selection) in selections.iter().enumerate() {
        let mut next = instance(&format!("2.25.{}", i + 2), ["6", "3", "1"][i]);
        next.set_frame_extraction(&ds, *selection).unwrap();
        ds = next;
        if i == 0 {
            let mut items = ds
                .get_sequence(tag::FRAME_EXTRACTION_SEQUENCE)
                .unwrap()
                .to_vec();
            items[0].put_string(tag::MODALITY, Vr::CS, "CT");
            ds.put_sequence(tag::FRAME_EXTRACTION_SEQUENCE, items);
        }
    }
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        let mut bytes = Vec::new();
        if syntax == transfer::IMPLICIT_VR_LITTLE_ENDIAN {
            dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            dicos::write_dicos(&mut bytes, &ds).unwrap();
        }
        let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert!(
            parsed.get_sequence(tag::FRAME_EXTRACTION_SEQUENCE).unwrap()[0].contains(tag::MODALITY)
        );
        let history = parsed.frame_extractions().unwrap();
        assert_eq!(history.len(), 3);
        for (i, step) in history.iter().enumerate() {
            assert_eq!(step.source_uid, format!("2.25.{}", i + 1));
            assert_eq!(step.selection, selections[i]);
        }
    }
}

#[test]
fn invalid_metadata_is_rejected_atomically() {
    let mut source = instance("2.25.1", "2");
    let mut target = instance("2.25.2", "1");
    target.set_frame_extraction(&source, Simple(&[2])).unwrap();
    assert!(target.set_frame_extraction(&source, Simple(&[3])).is_err());
    assert!(target
        .set_frame_extraction(&target.clone(), Simple(&[1]))
        .is_err());
    source.put_sequence(tag::FRAME_EXTRACTION_SEQUENCE, vec![]);
    assert!(source.validate_dicos_file().is_err());
    let mut item = Dataset::new();
    item.put_string(tag::MULTI_FRAME_SOURCE_SOP_INSTANCE_UID, Vr::UI, "2.25.3");
    for element in [
        Element::new(tag::CALCULATED_FRAME_LIST, Vr::UL, Value::U32s(vec![1, 2])),
        Element::new(tag::TIME_RANGE, Vr::FD, Value::F64s(vec![0., 1.])),
        Element::new(tag::SIMPLE_FRAME_LIST, Vr::US, Value::U32(1)),
    ] {
        let mut bad = item.clone();
        if element.tag == tag::TIME_RANGE {
            bad.put_u32(tag::SIMPLE_FRAME_LIST, Vr::UL, 1);
        }
        bad.insert(element);
        source.put_sequence(tag::FRAME_EXTRACTION_SEQUENCE, vec![bad]);
        assert!(source.validate_dicos_file().is_err());
        assert!(target.set_frame_extraction(&source, Simple(&[1])).is_err());
    }
    assert_eq!(
        target.frame_extractions().unwrap()[0].selection,
        Simple(&[2])
    );
}

#[test]
fn cine_timing_uses_the_pointer_and_delay() {
    let mut ds = instance("2.25.1", "4");
    let step = dicos::FrameExtraction {
        source_uid: "2.25.1",
        selection: TimeRange {
            start: 0.025,
            end: 0.075,
        },
    };
    assert!(step.source_indices(&ds).is_err());
    ds.put_string(tag::FRAME_DELAY, Vr::DS, "25");
    ds.put_string(tag::FRAME_TIME, Vr::DS, "25");
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_TIME);
    assert_eq!(
        step.source_indices(&ds).unwrap().collect::<Vec<_>>(),
        [0, 1, 2]
    );
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_TIME_VECTOR);
    ds.put_string(tag::FRAME_TIME_VECTOR, Vr::DS, r"0\50\25\10");
    assert_eq!(
        step.source_indices(&ds).unwrap().collect::<Vec<_>>(),
        [0, 1]
    );
    for v in [
        r"1\50\25\10",
        r"0\50\25",
        r"0\50\25\10\5",
        r"0\NaN\25\10",
        r"0\50\25\-1",
    ] {
        ds.put_string(tag::FRAME_TIME_VECTOR, Vr::DS, v);
        assert!(step.source_indices(&ds).is_err());
    }
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_TIME);
    ds.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.2");
    assert!(step.source_indices(&ds).is_err());
}

fn image(syntax: &str) -> Dataset {
    let mut ds = instance("2.25.1", "6");
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.2");
    ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.3");
    ds.put_string(tag::MANUFACTURER, Vr::LO, "Scanner");
    ds.set_gray_frames(
        &(0..6)
            .map(|n| dicos::GrayImage::new(3, 2, n + 10))
            .collect::<Vec<_>>(),
        12,
        syntax,
    )
    .unwrap();
    ds.set_frame_dimensions(&[dicos::DimensionIndex::new(
        "2.25.4",
        tag::IN_STACK_POSITION_NUMBER,
        Some(tag::FRAME_CONTENT_SEQUENCE),
        &[1, 2, 3, 4, 5, 6],
    )])
    .unwrap();
    ds
}

fn checked(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, ds).unwrap();
    dicos::parse_dicos(bytes.as_slice()).unwrap()
}

#[test]
fn extracted_instance_preserves_frames_and_appends_provenance() {
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    ] {
        let mut ds = image(syntax);
        if ds.is_encapsulated() {
            ds.set_extended_offsets().unwrap();
        }
        ds.put_u16(tag::REPRESENTATIVE_FRAME_NUMBER, Vr::US, 4);
        ds.put_string(tag::CONCATENATION_UID, Vr::UI, "2.25.42");
        ds.put_u16(tag::IN_CONCATENATION_NUMBER, Vr::US, 3);
        ds.put_string(dicos::Tag::new(0x0011, 0x0010), Vr::LO, "PRIVATE");
        ds.set_overlay(
            0x6000,
            dicos::OverlayKind::Graphics,
            [1, 1],
            Some(2),
            &[
                dicos::GrayImage::new(1, 1, false),
                dicos::GrayImage::new(1, 1, true),
            ],
        )
        .unwrap();
        let derived = checked(
            &ds.extract_frames(Simple(&[2, 4, 6]), "2.25.5", "Extractor")
                .unwrap(),
        );
        assert_eq!(derived.number_of_frames(), 3);
        assert_eq!(derived.get_u16(tag::REPRESENTATIVE_FRAME_NUMBER), Some(2));
        assert_eq!(
            derived.contains(tag::EXTENDED_OFFSET_TABLE),
            ds.is_encapsulated()
        );
        assert!(!derived.contains(tag::CONCATENATION_UID));
        assert!(!derived.contains(tag::IN_CONCATENATION_NUMBER));
        assert!(!derived.tags().any(|t| t.is_private()));
        for key in [
            tag::SOP_CLASS_UID,
            tag::STUDY_INSTANCE_UID,
            tag::SERIES_INSTANCE_UID,
            tag::MANUFACTURER,
        ] {
            assert_eq!(derived.get_string(key), ds.get_string(key));
        }
        let plane = derived.overlay(0x6000).unwrap();
        assert_eq!(plane.first_frame(), Some(1));
        assert_eq!(plane.frame(1).unwrap().collect::<Vec<_>>(), [true]);
        for (i, j) in [1, 3, 5].into_iter().enumerate() {
            assert_eq!(derived.gray_frame(i).unwrap(), ds.gray_frame(j).unwrap());
            assert_eq!(
                derived.frame_dimensions(i).unwrap(),
                ds.frame_dimensions(j).unwrap()
            );
        }
        assert!(derived
            .extract_frames(Simple(&[1]), "2.25.1", "Test")
            .is_err());
        let next = checked(
            &derived
                .extract_frames(Simple(&[1]), "2.25.6", "Second")
                .unwrap(),
        );
        assert_eq!(next.frame_extractions().unwrap().len(), 2);
        assert!(!next.contains(tag::REPRESENTATIVE_FRAME_NUMBER));
        assert!(next.overlay_groups().next().is_none());
        let items = next
            .get_sequence(tag::CONTRIBUTING_EQUIPMENT_SEQUENCE)
            .unwrap();
        assert_eq!(items.len(), 2);
        for (item, name) in items.iter().zip(["Extractor", "Second"]) {
            assert_eq!(item.get_string(tag::MANUFACTURER), Some(name));
            let purpose = item
                .get_sequence(tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE)
                .unwrap()[0]
                .coded_entry()
                .unwrap();
            assert_eq!(purpose.value, dicos::CodeValue::Short("109105"));
            assert_eq!(purpose.scheme, Some("DCM"));
        }
    }
}

#[test]
fn uneven_cine_and_float_frames() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_TIME);
    ds.put_string(tag::FRAME_TIME, Vr::DS, "25");
    ds.put_string(tag::FRAME_DELAY, Vr::DS, "10");
    ds.set_float_frames(
        &(0..6)
            .map(|i| dicos::GrayImage::new(3, 2, i as f32 + 0.5))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let derived = checked(
        &ds.extract_frames(Simple(&[2, 3, 6]), "2.25.5", "Test")
            .unwrap(),
    );
    assert_eq!(derived.get_string(tag::FRAME_DELAY), Some("35"));
    assert_eq!(
        derived.get_strs(tag::FRAME_TIME_VECTOR).unwrap(),
        ["0", "25", "75"]
    );
    assert_eq!(derived.float_frame(2).unwrap(), [5.5; 6]);
    let next = checked(
        &derived
            .extract_frames(
                TimeRange {
                    start: 0.060,
                    end: 0.135,
                },
                "2.25.6",
                "Test",
            )
            .unwrap(),
    );
    assert_eq!(next.get_string(tag::FRAME_DELAY), Some("60"));
    assert_eq!(next.get_strs(tag::FRAME_TIME_VECTOR).unwrap(), ["0", "75"]);
    assert_eq!(next.float_frame(0).unwrap(), [2.5; 6]);
}

#[test]
fn reject_invalid_derivations() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    for uid in ["2.25.1", "2.25.2", "2.25.3", "bad"] {
        assert!(ds.extract_frames(Simple(&[1]), uid, "Test").is_err());
    }
    assert!(ds.extract_frames(Simple(&[1]), "2.25.5", " ").is_err());
    assert!(ds
        .extract_frames(Calculated(&[[7, 8, 1]]), "2.25.5", "Test")
        .is_err());
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![]);
    assert!(ds.extract_frames(Simple(&[1]), "2.25.5", "Test").is_err());
}

fn timestamped(times: &[&str]) -> Dataset {
    let mut ds = image(transfer::DEFLATED_IMAGE_FRAME);
    ds.put_string(tag::CONTENT_DATE, Vr::DA, "20240228");
    ds.put_string(tag::CONTENT_TIME, Vr::TM, "235959.999999");
    let mut groups = ds
        .get_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()
        .to_vec();
    assert_eq!(groups.len(), times.len());
    for (group, time) in groups.iter_mut().zip(times) {
        let mut content = group.get_sequence(tag::FRAME_CONTENT_SEQUENCE).unwrap()[0].clone();
        content.put_string(tag::FRAME_REFERENCE_DATE_TIME, Vr::DT, *time);
        group.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![content]);
    }
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, groups);
    ds
}

#[test]
fn frame_reference_times_span_midnight_and_keep_storage_order() {
    let mut source = timestamped(&[
        "20240228235959.999998",
        "20240229000000.000001",
        "20240228183000+0000",
        "20240228235959.999999",
        "20240229000000.000002",
        "20240301000000",
    ]);
    source.set_timezone_offset_minutes(330).unwrap();
    let selection = TimeRange {
        start: 0.000001,
        end: 0.000002,
    };
    for pointer in [false, true] {
        if pointer {
            source.put_tag(
                tag::FRAME_INCREMENT_POINTER,
                tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            );
        }
        let source = checked(&source);
        let clip = checked(&source.extract_frames(selection, "2.25.8", "Test").unwrap());
        let history = clip.frame_extractions().unwrap();
        assert_eq!(
            history[0]
                .source_indices(&source)
                .unwrap()
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(clip.number_of_frames(), 2);
        assert_eq!(clip.gray_frame(0).unwrap(), source.gray_frame(1).unwrap());
        assert_eq!(clip.gray_frame(1).unwrap(), source.gray_frame(2).unwrap());
        let again = clip
            .extract_frames(
                TimeRange {
                    start: 0.000001,
                    end: 0.000001,
                },
                "2.25.9",
                "Test",
            )
            .unwrap();
        assert_eq!(again.number_of_frames(), 1);
        assert_eq!(again.gray_frame(0).unwrap(), source.gray_frame(2).unwrap());
        let step = dicos::FrameExtraction {
            source_uid: "2.25.1",
            selection: TimeRange {
                start: 86400.000001,
                end: 86400.000001,
            },
        };
        assert_eq!(
            step.source_indices(&source).unwrap().collect::<Vec<_>>(),
            [5]
        );
    }
}

#[test]
fn reference_times_require_comparable_complete_timestamps() {
    let selection = TimeRange {
        start: -1.,
        end: 1.,
    };
    for invalid in [
        "",
        "202402282359",
        "20240228235960",
        "20240228235959+0000",
        "20240230000000",
    ] {
        let mut times = ["20240229000000"; 6];
        times[4] = invalid;
        assert!(
            timestamped(&times)
                .extract_frames(selection, "2.25.8", "Test")
                .is_err(),
            "{invalid}"
        );
    }
    let mut source = timestamped(&["20240229000000"; 6]);
    assert_eq!(
        source
            .extract_frames(selection, "2.25.8", "Test")
            .unwrap()
            .number_of_frames(),
        6
    );
    for bad in ["2359", " 235959", "235959.000001  "] {
        source.put_string(tag::CONTENT_TIME, Vr::TM, bad);
        assert!(
            source.extract_frames(selection, "2.25.8", "Test").is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn trims_and_repeated_annotations_follow_selected_frames() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.put_string(tag::START_TRIM, Vr::IS, "2");
    ds.put_string(tag::STOP_TRIM, Vr::IS, "5");
    ds.insert(Element::new(
        tag::FRAME_NUMBERS_OF_INTEREST,
        Vr::US,
        Value::U16s(vec![6, 3, 2, 3]),
    ));
    ds.put_string(tag::FRAME_OF_INTEREST_TYPE, Vr::CS, r"A\B\C\D");
    ds.put_string(
        tag::FRAME_OF_INTEREST_DESCRIPTION,
        Vr::LO,
        r"last\first label\removed\second label",
    );
    let ds = checked(&ds);
    let clip = checked(
        &ds.extract_frames(Simple(&[1, 3, 4, 6]), "2.25.8", "Test")
            .unwrap(),
    );
    assert_eq!(clip.get_string(tag::START_TRIM), Some("2"));
    assert_eq!(clip.get_string(tag::STOP_TRIM), Some("3"));
    assert_eq!(
        clip.get(tag::FRAME_NUMBERS_OF_INTEREST)
            .unwrap()
            .value
            .as_u16s()
            .unwrap(),
        [4, 2, 2]
    );
    assert_eq!(
        clip.get_strs(tag::FRAME_OF_INTEREST_TYPE).unwrap(),
        ["A", "B", "D"]
    );
    assert_eq!(
        clip.get_strs(tag::FRAME_OF_INTEREST_DESCRIPTION).unwrap(),
        ["last", "first label", "second label"]
    );
    let one = checked(&clip.extract_frames(Simple(&[4]), "2.25.9", "Test").unwrap());
    assert!(!one.contains(tag::START_TRIM));
    assert!(!one.contains(tag::STOP_TRIM));
    assert_eq!(one.get_u16(tag::FRAME_NUMBERS_OF_INTEREST), Some(1));
    let none = checked(
        &clip
            .extract_frames(Simple(&[3]), "2.25.10", "Test")
            .unwrap(),
    );
    for key in [
        tag::FRAME_NUMBERS_OF_INTEREST,
        tag::FRAME_OF_INTEREST_TYPE,
        tag::FRAME_OF_INTEREST_DESCRIPTION,
    ] {
        assert!(!none.contains(key));
    }
}

#[test]
fn malformed_frame_pointers_are_rejected() {
    let source = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    for (key, vr, value) in [
        (tag::START_TRIM, Vr::IS, Value::Str("0".into())),
        (tag::STOP_TRIM, Vr::IS, Value::Str("7".into())),
        (tag::REPRESENTATIVE_FRAME_NUMBER, Vr::US, Value::U16(7)),
        (
            tag::FRAME_NUMBERS_OF_INTEREST,
            Vr::US,
            Value::U16s(vec![1, 0]),
        ),
        (tag::FRAME_OF_INTEREST_TYPE, Vr::CS, Value::Str("A".into())),
        (
            tag::REPRESENTATIVE_FRAME_NUMBER,
            Vr::US,
            Value::Str("1".into()),
        ),
    ] {
        let mut ds = source.clone();
        ds.insert(Element::new(key, vr, value));
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err(), "{key}");
        assert!(bytes.is_empty());
        assert!(
            ds.extract_frames(Simple(&[1]), "2.25.8", "Test").is_err(),
            "{key}"
        );
    }
}

#[test]
fn grid_positions_follow_the_normal_and_legacy_absolute_z() {
    use dicos::GeometrySpace::Patient;
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.remove(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    ds.remove(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE);
    // Dropping the groups alone would leave dangling dimension definitions.
    assert!(ds.extract_frames(Simple(&[1]), "2.25.88", "Test").is_err());
    ds.remove(tag::DIMENSION_INDEX_SEQUENCE);
    ds.remove(tag::DIMENSION_ORGANIZATION_SEQUENCE);
    let grid = tag::GRID_FRAME_OFFSET_VECTOR;
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, grid);
    ds.put_string(tag::IMAGE_POSITION_PATIENT, Vr::DS, r"10\20\30");
    ds.put_string(tag::PIXEL_SPACING, Vr::DS, r"1\1");
    ds.put_string(tag::IMAGE_ORIENTATION_PATIENT, Vr::DS, r"0\1\0\0\0\1");
    ds.put_string(grid, Vr::DS, r"0\-2\-4\-6\-8\-10");
    let clip = |ds: &Dataset| ds.extract_frames(Simple(&[2, 4, 5]), "2.25.88", "Test");
    let result = checked(&clip(&ds).unwrap());
    assert_eq!(result.get_strs(grid).unwrap(), ["0", "-4", "-6"]);
    assert_eq!(
        result.frame_geometry(2, Patient).unwrap().unwrap().position,
        [2., 20., 30.]
    );
    assert!(result.frame_geometry(3, Patient).is_err());
    ds.put_string(grid, Vr::DS, r"30\27\23\20\18\16");
    assert!(clip(&ds).is_err());
    ds.put_string(tag::IMAGE_ORIENTATION_PATIENT, Vr::DS, r"1\0\0\0\1\0");
    let result = checked(&clip(&ds).unwrap());
    assert_eq!(result.get_strs(grid).unwrap(), ["0", "-7", "-9"]);
    assert_eq!(
        result.image_plane().unwrap().unwrap().position,
        [10., 20., 27.]
    );
    for bad in [r"0\1\2", r"1\2\3\4\5\6", r"0\1\2\3\2\1", r"0\1\2\3\4\NaN"] {
        ds.put_string(grid, Vr::DS, bad);
        assert!(clip(&ds).is_err());
    }
}

#[test]
fn secondary_capture_vectors_follow_frames_and_preserve_pointer_order() {
    use tag::*;
    let mut ds = image(transfer::DEFLATED_IMAGE_FRAME);
    let vectors = [
        PAGE_NUMBER_VECTOR,
        FRAME_LABEL_VECTOR,
        FRAME_PRIMARY_ANGLE_VECTOR,
        FRAME_SECONDARY_ANGLE_VECTOR,
        SLICE_LOCATION_VECTOR,
        DISPLAY_WINDOW_LABEL_VECTOR,
    ];
    for key in vectors {
        ds.put_string(key, key.implicit_vr(false).unwrap(), r"11\12\13\14\15\16");
    }
    let pointers =
        |v: Vec<dicos::Tag>| Element::new(FRAME_INCREMENT_POINTER, Vr::AT, Value::Tags(v));
    ds.insert(pointers(vec![FRAME_LABEL_VECTOR, PAGE_NUMBER_VECTOR]));
    let clip = |ds: &Dataset| ds.extract_frames(Simple(&[2, 3, 6]), "2.25.88", "Test");
    let selected = checked(&clip(&ds).unwrap());
    for key in vectors {
        assert_eq!(selected.get_strs(key).unwrap(), ["12", "13", "16"]);
    }
    assert_eq!(selected.gray_frame(2).unwrap(), ds.gray_frame(5).unwrap());
    ds.put_string(FRAME_TIME, Vr::DS, "10");
    ds.insert(pointers(vec![
        FRAME_LABEL_VECTOR,
        FRAME_TIME,
        PAGE_NUMBER_VECTOR,
    ]));
    let selected = checked(&clip(&checked(&ds)).unwrap());
    assert_eq!(
        selected.get(FRAME_INCREMENT_POINTER).unwrap().value,
        Value::Tags(vec![
            FRAME_LABEL_VECTOR,
            FRAME_TIME_VECTOR,
            PAGE_NUMBER_VECTOR
        ])
    );
    assert_eq!(
        selected.get_strs(FRAME_TIME_VECTOR).unwrap(),
        ["0", "10", "30"]
    );
    let timed = selected
        .extract_frames(
            TimeRange {
                start: 0.02,
                end: 0.05,
            },
            "2.25.89",
            "Test",
        )
        .unwrap();
    assert_eq!(timed.get_strs(FRAME_LABEL_VECTOR).unwrap(), ["13", "16"]);
    ds.insert(pointers(vec![FRAME_TIME, FRAME_TIME_VECTOR]));
    assert!(clip(&ds).is_err());
    ds.put_tag(FRAME_INCREMENT_POINTER, FRAME_LABEL_VECTOR);
    ds.remove(FRAME_LABEL_VECTOR);
    assert!(clip(&ds).is_err());
    ds.put_string(FRAME_LABEL_VECTOR, Vr::SH, r"a\b");
    assert!(clip(&ds).is_err());
}

fn tiled() -> Dataset {
    use tag::*;
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.remove(DIMENSION_INDEX_SEQUENCE);
    ds.remove(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
    ds.put_string(DIMENSION_ORGANIZATION_TYPE, Vr::CS, "TILED_FULL");
    // 3 x 2 tiles, padded along both right and bottom edges.
    ds.put_u32(TOTAL_PIXEL_MATRIX_COLUMNS, Vr::UL, 7);
    ds.put_u32(TOTAL_PIXEL_MATRIX_ROWS, Vr::UL, 3);
    ds.put_u32(TOTAL_PIXEL_MATRIX_FOCAL_PLANES, Vr::UL, 1);
    ds.put_string(IMAGE_ORIENTATION_SLIDE, Vr::DS, r"0\-1\0\-1\0\0");
    let mut origin = Dataset::new();
    origin.put_string(X_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, Vr::DS, "8");
    origin.put_string(Y_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, Vr::DS, "12");
    origin.put_string(Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, Vr::DS, "5");
    ds.put_sequence(TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE, vec![origin]);
    let mut measures = Dataset::new();
    measures.put_string(PIXEL_SPACING, Vr::DS, r"0.5\0.25");
    measures.put_string(SPACING_BETWEEN_SLICES, Vr::DS, "0.003");
    let mut shared = Dataset::new();
    shared.put_sequence(PIXEL_MEASURES_SEQUENCE, vec![measures]);
    ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    let mut path = Dataset::new();
    path.put_string(OPTICAL_PATH_IDENTIFIER, Vr::SH, "B");
    ds.put_sequence(OPTICAL_PATH_SEQUENCE, vec![path]);
    ds
}

#[test]
fn sparse_tiles_keep_pixels_and_position_after_serialization() {
    use tag::*;
    let ds = tiled();
    let all = ds
        .extract_frames(Simple(&[1, 2, 3, 4, 5, 6]), "2.25.5", "Test")
        .unwrap();
    assert_eq!(
        all.get_string(DIMENSION_ORGANIZATION_TYPE),
        Some("TILED_FULL")
    );
    assert!(!all.contains(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE));
    let out = checked(
        &ds.extract_frames(Simple(&[2, 4, 6]), "2.25.5", "Test")
            .unwrap(),
    );
    assert_eq!(
        out.get_string(DIMENSION_ORGANIZATION_TYPE),
        Some("TILED_SPARSE")
    );
    for (i, (source, col, row, x, y)) in [
        (1, 4, 1, 8., 11.25),
        (3, 1, 3, 7., 12.),
        (5, 7, 3, 7., 10.5),
    ]
    .into_iter()
    .enumerate()
    {
        let p = &out
            .functional_group(i, PLANE_POSITION_SLIDE_SEQUENCE)
            .unwrap()
            .unwrap()[0];
        assert_eq!(
            p.get_i32(COLUMN_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX),
            Some(col)
        );
        assert_eq!(
            p.get_i32(ROW_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX),
            Some(row)
        );
        for (key, expected) in [
            (X_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, x),
            (Y_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, y),
            (Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM, 5.),
        ] {
            assert_eq!(p.get_string(key).unwrap().parse::<f64>().unwrap(), expected);
        }
        assert_eq!(out.gray_frame(i).unwrap(), ds.gray_frame(source).unwrap());
    }
    let other = ds.extract_frames(Simple(&[1]), "2.25.9", "Test").unwrap();
    assert_ne!(
        other.frame_dimensions(0).unwrap()[0].organization_uid,
        out.frame_dimensions(0).unwrap()[0].organization_uid
    );
    let again = out.extract_frames(Simple(&[2]), "2.25.6", "Test").unwrap();
    assert_eq!(
        again.frame_dimensions(0).unwrap(),
        out.frame_dimensions(1).unwrap()
    );
    assert_eq!(
        again
            .functional_group(0, PLANE_POSITION_SLIDE_SEQUENCE)
            .unwrap(),
        out.functional_group(1, PLANE_POSITION_SLIDE_SEQUENCE)
            .unwrap()
    );
}

#[test]
fn entire_concatenation_part_crosses_focal_and_optical_boundaries() {
    use tag::*;
    let mut ds = tiled();
    ds.put_string(CONCATENATION_UID, Vr::UI, "2.25.7");
    ds.put_u32(CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, 10);
    ds.put_u32(TOTAL_PIXEL_MATRIX_FOCAL_PLANES, Vr::UL, 2);
    let mut paths = ds.get_sequence(OPTICAL_PATH_SEQUENCE).unwrap().to_vec();
    let mut path = Dataset::new();
    path.put_string(OPTICAL_PATH_IDENTIFIER, Vr::SH, "A");
    paths.push(path);
    ds.put_sequence(OPTICAL_PATH_SEQUENCE, paths);
    let out = ds
        .extract_frames(Simple(&[1, 2, 3, 4, 5, 6]), "2.25.5", "Test")
        .unwrap();
    assert!(!out.contains(CONCATENATION_UID));
    for (i, id, z) in [(0, "B", 8.), (2, "A", 5.)] {
        let path = &out
            .functional_group(i, OPTICAL_PATH_IDENTIFICATION_SEQUENCE)
            .unwrap()
            .unwrap()[0];
        assert_eq!(path.get_string(OPTICAL_PATH_IDENTIFIER), Some(id));
        let p = &out
            .functional_group(i, PLANE_POSITION_SLIDE_SEQUENCE)
            .unwrap()
            .unwrap()[0];
        assert_eq!(
            p.get_string(Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM)
                .unwrap()
                .parse::<f64>()
                .unwrap(),
            z
        );
    }
    ds.put_u32(CONCATENATION_FRAME_OFFSET_NUMBER, Vr::UL, 19);
    assert!(ds.extract_frames(Simple(&[1]), "2.25.5", "Test").is_err());
    ds.remove(CONCATENATION_FRAME_OFFSET_NUMBER);
    assert!(ds.extract_frames(Simple(&[1]), "2.25.5", "Test").is_err());
}

#[test]
fn tile_segments_follow_number_order_and_keep_dimension_labels() {
    use tag::*;
    let mut ds = tiled();
    ds.remove(OPTICAL_PATH_SEQUENCE);
    ds.put_string(SEGMENTATION_TYPE, Vr::CS, "FRACTIONAL");
    ds.put_u32(TOTAL_PIXEL_MATRIX_ROWS, Vr::UL, 2);
    ds.put_sequence(
        SEGMENT_SEQUENCE,
        [9, 2]
            .map(|n| {
                let mut item = Dataset::new();
                item.put_u16(SEGMENT_NUMBER, Vr::US, n);
                item
            })
            .to_vec(),
    );
    let mut axis = Dataset::new();
    axis.put_string(DIMENSION_ORGANIZATION_UID, Vr::UI, "2.25.4");
    axis.put_string(DIMENSION_DESCRIPTION_LABEL, Vr::LO, "segment");
    axis.put_tag(DIMENSION_INDEX_POINTER, REFERENCED_SEGMENT_NUMBER);
    axis.put_tag(FUNCTIONAL_GROUP_POINTER, SEGMENT_IDENTIFICATION_SEQUENCE);
    ds.put_sequence(DIMENSION_INDEX_SEQUENCE, vec![axis]);
    let out = ds
        .extract_frames(Simple(&[1, 3, 4]), "2.25.5", "Test")
        .unwrap();
    for (i, n, index) in [(0, 2, 1), (1, 2, 1), (2, 9, 2)] {
        let item = &out
            .functional_group(i, SEGMENT_IDENTIFICATION_SEQUENCE)
            .unwrap()
            .unwrap()[0];
        assert_eq!(item.get_u16(REFERENCED_SEGMENT_NUMBER), Some(n));
        let d = out.frame_dimensions(i).unwrap();
        assert_eq!(d[0].index, index);
        assert_eq!(d[0].label, Some("segment"));
    }
}

#[test]
fn invalid_contributors_rejected_before_output() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let mut item = Dataset::new();
    item.put_string(tag::MANUFACTURER, Vr::LO, "Scanner");
    for items in [vec![], vec![item.clone()], vec![Dataset::new()]] {
        ds.put_sequence(tag::CONTRIBUTING_EQUIPMENT_SEQUENCE, items);
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, &ds).unwrap();
        dicos::parse(bytes.as_slice()).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
        assert!(ds.extract_frames(Simple(&[1]), "2.25.7", "Test").is_err());
    }
}

const PROCESSING: dicos::CodedEntry<'static> = dicos::CodedEntry {
    value: dicos::CodeValue::Short("109102"),
    scheme: Some("DCM"),
    version: None,
    meaning: "Processing Equipment",
};

#[test]
fn contributing_equipment_round_trip_and_atomic_append() {
    use tag::*;
    for syntax in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut ds = instance("2.25.1", "1");
        ds.put_string(TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        assert!(ds.contributing_equipment().unwrap().is_empty());
        let mut device = Dataset::new();
        device.put_string(UNIQUE_DEVICE_IDENTIFIER, Vr::UT, "(01)12345678901231");
        ds.put_sequence(UDI_SEQUENCE, vec![device.clone()]);
        let first = ds
            .add_contributing_equipment("Example", &PROCESSING)
            .unwrap();
        first.put_string(DEVICE_UID, Vr::UI, "2.25.88");
        first.put_string(CONTRIBUTION_DESCRIPTION, Vr::ST, "Processed frames");
        first.put_sequence(UDI_SEQUENCE, vec![device]);
        first
            .set_date_time(
                CONTRIBUTION_DATE_TIME,
                dicos::DicomDateTime::parse("202606141230+0545").unwrap(),
            )
            .unwrap();
        first.put_string(DATE_OF_LAST_CALIBRATION, Vr::DA, "20260612");
        let before = ds.clone();
        for bad in ["", " ", "A\\B", &"X".repeat(65)] {
            assert!(ds.add_contributing_equipment(bad, &PROCESSING).is_err());
            assert_eq!(ds, before);
        }
        let invalid = dicos::CodedEntry {
            meaning: "",
            ..PROCESSING
        };
        assert!(ds.add_contributing_equipment("Example", &invalid).is_err());
        assert_eq!(ds, before);
        ds.add_contributing_equipment("Second", &PROCESSING)
            .unwrap();
        let parsed = checked(&ds);
        let history = parsed.contributing_equipment().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].get_string(DEVICE_UID), Some("2.25.88"));
        assert_eq!(
            history[0]
                .date_time(CONTRIBUTION_DATE_TIME)
                .unwrap()
                .unwrap()
                .offset_minutes,
            Some(345)
        );
        assert_eq!(history[1].get_string(MANUFACTURER), Some("Second"));
        ds.put_sequence(UDI_SEQUENCE, vec![Dataset::new()]);
        assert!(ds.validate_dicos_file().is_err());
    }
}

#[test]
fn contributor_codes_calibrations_and_operators() {
    use tag::*;
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let first = ds
        .add_contributing_equipment("Example", &PROCESSING)
        .unwrap()
        .clone();
    let code = first
        .get_sequence(PURPOSE_OF_REFERENCE_CODE_SEQUENCE)
        .unwrap()[0]
        .clone();
    let mut operator = Dataset::new();
    let mut id = Dataset::new();
    id.set_coded_entry(&dicos::CodedEntry {
        value: dicos::CodeValue::Short("01"),
        scheme: Some("99TEST"),
        version: None,
        meaning: "Family^Given",
    })
    .unwrap();
    operator.put_sequence(PERSON_IDENTIFICATION_CODE_SEQUENCE, vec![id]);
    operator.put_string(INSTITUTION_NAME, Vr::LO, "Example");
    let mut second = first.clone();
    second.put_string(OPERATORS_NAME, Vr::PN, "Family^Given\\Family^Other");
    second.put_sequence(
        OPERATOR_IDENTIFICATION_SEQUENCE,
        vec![operator.clone(), operator.clone()],
    );
    ds.put_sequence(
        CONTRIBUTING_EQUIPMENT_SEQUENCE,
        vec![first.clone(), second.clone()],
    );
    checked(&ds);
    let mut reject = |key, vr, value| {
        let mut bad = second.clone();
        bad.insert(Element::new(key, vr, value));
        ds.put_sequence(CONTRIBUTING_EQUIPMENT_SEQUENCE, vec![first.clone(), bad]);
        let before = ds.clone();
        assert!(ds
            .validate_dicos_file()
            .unwrap_err()
            .to_string()
            .contains("[1]"));
        assert!(ds.add_contributing_equipment("Third", &PROCESSING).is_err());
        assert_eq!(ds, before);
    };
    reject(MANUFACTURER, Vr::LO, Value::Str(" ".into()));
    reject(
        PURPOSE_OF_REFERENCE_CODE_SEQUENCE,
        Vr::SQ,
        Value::Sequence(vec![code.clone(), code]),
    );
    reject(
        PURPOSE_OF_REFERENCE_CODE_SEQUENCE,
        Vr::SQ,
        Value::Sequence(vec![Dataset::new()]),
    );
    reject(UDI_SEQUENCE, Vr::SQ, Value::Sequence(vec![Dataset::new()]));
    reject(
        DATE_OF_LAST_CALIBRATION,
        Vr::DA,
        Value::Str("20260612\\20260611".into()),
    );
    reject(
        OPERATOR_IDENTIFICATION_SEQUENCE,
        Vr::SQ,
        Value::Sequence(vec![operator.clone()]),
    );
    operator.remove(INSTITUTION_NAME);
    reject(
        OPERATOR_IDENTIFICATION_SEQUENCE,
        Vr::SQ,
        Value::Sequence(vec![operator.clone(), operator]),
    );
}

fn frame_step(n: u32) -> Dataset {
    use tag::*;
    let mut purpose = Dataset::new();
    purpose
        .set_coded_entry(&dicos::CodedEntry {
            value: dicos::CodeValue::Short("121322"),
            scheme: Some("DCM"),
            version: None,
            meaning: "Source image for image processing operation",
        })
        .unwrap();
    let mut source = Dataset::new();
    source
        .set_sop_reference(&dicos::SopReference {
            class_uid: DicosStorage::Ct.uid(),
            instance_uid: "2.25.333",
            frame_numbers: vec![n],
            segment_numbers: vec![],
        })
        .unwrap();
    source.put_sequence(PURPOSE_OF_REFERENCE_CODE_SEQUENCE, vec![purpose]);
    let mut code = Dataset::new();
    code.set_coded_entry(&dicos::CodedEntry {
        value: dicos::CodeValue::Short("113040"),
        scheme: Some("DCM"),
        version: None,
        meaning: "Lossy Compression",
    })
    .unwrap();
    let mut item = Dataset::new();
    item.put_sequence(DERIVATION_CODE_SEQUENCE, vec![code]);
    item.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![source]);
    item
}

#[test]
fn frame_derivations_follow_extracted_frames_and_preserve_dimensions() {
    use tag::*;
    let mut ds = image(transfer::DEFLATED_IMAGE_FRAME);
    assert_eq!(ds.frame_derivations(0).unwrap(), None);
    assert!(ds.frame_derivations(6).is_err());
    ds.set_frame_derivations(vec![vec![]; 6]).unwrap();
    assert_eq!(checked(&ds).frame_derivations(5).unwrap(), Some(&[][..]));
    let mut unknown = frame_step(1);
    unknown.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![]);
    ds.set_frame_derivations(vec![vec![unknown]; 6]).unwrap();
    let shared = checked(&ds);
    assert!(shared
        .get_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()[0]
        .contains(DERIVATION_IMAGE_SEQUENCE));
    assert!(shared.frame_derivations(2).unwrap().unwrap()[0]
        .source_image_references()
        .unwrap()
        .is_empty());

    let rows: Vec<_> = (1..=6)
        .map(|n| vec![frame_step(n), frame_step(n + 10)])
        .collect();
    ds.set_frame_derivations(rows.clone()).unwrap();
    let parsed = checked(&ds);
    let extracted = checked(
        &parsed
            .extract_frames(Simple(&[2, 4, 6]), "2.25.55", "Example")
            .unwrap(),
    );
    for (i, j) in [1, 3, 5].into_iter().enumerate() {
        let steps = extracted.frame_derivations(i).unwrap().unwrap();
        assert_eq!(steps, rows[j]);
        assert_eq!(
            steps[0].source_image_references().unwrap()[0].frame_numbers,
            [j as u32 + 1]
        );
        assert_eq!(
            extracted.frame_dimensions(i).unwrap(),
            parsed.frame_dimensions(j).unwrap()
        );
    }
    ds.set_frame_derivations(vec![vec![frame_step(3)]; 6])
        .unwrap();
    assert!(ds
        .get_sequence(PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()
        .iter()
        .all(|frame| !frame.contains(DERIVATION_IMAGE_SEQUENCE)));
    assert_eq!(
        checked(&ds).frame_dimensions(4).unwrap(),
        parsed.frame_dimensions(4).unwrap()
    );
}

#[test]
fn frame_derivations_validate_conditions_before_replacement() {
    use tag::*;
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let row = frame_step(1);
    ds.set_frame_derivations(vec![vec![row.clone()]; 6])
        .unwrap();
    let before = ds.clone();
    assert!(ds.set_frame_derivations(vec![vec![]; 5]).is_err());
    let mut no_purpose = row.clone();
    let mut source = no_purpose.get_sequence(SOURCE_IMAGE_SEQUENCE).unwrap()[0].clone();
    source.remove(PURPOSE_OF_REFERENCE_CODE_SEQUENCE);
    no_purpose.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![source]);
    let mut no_code = row.clone();
    no_code.remove(DERIVATION_CODE_SEQUENCE);
    let mut missing = row.clone();
    missing.remove(SOURCE_IMAGE_SEQUENCE);
    let mut bad_text = row.clone();
    bad_text.put_string(DERIVATION_DESCRIPTION, Vr::ST, "x".repeat(1025));
    for bad in [no_purpose.clone(), no_code, missing, bad_text] {
        let mut rows = vec![vec![row.clone()]; 6];
        rows[5] = vec![bad];
        assert!(ds.set_frame_derivations(rows).is_err());
        assert_eq!(ds, before);
    }

    no_purpose.remove(DERIVATION_CODE_SEQUENCE);
    for class in [
        "1.2.840.10008.5.1.4.1.1.2.2",
        "1.2.840.10008.5.1.4.1.1.4.4",
        "1.2.840.10008.5.1.4.1.1.128.1",
    ] {
        let mut legacy = Dataset::new();
        legacy.put_string(SOP_CLASS_UID, Vr::UI, class);
        legacy
            .set_frame_derivations(vec![vec![no_purpose.clone()]])
            .unwrap();
        legacy.validate_functional_groups().unwrap();
        assert_eq!(legacy.frame_derivations(0).unwrap().unwrap()[0], no_purpose);
    }
}

#[test]
fn cine_times_and_display_bounds_round_trip() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    assert!(ds.frame_times_ms().unwrap().is_none());
    assert_eq!(ds.display_frame_range().unwrap(), 0..6);
    ds.set_display_frame_range(1..5).unwrap();
    assert_eq!(ds.get_string(tag::START_TRIM), Some("2"));
    assert_eq!(ds.get_string(tag::STOP_TRIM), Some("5"));
    assert!(ds.set_display_frame_range(2..2).is_err());
    assert!(ds.set_display_frame_range(0..7).is_err());
    assert_eq!(ds.display_frame_range().unwrap(), 1..5);
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_LABEL_VECTOR);
    ds.put_string(tag::FRAME_LABEL_VECTOR, Vr::SH, r"A\B\C\D\E\F");
    let times = |ds: &Dataset| ds.frame_times_ms().unwrap().unwrap().collect::<Vec<_>>();
    ds.set_frame_time_ms(-2.5, 12.5).unwrap();
    let mut ds = checked(&ds);
    assert_eq!(ds.display_frame_range().unwrap(), 1..5);
    assert_eq!(times(&ds), [-2.5, 10., 22.5, 35., 47.5, 60.]);
    ds.set_frame_time_vector_ms(3., &[0., 5., 2., 4., 7., 1.])
        .unwrap();
    assert!(!ds.contains(tag::FRAME_TIME));
    let mut ds = checked(&ds);
    assert_eq!(times(&ds), [3., 8., 10., 14., 21., 22.]);
    assert_eq!(
        ds.get(tag::FRAME_INCREMENT_POINTER).unwrap().value,
        Value::Tags(vec![tag::FRAME_LABEL_VECTOR, tag::FRAME_TIME_VECTOR])
    );
    let clip = checked(
        &ds.extract_frames(Simple(&[1, 3, 4, 6]), "2.25.103", "Test")
            .unwrap(),
    );
    assert_eq!(times(&clip), [3., 10., 14., 22.]);
    assert_eq!(clip.display_frame_range().unwrap(), 1..3);
    ds.set_frame_time_ms(0., 10.).unwrap();
    assert!(!ds.contains(tag::FRAME_TIME_VECTOR));
    assert_eq!(times(&checked(&ds)), [0., 10., 20., 30., 40., 50.]);
    let mut one = instance("2.25.1", "1");
    one.set_frame_time_ms(5., 0.).unwrap();
    assert_eq!(times(&one), [5.]);
}

#[test]
fn malformed_cine_metadata_is_rejected_atomically() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_frame_time_ms(2., 10.).unwrap();
    let original = ds.clone();
    for interval in [-1., 0., f64::NAN, f64::INFINITY, 1e308] {
        assert!(ds.set_frame_time_ms(0., interval).is_err());
    }
    for increments in [
        &[0.][..],
        &[1.; 6],
        &[0., 1., 2., 3., -1., 2.],
        &[0., 1., 2., 3., 4., f64::NAN],
    ] {
        assert!(ds.set_frame_time_vector_ms(0., increments).is_err());
    }
    assert_eq!(ds, original);
    let reject = |ds: &Dataset| {
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, ds).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, ds).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
    };
    ds.put_tag(tag::FRAME_INCREMENT_POINTER, tag::FRAME_TIME_VECTOR);
    reject(&ds);
    for text in [r"1\1\1\1\1\1", r"0\1", r"0\1\1\1\1\1\1", r"0\1\\1\1\1"] {
        ds.put_string(tag::FRAME_TIME_VECTOR, Vr::DS, text);
        reject(&ds);
    }
    ds.put_string(tag::FRAME_TIME_VECTOR, Vr::DS, r"0\1\1\1\1\1");
    ds.insert(Element::new(
        tag::FRAME_INCREMENT_POINTER,
        Vr::AT,
        Value::Tags(vec![tag::FRAME_TIME, tag::FRAME_TIME_VECTOR]),
    ));
    reject(&ds);
    let mut ds = original;
    ds.put_string(tag::START_TRIM, Vr::IS, "3");
    for stop in ["0", "2", "7"] {
        ds.put_string(tag::STOP_TRIM, Vr::IS, stop);
        reject(&ds);
    }
}

#[test]
fn irregular_extraction_preserves_small_steps_with_large_delay() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.set_frame_time_ms(1e16, 0.25).unwrap();
    let clip = ds
        .extract_frames(Simple(&[1, 2, 5]), "2.25.103", "Test")
        .unwrap();
    assert_eq!(
        clip.get_strs(tag::FRAME_TIME_VECTOR).unwrap(),
        ["0", "0.25", "0.75"]
    );
}

#[test]
fn frame_pointer_api_keeps_repeated_and_partially_annotated_frames() {
    use dicos::FrameOfInterest;
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    let entries = [
        FrameOfInterest {
            index: 4,
            description: None,
            kind: Some("TRIGGER"),
        },
        FrameOfInterest {
            index: 0,
            description: Some("First"),
            kind: None,
        },
        FrameOfInterest {
            index: 4,
            description: Some("Second label"),
            kind: Some("CUSTOM"),
        },
    ];
    ds.set_representative_frame_index(Some(0)).unwrap();
    ds.set_frames_of_interest(&entries).unwrap();
    assert_eq!(ds.get_u16(tag::REPRESENTATIVE_FRAME_NUMBER), Some(1));
    assert_eq!(
        ds.get(tag::FRAME_NUMBERS_OF_INTEREST).unwrap().value,
        Value::U16s(vec![5, 1, 5])
    );
    let mut parsed = checked(&ds);
    assert_eq!(
        parsed.frames_of_interest().unwrap().collect::<Vec<_>>(),
        entries
    );
    let before = parsed.clone();
    for bad in [
        FrameOfInterest {
            index: 6,
            ..entries[0]
        },
        FrameOfInterest {
            description: Some(r"two\labels"),
            ..entries[0]
        },
        FrameOfInterest {
            kind: Some("invalid"),
            ..entries[0]
        },
    ] {
        assert!(parsed.set_frames_of_interest(&[entries[1], bad]).is_err());
    }
    assert!(parsed
        .set_representative_frame_index(Some(usize::MAX))
        .is_err());
    assert_eq!(parsed, before);
    parsed.set_frames_of_interest(&[]).unwrap();
    assert_eq!(parsed.representative_frame_index().unwrap(), Some(0));
    parsed.set_representative_frame_index(None).unwrap();
    for key in [
        tag::FRAME_NUMBERS_OF_INTEREST,
        tag::FRAME_OF_INTEREST_TYPE,
        tag::FRAME_OF_INTEREST_DESCRIPTION,
        tag::REPRESENTATIVE_FRAME_NUMBER,
    ] {
        assert!(!parsed.contains(key));
    }
}

#[test]
fn checked_reads_reject_inconsistent_frame_pointer_columns() {
    let mut ds = image(transfer::EXPLICIT_VR_LITTLE_ENDIAN);
    ds.insert(Element::new(
        tag::FRAME_NUMBERS_OF_INTEREST,
        Vr::US,
        Value::U16s(vec![1, 2]),
    ));
    for (key, vr) in [
        (tag::FRAME_OF_INTEREST_TYPE, Vr::CS),
        (tag::FRAME_OF_INTEREST_DESCRIPTION, Vr::LO),
    ] {
        for bad in ["ONE", r"ONE\TWO\THREE"] {
            ds.put_string(key, vr, bad);
            assert!(ds.frames_of_interest().is_err());
            let mut bytes = vec![];
            dicos::write(&mut bytes, &ds).unwrap();
            assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
        }
        ds.remove(key);
    }
    let mut ds = instance("2.25.1", "65536");
    ds.set_representative_frame_index(Some(65534)).unwrap();
    assert!(ds.set_representative_frame_index(Some(65535)).is_err());
    assert_eq!(ds.representative_frame_index().unwrap(), Some(65534));
}
