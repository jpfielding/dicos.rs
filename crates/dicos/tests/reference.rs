use dicos::{tag, transfer, Dataset, DicosStorage, Element, SopReference, Value, Vr};

fn target(class: DicosStorage) -> Dataset {
    let mut target = Dataset::new();
    target
        .set_dicos_identity(class, "2.25.11", "2.25.22")
        .unwrap();
    target
}

#[test]
fn all_dicos_classes_and_ordered_frame_references() {
    for class in DicosStorage::ALL {
        let target = target(class);
        let reference = SopReference::from_target(&target).unwrap();
        assert_eq!(reference.class_uid, class.uid());
        let mut item = Dataset::new();
        item.set_sop_reference(&reference).unwrap();
        item.sop_reference()
            .unwrap()
            .validate_target(&target)
            .unwrap();
    }
    let mut target = target(DicosStorage::Ct);
    target.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "5");
    let mut reference = SopReference::from_target(&target).unwrap();
    reference.frame_numbers = vec![5, 2, 1];
    let mut item = Dataset::new();
    item.put_sequence(
        tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE,
        vec![Dataset::new()],
    );
    item.set_sop_reference(&reference).unwrap();
    let mut ds = Dataset::new();
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::DEFLATED_EXPLICIT_VR,
    );
    ds.put_sequence(tag::SOURCE_IMAGE_SEQUENCE, vec![item]);
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    let mut item = parsed.get_sequence(tag::SOURCE_IMAGE_SEQUENCE).unwrap()[0].clone();
    assert_eq!(item.sop_reference().unwrap(), reference);
    reference.validate_target(&target).unwrap();
    for n in [0, i32::MAX as u32 + 1] {
        let mut bad = reference.clone();
        bad.frame_numbers.push(n);
        assert!(item.set_sop_reference(&bad).is_err());
        assert_eq!(item.sop_reference().unwrap(), reference);
    }
    reference.frame_numbers.clear();
    item.set_sop_reference(&reference).unwrap();
    assert!(!item.contains(tag::REFERENCED_FRAME_NUMBER));
    assert!(item.contains(tag::PURPOSE_OF_REFERENCE_CODE_SEQUENCE));
}

#[test]
fn segment_membership_uses_identifiers_not_item_positions() {
    let mut target = Dataset::new();
    target.put_string(tag::SOP_CLASS_UID, Vr::UI, "1.2.840.10008.5.1.4.1.1.66.4");
    target.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.41");
    let segment = |n| {
        let mut item = Dataset::new();
        item.put_u16(tag::SEGMENT_NUMBER, Vr::US, n);
        item
    };
    target.put_sequence(tag::SEGMENT_SEQUENCE, vec![segment(2), segment(1)]);
    let mut reference = SopReference::from_target(&target).unwrap();
    let mut item = Dataset::new();
    for numbers in [vec![1, 2], vec![2], vec![]] {
        reference.segment_numbers = numbers;
        item.set_sop_reference(&reference).unwrap();
        assert_eq!(item.sop_reference().unwrap(), reference);
        reference.validate_target(&target).unwrap();
    }
    assert!(!item.contains(tag::REFERENCED_SEGMENT_NUMBER));
    reference.segment_numbers = vec![3];
    assert!(reference.validate_target(&target).is_err());
    let mut other = target.clone();
    other.put_sequence(tag::SEGMENT_SEQUENCE, vec![segment(3), segment(3)]);
    assert!(reference.validate_target(&other).is_err());
}

#[test]
fn invalid_references_are_never_treated_as_whole_instances() {
    let target = target(DicosStorage::Ct);
    let mut reference = SopReference::from_target(&target).unwrap();
    let mut other = target.clone();
    other.put_string(tag::SOP_CLASS_UID, Vr::UI, DicosStorage::Ait3d.uid());
    assert!(reference.validate_target(&other).is_err());
    other = target.clone();
    other.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.33");
    assert!(reference.validate_target(&other).is_err());
    reference.frame_numbers = vec![2];
    assert!(reference.validate_target(&target).is_err());
    let mut item = Dataset::new();
    item.set_sop_reference(&reference).unwrap();
    for text in ["", "0", "-1", "2147483648", "0000000000001", "\t1"] {
        item.put_string(tag::REFERENCED_FRAME_NUMBER, Vr::IS, text);
        assert!(item.sop_reference().is_err());
    }
    item.put_string(tag::REFERENCED_FRAME_NUMBER, Vr::IS, " +01 ");
    item.sop_reference()
        .unwrap()
        .validate_target(&target)
        .unwrap();
    item.insert(Element::new(
        tag::REFERENCED_SEGMENT_NUMBER,
        Vr::IS,
        Value::Str("2".into()),
    ));
    assert!(item.sop_reference().is_err());
    item.remove(tag::REFERENCED_SEGMENT_NUMBER);
    item.put_string(tag::REFERENCED_SOP_INSTANCE_UID, Vr::UI, "1.02");
    assert!(item.sop_reference().is_err());
}

