use dicos::{tag, Dataset, DicosError, DicosStorage, Element, Tag, Value, Vr};

// PS3.6 Table 6-1 grouped by VR, minimum VM and whether VM is open-ended.
// Keep this independent of the dictionary used by the reader.
#[test]
fn registered_group_roundtrip() {
    let groups: &[(Vr, usize, bool, &[u16])] = &[
        (
            Vr::CS,
            1,
            false,
            &[
                0x0001, 0x0002, 0x1008, 0x1009, 0x1012, 0x1014, 0x1015, 0x1020, 0x1024, 0x1027,
                0x1028, 0x1031, 0x1039, 0x103A, 0x1042, 0x1044, 0x1046, 0x1048, 0x1056, 0x1059,
                0x1067, 0x106D, 0x106E, 0x1070, 0x107C,
            ],
        ),
        (
            Vr::SQ,
            1,
            false,
            &[
                0x0004, 0x1001, 0x100A, 0x1011, 0x1037, 0x1038, 0x1045, 0x1047, 0x1064, 0x106F,
                0x1071, 0x1072, 0x1076, 0x1077, 0x1079, 0x107B, 0x107D,
            ],
        ),
        (
            Vr::FL,
            3,
            false,
            &[
                0x1004, 0x1005, 0x101B, 0x101C, 0x1043, 0x1060, 0x1061, 0x107A,
            ],
        ),
        (Vr::OB, 1, false, &[0x1006, 0x106C]),
        (
            Vr::SH,
            1,
            false,
            &[
                0x1007, 0x101A, 0x101E, 0x101F, 0x102A, 0x1052, 0x1054, 0x1055, 0x1058,
            ],
        ),
        (Vr::US, 1, false, &[0x1010, 0x1033, 0x1034]),
        (Vr::LT, 1, false, &[0x1013, 0x1068]),
        (
            Vr::FL,
            1,
            false,
            &[0x1016, 0x1017, 0x1018, 0x1019, 0x1023, 0x1062, 0x1069],
        ),
        (Vr::FL, 6, true, &[0x101D]),
        (Vr::CS, 1, true, &[0x1021]),
        (Vr::DT, 1, false, &[0x1025, 0x1026, 0x102B, 0x1041]),
        (Vr::LO, 1, true, &[0x1029]),
        (Vr::LO, 1, false, &[0x1051, 0x1053]),
        (Vr::FD, 1, false, &[0x1073]),
        (Vr::DS, 1, false, &[0x1075]),
        (Vr::ST, 1, false, &[0x1078]),
        (Vr::DS, 6, false, &[0x107E]),
    ];
    let mut ds = Dataset::new();
    for &(vr, min, open, elements) in groups {
        for &element in elements {
            let tag = Tag::new(0x4010, element);
            assert!(!tag.name().is_empty(), "{tag}");
            let value = |n| match vr {
                Vr::US => Value::U16s(vec![1; n]),
                Vr::FL => Value::F32s(vec![1.25; n]),
                Vr::FD => Value::F64s(vec![1.25; n]),
                Vr::OB => Value::Bytes(vec![0, 1, 2, 3]),
                Vr::SQ => Value::Sequence(vec![Dataset::new(), Dataset::new()]),
                _ => Value::Strings(vec![
                    match vr {
                        Vr::DT => "20240229164703.123456+0530",
                        Vr::DS => "-1.45E+2",
                        _ => "TEST",
                    }
                    .to_owned();
                    n
                ]),
            };
            let mut single = Dataset::new();
            single.insert(Element::new(tag, Vr::UN, Value::Bytes(vec![])));
            assert!(single.validate_dicos_attributes().is_err(), "{tag}");
            if !matches!(vr, Vr::OB | Vr::SQ) {
                single.insert(Element::new(tag, vr, value(min + 1)));
                assert_eq!(single.validate_dicos_attributes().is_ok(), open, "{tag}");
                if min > 1 {
                    single.insert(Element::new(tag, vr, value(min - 1)));
                    assert!(single.validate_dicos_attributes().is_err(), "{tag}");
                }
            }
            assert_eq!(tag.dicos_vr(), Some(vr));
            ds.put_dicos_attribute(tag, value(min)).unwrap();
            assert_eq!(ds.get(tag).unwrap().vr, vr);
        }
    }
    assert_eq!(ds.iter().count(), 86);
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    ds.validate_dicos_attributes().unwrap();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.iter().filter(|e| e.tag.group == 0x4010).count(), 86);
    parsed.validate_dicos_attributes().unwrap();

    bytes.clear();
    dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
    let implicit = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(
        implicit.validate_dicos_identity().unwrap(),
        DicosStorage::Ct
    );
    implicit.validate_dicos_attributes().unwrap();
    for elem in parsed.iter().filter(|e| e.tag.group == 0x4010) {
        assert_eq!(implicit.get(elem.tag), Some(elem));
    }

    // Independent implicit-VR file with zero-length elements. The reader
    // must recover all 86 VRs from their addresses alone.
    let mut implicit = vec![0; 128];
    implicit.extend_from_slice(b"DICM\x02\x00\x00\x00UL\x04\x00\x1a\x00\x00\x00");
    implicit.extend_from_slice(b"\x02\x00\x10\x00UI\x12\x001.2.840.10008.1.2\0");
    for tag in ds.tags().filter(|t| t.group == 0x4010) {
        implicit.extend_from_slice(&tag.group.to_le_bytes());
        implicit.extend_from_slice(&tag.element.to_le_bytes());
        implicit.extend_from_slice(&0u32.to_le_bytes());
    }
    let implicit = dicos::parse(implicit.as_slice()).unwrap();
    for elem in ds.iter().filter(|e| e.tag.group == 0x4010) {
        assert_eq!(implicit.get(elem.tag).unwrap().vr, elem.vr, "{}", elem.tag);
    }
    implicit.validate_dicos_attributes().unwrap();
}