#[test]
fn common_references_group_whole_instances_across_studies() {
    use dicos::CommonInstanceReference;
    let mut image = target(DicosStorage::Ct);
    image.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.1");
    image.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.2");
    let first = CommonInstanceReference::from_target(&image).unwrap();
    first.validate_target(&image).unwrap();
    let second = CommonInstanceReference {
        instance_uid: "2.25.12",
        ..first
    };
    let series = CommonInstanceReference {
        series_uid: "2.25.3",
        instance_uid: "2.25.13",
        ..first
    };
    let other = CommonInstanceReference {
        study_uid: "2.25.4",
        series_uid: "2.25.5",
        instance_uid: "2.25.14",
        ..first
    };
    let sibling = CommonInstanceReference {
        series_uid: "2.25.6",
        instance_uid: "2.25.15",
        ..other
    };
    let mut ds = Dataset::new();
    ds.set_dicos_identity(
        DicosStorage::DigitalXRayForPresentation,
        "2.25.90",
        "2.25.91",
    )
    .unwrap();
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, first.study_uid);
    let mut source = Dataset::new();
    let mut selected = first.sop_reference();
    selected.frame_numbers.push(1);
    source.set_sop_reference(&selected).unwrap();
    ds.put_sequence(tag::SOURCE_IMAGE_SEQUENCE, vec![source]);
    ds.set_common_instance_references(&[other, series, second, sibling, first, second])
        .unwrap();
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        let mut bytes = vec![];
        if syntax == transfer::IMPLICIT_VR_LITTLE_ENDIAN {
            dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            dicos::write_dicos(&mut bytes, &ds).unwrap();
        }
        let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(
            parsed.common_instance_references().unwrap(),
            [second, first, series, other, sibling]
        );
        let local = parsed
            .get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
            .unwrap();
        assert_eq!(local.len(), 2);
        let instances = local[0]
            .get_sequence(tag::REFERENCED_INSTANCE_SEQUENCE)
            .unwrap();
        assert_eq!(instances.len(), 2);
        assert!(!instances[1].contains(tag::REFERENCED_FRAME_NUMBER));
        let external = parsed
            .get_sequence(tag::STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE)
            .unwrap();
        assert_eq!(external.len(), 1);
        assert_eq!(
            external[0]
                .get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            parsed.get_sequence(tag::SOURCE_IMAGE_SEQUENCE).unwrap()[0]
                .sop_reference()
                .unwrap(),
            selected
        );
    }
    ds.set_common_instance_references(&[other]).unwrap();
    assert!(!ds.contains(tag::REFERENCED_SERIES_SEQUENCE));
    ds.set_common_instance_references(&[first]).unwrap();
    assert!(!ds.contains(tag::STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE));
    ds.set_common_instance_references(&[]).unwrap();
    assert!(ds.common_instance_references().unwrap().is_empty());
    assert!(ds.contains(tag::SOURCE_IMAGE_SEQUENCE));
}

#[test]
fn common_reference_conflicts_and_malformed_sequences_are_detected() {
    use dicos::CommonInstanceReference;
    let mut image = target(DicosStorage::Ct);
    assert!(CommonInstanceReference::from_target(&image).is_err());
    image.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.1");
    image.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.2");
    let first = CommonInstanceReference::from_target(&image).unwrap();
    let mut ds = Dataset::new();
    assert!(ds.set_common_instance_references(&[first]).is_err());
    ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, first.study_uid);
    ds.set_common_instance_references(&[first]).unwrap();
    let original = ds.clone();
    for bad in [
        CommonInstanceReference {
            study_uid: "2.25.3",
            instance_uid: "2.25.12",
            ..first
        },
        CommonInstanceReference {
            series_uid: "2.25.3",
            ..first
        },
        CommonInstanceReference {
            class_uid: DicosStorage::Ait2d.uid(),
            ..first
        },
        CommonInstanceReference {
            series_uid: first.study_uid,
            instance_uid: "2.25.12",
            ..first
        },
        CommonInstanceReference {
            instance_uid: "2.25.03",
            ..first
        },
    ] {
        assert!(bad.validate_target(&image).is_err());
        assert!(ds.set_common_instance_references(&[first, bad]).is_err());
        assert_eq!(ds, original);
    }
    let local = tag::REFERENCED_SERIES_SEQUENCE;
    let external = tag::STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE;
    ds.put_sequence(external, vec![original.clone()]);
    assert!(ds.common_instance_references().is_err());
    ds.remove(external);
    ds.put_string(local, Vr::LO, "");
    assert!(ds.common_instance_references().is_err());
    ds.put_sequence(local, vec![]);
    assert!(ds.common_instance_references().is_err());
    let mut item = Dataset::new();
    item.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, first.series_uid);
    for children in [vec![], vec![Dataset::new()]] {
        item.put_sequence(tag::REFERENCED_INSTANCE_SEQUENCE, children);
        ds.put_sequence(local, vec![item.clone()]);
        assert!(ds.common_instance_references().is_err());
    }
}