#[test]
fn nested_errors_report_item_and_tag_without_exposing_values() {
    let mut item = Dataset::new();
    item.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "too long for this field");
    let mut parent = Dataset::new();
    parent.put_sequence(tag::ROUTE_SEGMENT_SEQUENCE, vec![Dataset::new(), item]);
    let mut ds = Dataset::new();
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![parent]);
    let DicosError::InvalidValue {
        group,
        element,
        reason,
    } = ds.validate_dicos_attributes().unwrap_err()
    else {
        panic!()
    };
    assert_eq!(Tag::new(group, element), tag::ROUTE_SEGMENT_ID);
    assert!(reason.contains("(5200,9229)[0]/(4010,100A)[1]/RouteSegmentID"));
    assert!(!reason.contains("too long"));
}

#[test]
fn strings_and_empty_fields() {
    let mut ds = Dataset::new();
    ds.put_string(tag::PRCS_TO_RCS_ORIENTATION, Vr::DS, r"1\0\0\0\1\0");
    ds.put_string(tag::ABORT_REASON, Vr::CS, r"FIRST\SECOND");
    ds.put_string(tag::OOI_TYPE_DESCRIPTOR, Vr::LT, "one\\two\nthree");
    ds.put_string(tag::DICOS_VERSION, Vr::CS, r"\");
    ds.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "é".repeat(16));
    ds.insert(Element::new(tag::OOI_SIZE, Vr::FL, Value::Bytes(vec![])));
    ds.put_string(Tag::new(0x4010, 0xfffe), Vr::LO, "unknown");
    ds.validate_dicos_attributes().unwrap();
    for (tag, vr, s) in [
        (tag::ROUTE_SEGMENT_ID, Vr::SH, "a\tb"),
        (tag::ROUTE_SEGMENT_ID, Vr::SH, r"a\b"),
        (tag::DICOS_VERSION, Vr::CS, "lowercase"),
        (tag::IMAGE_SCALE_REPRESENTATION, Vr::DS, "NaN"),
        (tag::IMAGE_SCALE_REPRESENTATION, Vr::DS, "1 0"),
        (tag::PRCS_TO_RCS_ORIENTATION, Vr::DS, r"1\0\0"),
    ] {
        let mut bad = ds.clone();
        bad.put_string(tag, vr, s);
        assert!(bad.validate_dicos_attributes().is_err(), "{tag}");
    }
    ds.put_u16(tag::MASS, Vr::FL, 4);
    assert!(ds.validate_dicos_attributes().is_err());
}

#[test]
fn datetime_precision_offsets_and_calendar() {
    let mut ds = Dataset::new();
    let mut valid = |s: &str| {
        ds.put_string(tag::ROUTE_SEGMENT_START_TIME, Vr::DT, s);
        ds.validate_dicos_attributes().is_ok()
    };
    for s in [
        "2026",
        "2007-0500",
        "20000229",
        "202606+1400",
        "202603041201-1200",
        "20161231235960.1+0000",
    ] {
        assert!(valid(s), "{s}");
    }
    for s in [
        "202",
        "19000229",
        "202600",
        "20260431",
        "2026010124",
        "202601011160",
        "20260101115961",
        "20260101115959 +0100",
        "20260101115959.1 -0330",
        "2026-0000",
        "2026+1401",
        "2026-1201",
        "2026+1160",
        "2026+400",
        "2026.5",
        "20260101115959.",
        "20260101115959.1234567",
        "2026🦀",
    ] {
        assert!(!valid(s), "{s}");
    }
}

#[test]
fn legacy_collision_remains_readable() {
    let mut ds = Dataset::new();
    ds.put_string(tag::legacy::ALARM_DECISION, Vr::CS, "TEST");
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get_string(tag::legacy::ALARM_DECISION), Some("TEST"));
    assert!(matches!(
        parsed.validate_dicos_attributes(),
        Err(DicosError::InvalidValue {
            group: 0x4010,
            element: 0x100a,
            ..
        })
    ));
}

#[test]
fn checked_updates_are_atomic_and_scoped_to_the_new_value() {
    let mut ds = Dataset::new();
    ds.put_string(tag::ROUTE_ID, Vr::SH, "unrelated invalid value");
    for (key, vr) in [
        (tag::EXTENDED_CODE_MEANING, Vr::LT),
        (tag::EXTENDED_CODE_VALUE, Vr::LO),
    ] {
        ds.put_dicos_attribute(key, Value::Str("text".into()))
            .unwrap();
        assert_eq!(ds.get(key).unwrap().vr, vr);
    }
    ds.put_dicos_attribute(
        tag::DETECTOR_GEOMETRY_SEQUENCE,
        Value::Sequence(vec![Dataset::new()]),
    )
    .unwrap();
    let before = ds.clone();
    let mut item = Dataset::new();
    item.insert(Element::new(
        tag::SOURCE_POSITION,
        Vr::FL,
        Value::F32s(vec![1., 2.]),
    ));
    let err = ds
        .put_dicos_attribute(tag::DETECTOR_GEOMETRY_SEQUENCE, Value::Sequence(vec![item]))
        .unwrap_err();
    assert!(err.to_string().contains("(4010,0004)[0]/SourcePosition"));
    for key in [tag::ROWS, Tag::new(0x4010, 0xffff)] {
        assert_eq!(key.dicos_vr(), None);
        assert!(ds.put_dicos_attribute(key, Value::U16(5)).is_err());
    }
    assert!(ds
        .put_dicos_attribute(tag::EXTENDED_CODE_VALUE, Value::F64(1.))
        .is_err());
    assert_eq!(ds, before);
}