#[test]
fn checked_source_images_require_referenced_identifiers() {
    let mut ds = target(DicosStorage::Ct);
    let mut wrong = Dataset::new();
    wrong.put_string(tag::SOP_CLASS_UID, Vr::UI, DicosStorage::Ct.uid());
    wrong.put_string(tag::SOP_INSTANCE_UID, Vr::UI, "2.25.44");
    for items in [vec![wrong], vec![]] {
        ds.put_sequence(tag::SOURCE_IMAGE_SEQUENCE, items);
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, &ds).unwrap();
        dicos::parse(bytes.as_slice()).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
    }
}

#[test]
fn source_selectors_orientation_and_codes() {
    use tag::*;
    let original = target(DicosStorage::Ct);
    let mut item = Dataset::new();
    item.set_sop_reference(&SopReference::from_target(&original).unwrap())
        .unwrap();
    item.put_string(REFERENCED_FRAME_NUMBER, Vr::IS, r"3\1");
    item.put_string(SPATIAL_LOCATIONS_PRESERVED, Vr::CS, "REORIENTED_ONLY");
    let mut ds = target(DicosStorage::Ct);
    ds.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![item.clone()]);
    assert!(ds.source_image_references().is_err());
    item.put_string(PATIENT_ORIENTATION, Vr::CS, r"L\P");
    ds.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![item.clone()]);
    assert_eq!(
        ds.source_image_references().unwrap()[0].frame_numbers,
        [3, 1]
    );
    for text in ["", "1\\", "1\\0", "1\\\\3"] {
        item.put_string(REFERENCED_FRAME_NUMBER, Vr::IS, text);
        ds.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![item.clone()]);
        assert!(ds.source_image_references().is_err(), "{text}");
    }
    item.remove(REFERENCED_FRAME_NUMBER);
    item.put_sequence(PURPOSE_OF_REFERENCE_CODE_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(SOURCE_IMAGE_SEQUENCE, vec![item]);
    assert!(ds.validate_dicos_file().is_err());
    ds.remove(SOURCE_IMAGE_SEQUENCE);
    ds.put_sequence(DERIVATION_CODE_SEQUENCE, vec![Dataset::new()]);
    assert!(ds.validate_dicos_file().is_err());
}

#[test]
fn lossy_derivation_preserves_history_and_is_atomic() {
    use tag::*;
    let mut ds = target(DicosStorage::Ct);
    ds.put_string(IMAGE_TYPE, Vr::CS, r"ORIGINAL\SECONDARY\\VENDOR");
    ds.put_string(INSTANCE_CREATION_DATE, Vr::DA, "20251201");
    ds.put_string(STUDY_INSTANCE_UID, Vr::UI, "2.25.33");
    assert!(ds.record_lossy_derivation("2.25.44").is_err());
    ds.put_string(LOSSY_IMAGE_COMPRESSION, Vr::CS, "01");
    let initial = ds.clone();
    ds.record_lossy_derivation("2.25.44").unwrap();
    assert!(!ds.contains(INSTANCE_CREATION_DATE));
    assert_eq!(
        ds.get_strs(IMAGE_TYPE).unwrap(),
        ["DERIVED", "SECONDARY", "", "VENDOR"]
    );
    assert_eq!(
        ds.get_string(MEDIA_STORAGE_SOP_INSTANCE_UID),
        Some("2.25.44")
    );
    ds.validate_dicos_file().unwrap();
    let first = ds.clone();
    for uid in [
        "2.25.11",
        "2.25.22",
        "2.25.33",
        "2.25.44",
        "1.02",
        DicosStorage::Ct.uid(),
    ] {
        assert!(ds.record_lossy_derivation(uid).is_err());
        assert_eq!(ds, first);
    }
    for (key, vr, text) in [
        (IMAGE_TYPE, Vr::CS, "ORIGINAL"),
        (MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::UI, "2.25.55"),
    ] {
        let mut bad = ds.clone();
        bad.put_string(key, vr, text);
        let before = bad.clone();
        assert!(bad.record_lossy_derivation("2.25.66").is_err());
        assert_eq!(bad, before);
    }
    ds.record_lossy_derivation("2.25.55").unwrap();
    let mut bytes = Vec::new();
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    let sources = parsed.source_image_references().unwrap();
    assert_eq!(sources.len(), 2);
    sources[0].validate_target(&initial).unwrap();
    sources[1].validate_target(&first).unwrap();
    let codes = parsed.get_sequence(DERIVATION_CODE_SEQUENCE).unwrap();
    assert_eq!(codes.len(), 2);
    for code in codes {
        assert_eq!(
            code.coded_entry().unwrap().value,
            dicos::CodeValue::Short("113040")
        );
    }
}

#[test]
fn malformed_frame_derivations_fail_checked_io() {
    use tag::*;
    let mut ds = target(DicosStorage::Ct);
    ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "2");
    ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
    let mut missing = Dataset::new();
    missing.put_sequence(DERIVATION_IMAGE_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(
        PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![Dataset::new(), missing],
    );
    let mut bytes = Vec::new();
    assert!(dicos::write_dicos(&mut bytes, &ds).is_err());
    assert!(bytes.is_empty());
    dicos::write(&mut bytes, &ds).unwrap();
    dicos::parse(bytes.as_slice()).unwrap();
    assert!(dicos::parse_dicos(bytes.as_slice()).is_err());
}