#[test]
fn numeric_attributes_work_before_and_after_wire_normalization() {
    use dicos::transfer;
    let mut ds = Dataset::new();
    assert_eq!(ds.image_scale_representation().unwrap(), None);
    assert_eq!(ds.prcs_to_rcs_orientation().unwrap(), None);
    let orientation = [1., 0., 0., 0., 1., 0.];
    ds.set_prcs_to_rcs_orientation(orientation).unwrap();
    ds.set_image_scale_representation(1.25e-25).unwrap();
    for (key, value) in [
        (tag::SOURCE_POSITION, Value::F32s(vec![1., 2., 3.])),
        (tag::BELT_HEIGHT, Value::F32s(vec![1.5])),
        (tag::SNR_THRESHOLD, Value::F64s(vec![3.25])),
        (tag::NUMBER_OF_TOTAL_OBJECTS, Value::U16s(vec![3])),
        (
            tag::DETECTOR_CALIBRATION_DATA,
            Value::Bytes(vec![0, 255, 1, 2]),
        ),
    ] {
        ds.put_dicos_attribute(key, value).unwrap();
    }
    let check = |ds: &Dataset| {
        ds.validate_dicos_attributes().unwrap();
        assert_eq!(ds.prcs_to_rcs_orientation().unwrap(), Some(orientation));
        assert_eq!(ds.image_scale_representation().unwrap(), Some(1.25e-25));
        assert_eq!(ds.get_f32(tag::SOURCE_POSITION), None);
        assert_eq!(
            ds.get_f32s(tag::SOURCE_POSITION),
            Some([1., 2., 3.].as_slice())
        );
        assert_eq!(ds.get_f32(tag::BELT_HEIGHT), Some(1.5));
        assert_eq!(ds.get_f32s(tag::BELT_HEIGHT), Some([1.5].as_slice()));
        assert_eq!(ds.get_f64(tag::BELT_HEIGHT), Some(1.5));
        assert_eq!(ds.get_f64(tag::SNR_THRESHOLD), Some(3.25));
        assert_eq!(ds.get_u16(tag::NUMBER_OF_TOTAL_OBJECTS), Some(3));
        assert_eq!(
            ds.get_bytes(tag::DETECTOR_CALIBRATION_DATA),
            Some([0, 255, 1, 2].as_slice())
        );
    };
    check(&ds);
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        check(&dicos::parse_dataset(bytes.as_slice(), uid).unwrap());
    }
    assert!(ds.set_image_scale_representation(f64::NAN).is_err());
    assert!(ds.set_prcs_to_rcs_orientation([f64::INFINITY; 6]).is_err());
    check(&ds);
    ds.put_string(tag::PRCS_TO_RCS_ORIENTATION, Vr::DS, r"1\0\0\0\1\0");
    assert_eq!(ds.prcs_to_rcs_orientation().unwrap(), Some(orientation));
    ds.put_string(tag::PRCS_TO_RCS_ORIENTATION, Vr::DS, r"1\0");
    assert!(ds.prcs_to_rcs_orientation().is_err());
    ds.put_string(tag::IMAGE_SCALE_REPRESENTATION, Vr::DS, "1e999");
    assert!(ds.image_scale_representation().is_err());
}

#[test]
fn shared_dictionary_resolves_fixed_length_items_and_signed_values() {
    use dicos::{parse_dataset, transfer::IMPLICIT_VR_LITTLE_ENDIAN as IMPLICIT};
    // A defined-length (0048,021A) sequence has no undefined-length hint.
    let bytes = [
        0x28, 0, 3, 1, 2, 0, 0, 0, 1, 0, 0x48, 0, 0x1a, 2, 20, 0, 0, 0, 0xfe, 0xff, 0, 0xe0, 12, 0,
        0, 0, 0x48, 0, 0x1e, 2, 4, 0, 0, 0, 1, 2, 3, 4, 0x60, 0, 4, 0x30, 2, 0, 0, 0, 0xfe, 0xff,
    ];
    let ds = parse_dataset(bytes.as_slice(), IMPLICIT).unwrap();
    let seq = Tag::new(0x48, 0x021a);
    let histogram = Tag::new(0x60, 0x3004);
    assert_eq!(seq.name(), "PlanePositionSlideSequence");
    let item = &ds.get_sequence(seq).unwrap()[0];
    assert_eq!(
        item.get(Tag::new(0x48, 0x021e)).unwrap().value,
        Value::I32(0x04030201)
    );
    assert_eq!(ds.get(histogram).unwrap().value, Value::I16(-2));
    assert_eq!(histogram.implicit_vr(false), Some(Vr::US));
    assert_eq!(histogram.implicit_vr(true), Some(Vr::SS));
    let mut bad = ds.clone();
    bad.put_u16(histogram, Vr::US, 4);
    let mut out = Vec::new();
    assert!(dicos::write_implicit_vr(&mut out, &bad).is_err());
    assert!(out.is_empty());
    let mut bytes = Vec::new();
    dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get(seq), ds.get(seq));
    assert_eq!(parsed.get(histogram), ds.get(histogram));
}

#[test]
fn registry_patterns_do_not_shadow_private_or_exact_addresses() {
    assert_eq!(Tag::new(0x28, 0x0400).name(), "TransformLabel");
    assert_eq!(Tag::new(0x28, 0x0420).name(), "RowsForNthOrderCoefficients");
    assert_eq!(Tag::new(0x501e, 0x200c).name(), "AudioSampleData");
    assert_eq!(Tag::new(0x601e, 0x3000).implicit_vr(false), Some(Vr::OW));
    assert_eq!(Tag::new(0x6001, 0x0010).implicit_vr(false), Some(Vr::LO));
    for key in [
        Tag::new(0x5001, 0x200c),
        Tag::new(0x6020, 0x3000),
        Tag::new(0x6001, 0x3000),
        Tag::new(0x7f01, 0x3000),
        tag::SERIES_ENERGY,
    ] {
        assert_eq!(key.name(), "");
        assert_eq!(key.implicit_vr(false), None);
    }
}

#[test]
fn registry_counts_cover_ranges_steps_and_alternative_vrs() {
    let file = Tag::new(4, 0x1500).value_multiplicity(Vr::CS).unwrap();
    assert!(file.allows(1) && file.allows(8) && !file.allows(9));
    let triples = tag::CALCULATED_FRAME_LIST
        .value_multiplicity(Vr::UL)
        .unwrap();
    assert_eq!(triples.to_string(), "3-3n");
    assert!(!triples.allows(0) && triples.allows(6) && !triples.allows(7));
    assert_eq!(
        tag::LUT_DATA
            .value_multiplicity(Vr::US)
            .unwrap()
            .to_string(),
        "1-n"
    );
    assert_eq!(
        tag::LUT_DATA
            .value_multiplicity(Vr::OW)
            .unwrap()
            .to_string(),
        "1"
    );
    assert_eq!(tag::LUT_DATA.value_multiplicity(Vr::FD), None);
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    let key = Tag::new(0x0040, 0xa13a);
    ds.put_string(key, Vr::DT, r"20240229\20240301");
    ds.validate_dicos_file().unwrap();
    ds.put_string(key, Vr::DT, r"20240229\20240230");
    assert!(ds.validate_dicos_file().is_err());
}

#[test]
fn implicit_pixel_words_use_later_local_or_inherited_representation() {
    let mut ds = Dataset::new();
    let signed = Element::new(tag::ZERO_VELOCITY_PIXEL_VALUE, Vr::SS, Value::I16(-5));
    ds.insert(signed.clone());
    ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    let mut inherited = Dataset::new();
    inherited.insert(signed.clone());
    let mut local = Dataset::new();
    local.put_u16(tag::ZERO_VELOCITY_PIXEL_VALUE, Vr::US, 65531);
    local.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
    ds.put_sequence(tag::US_IMAGE_DESCRIPTION_SEQUENCE, vec![inherited, local]);
    let mut bytes = vec![];
    dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get(tag::ZERO_VELOCITY_PIXEL_VALUE), Some(&signed));
    assert_eq!(
        parsed.get(tag::US_IMAGE_DESCRIPTION_SEQUENCE),
        ds.get(tag::US_IMAGE_DESCRIPTION_SEQUENCE)
    );
}

#[test]
fn standard_selector_values_roundtrip_all_vrs() {
    use Vr::*;
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.45", "2.25.46")
        .unwrap();
    // PS3.6 Selector values each have a single assigned representation.
    for (element, vr, text) in [
        (0x5e, AE, "SCANNER"),
        (0x5f, AS, r"001D\012W\003M\099Y"),
        (0x61, DA, "20240229"),
        (0x62, CS, r"ONE\TWO"),
        (0x63, DT, "20240101120000-0400"),
        (0x64, IS, r"-2147483648\+2147483647"),
        (0x66, LO, "A label"),
        (0x68, LT, r"a\b"),
        (0x6a, PN, "Family^Given^^Dr^Jr=山田^太郎=やまだ^たろう"),
        (0x6b, TM, "122500.123456"),
        (0x6c, SH, "Label"),
        (0x6e, ST, "Two\nlines"),
        (0x6f, UC, r"one\two"),
        (0x70, UT, "one\\two\nthree"),
        (0x71, UR, "../files/a%20b?frame=1#top"),
        (0x72, DS, r"-1.2E+3\0.5"),
        (0x7f, UI, r"2.25.123\2.25.456"),
    ] {
        ds.put_string(Tag::new(0x72, element), vr, text);
    }
    for (element, vr, value) in [
        (0x60, AT, Value::Tags(vec![tag::ROWS, tag::COLUMNS])),
        (0x65, OB, Value::Bytes(vec![1, 2])),
        (0x67, OF, Value::F32s(vec![0., 1.])),
        (0x69, OW, Value::U16s(vec![0, 1])),
        (0x6d, UN, Value::Bytes(vec![1, 2])),
        (0x73, OD, Value::F64s(vec![1., 2.])),
        (0x74, FD, Value::F64s(vec![1., 2.])),
        (0x75, OL, Value::U32s(vec![1, 2])),
        (0x76, FL, Value::F32s(vec![1., 2.])),
        (0x78, UL, Value::U32s(vec![1, 2])),
        (0x7a, US, Value::U16s(vec![1, 2])),
        (0x7c, SL, Value::I32s(vec![-1, 2])),
        (0x7e, SS, Value::I16s(vec![-1, 2])),
        (0x80, SQ, Value::Sequence(vec![Dataset::new()])),
        (0x81, OV, Value::U64s(vec![1, 2])),
        (0x82, SV, Value::I64s(vec![-1, 2])),
        (0x83, UV, Value::U64s(vec![1, 2])),
    ] {
        ds.insert(Element::new(Tag::new(0x72, element), vr, value));
    }
    ds.validate_standard_attributes().unwrap();
    for implicit in [false, true] {
        let mut bytes = Vec::new();
        if implicit {
            dicos::write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            dicos::write_dicos(&mut bytes, &ds).unwrap();
        }
        let read = dicos::parse_dicos(bytes.as_slice()).unwrap();
        for e in ds.iter().filter(|e| e.tag.group == 0x72) {
            assert_eq!(read.get(e.tag).unwrap().vr, e.vr);
        }
        assert_eq!(
            read.get_string(Tag::new(0x72, 0x70)),
            Some("one\\two\nthree")
        );
        assert_eq!(
            read.get_string(Tag::new(0x72, 0x6a)),
            ds.get_string(Tag::new(0x72, 0x6a))
        );
    }
}

#[test]
fn checked_shared_attributes_reject_wrong_types_and_multiplicities() {
    for bad in [
        Element::new(tag::ROWS, Vr::UL, Value::U32(10)),
        Element::new(tag::ROWS, Vr::US, Value::I16(10)),
        Element::new(tag::ROWS, Vr::US, Value::U16s(vec![1, 2])),
        Element::new(tag::PIXEL_SPACING, Vr::DS, Value::Str("1".into())),
        Element::new(tag::FRAME_INCREMENT_POINTER, Vr::AT, Value::U32(1)),
        Element::new(tag::PATIENT_AGE, Vr::AS, Value::Str("001H".into())),
        Element::new(tag::PATIENT_NAME, Vr::PN, Value::Str("a^b^c^d^e^f".into())),
        Element::new(tag::PATIENT_NAME, Vr::PN, Value::Str("a=b=c=d".into())),
        Element::new(tag::PATIENT_NAME, Vr::PN, Value::Str("山".repeat(65))),
        Element::new(
            tag::INSTANCE_NUMBER,
            Vr::IS,
            Value::Str("2147483648".into()),
        ),
        Element::new(
            tag::STUDY_INSTANCE_UID,
            Vr::UI,
            Value::Str("2.25.01".into()),
        ),
        Element::new(Tag::new(0x72, 0x71), Vr::UR, Value::Str("a%0z".into())),
        Element::new(Tag::new(0x72, 0x5e), Vr::AE, Value::Str("   ".into())),
        Element::new(Tag::new(0x72, 0x6f), Vr::UC, Value::Str("a\tb".into())),
    ] {
        let mut item = Dataset::new();
        let key = bad.tag;
        item.insert(bad);
        let mut ds = Dataset::new();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.put_sequence(tag::REFERENCED_SERIES_SEQUENCE, vec![item]);
        ds.validate_dicos_attributes().unwrap();
        let err = ds.validate_standard_attributes().unwrap_err();
        assert!(err.to_string().contains("(0008,1115)[0]"), "{key} {err}");
        let mut bytes = vec![];
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err(), "{key}");
        assert!(bytes.is_empty());
    }
}

#[test]
fn wire_text_checks_precede_padding_removal() {
    for (key, vr, text, bad) in [
        (tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.12", b' '),
        (tag::PATIENT_ID, Vr::LO, "abc", 0),
        (tag::INSTANCE_NUMBER, Vr::IS, "123", 0),
    ] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.put_string(key, vr, text);
        let mut file = Vec::new();
        dicos::write_dicos(&mut file, &ds).unwrap();
        let start = file
            .windows(text.len() + 1)
            .rposition(|w| w.starts_with(text.as_bytes()))
            .unwrap();
        file[start + text.len()] = bad;
        assert!(dicos::parse_dicos(file.as_slice()).is_err(), "{key}");
        assert_eq!(
            dicos::parse(file.as_slice()).unwrap().get_string(key),
            Some(text)
        );
    }
}
