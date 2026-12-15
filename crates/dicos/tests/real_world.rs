use dicos::{
    parse_dataset, tag, transfer::*, write_dataset, CodeValue, CodedEntry, Dataset, Element,
    GrayImage, RealWorldMapping, RealWorldTransform, Value, Vr,
};

fn linear() -> RealWorldMapping<'static> {
    RealWorldMapping {
        label: "Length",
        explanation: "Measured length",
        units: CodedEntry {
            value: CodeValue::Short("mm"),
            scheme: Some("UCUM"),
            version: None,
            meaning: "millimeter",
        },
        quantity_definition: &[],
        range: -1.0..=1.0,
        transform: RealWorldTransform::Linear {
            slope: 2.0,
            intercept: 0.25,
        },
    }
}

fn signed() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_signed_gray_frames(
        &[GrayImage::from_data(5, 1, vec![-2, -1, 0, 1, 2]).unwrap()],
        12,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds
}

const SYNTAXES: [&str; 3] = [
    EXPLICIT_VR_LITTLE_ENDIAN,
    IMPLICIT_VR_LITTLE_ENDIAN,
    EXPLICIT_VR_BIG_ENDIAN,
];

fn roundtrip(ds: &Dataset, uid: &str) -> Dataset {
    let mut bytes = vec![];
    write_dataset(&mut bytes, ds, uid).unwrap();
    parse_dataset(&bytes[..], uid).unwrap()
}

#[test]
fn overlapping_ranges_ignore_modality_and_preserve_units() {
    let mut ds = signed();
    ds.put_string(tag::RESCALE_SLOPE, Vr::DS, "99");
    ds.put_string(tag::RESCALE_INTERCEPT, Vr::DS, "10");
    let lut = RealWorldMapping {
        label: "Other",
        transform: RealWorldTransform::Lut(&[9., 5., -1.]),
        ..linear()
    };
    let alternatives = [linear(), lut];
    ds.set_real_world_mappings(&alternatives).unwrap();
    for uid in SYNTAXES {
        let r = roundtrip(&ds, uid);
        assert_eq!(r.real_world_mappings(0).unwrap(), alternatives);
        for (i, expected) in [[-1.75, 0.25, 2.25], [9., 5., -1.]].iter().enumerate() {
            let img = r.real_world_frame(0, i).unwrap();
            assert!(img.data()[0].is_nan() && img.data()[4].is_nan());
            assert_eq!(&img.data()[1..4], expected);
        }
        assert!(r.real_world_frame(0, 2).is_err());
        assert!(r.real_world_frame(1, 0).is_err());
    }
}

#[test]
fn full_signed_table_survives_short_explicit_length_limit() {
    let mut ds = signed();
    let values: Vec<_> = (0..65536).map(|v| f64::from(v) * 0.25).collect();
    let mappings = [RealWorldMapping {
        range: -32768.0..=32767.0,
        transform: RealWorldTransform::Lut(&values),
        ..linear()
    }];
    ds.set_frame_real_world_mappings(&[&mappings]).unwrap();
    for uid in SYNTAXES {
        let mut bytes = vec![];
        write_dataset(&mut bytes, &ds, uid).unwrap();
        if uid != IMPLICIT_VR_LITTLE_ENDIAN {
            let marker = if uid == EXPLICIT_VR_BIG_ENDIAN {
                b"\0\x40\x92\x12UN"
            } else {
                b"\x40\0\x12\x92UN"
            };
            let offset = bytes.windows(6).position(|b| b == marker).unwrap();
            assert_eq!(&bytes[offset + 20..offset + 28], &0.25f64.to_le_bytes());
        }
        let r = parse_dataset(&bytes[..], uid).unwrap();
        assert_eq!(r.real_world_mappings(0).unwrap(), mappings);
        assert_eq!(
            r.real_world_frame(0, 0).unwrap().data(),
            &values[32766..32771]
        );
    }
}

#[test]
fn frame_specific_and_shared_float_maps() {
    let mut ds = Dataset::new();
    let image = GrayImage::from_data(3, 1, vec![-0.5, 0.75, f64::NAN]).unwrap();
    ds.set_double_float_frames(&[image.clone(), image]).unwrap();
    let a = [linear()];
    let b = [RealWorldMapping {
        range: 0.5..=0.75,
        ..linear()
    }];
    ds.set_frame_real_world_mappings(&[&a, &a]).unwrap();
    assert!(!ds.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE));
    ds.set_frame_real_world_mappings(&[&a, &b]).unwrap();
    assert!(ds.set_real_world_mappings(&a).is_err());
    for uid in SYNTAXES {
        let mut r = roundtrip(&ds, uid);
        assert_eq!(r.real_world_frame(0, 0).unwrap().data()[0], -0.75);
        let image = r.real_world_frame(1, 0).unwrap();
        assert!(image.data()[0].is_nan() && image.data()[2].is_nan());
        assert_eq!(image.data()[1], 1.75);
        r.set_frame_real_world_mappings(&[&b, &b]).unwrap();
        assert_eq!(r.real_world_mappings(0).unwrap(), b);
    }
}

#[test]
fn implicit_float_integer_bounds_are_signed() {
    let mut ds = Dataset::new();
    ds.set_float_frames(&[GrayImage::new(1, 1, -1.0)]).unwrap();
    ds.set_real_world_mappings(&[linear()]).unwrap();
    let mut item = ds
        .get_sequence(tag::REAL_WORLD_VALUE_MAPPING_SEQUENCE)
        .unwrap()[0]
        .clone();
    item.remove(tag::DOUBLE_FLOAT_REAL_WORLD_VALUE_FIRST_VALUE_MAPPED);
    item.remove(tag::DOUBLE_FLOAT_REAL_WORLD_VALUE_LAST_VALUE_MAPPED);
    item.insert(Element::new(
        tag::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
        Vr::SS,
        Value::I16(-1),
    ));
    item.insert(Element::new(
        tag::REAL_WORLD_VALUE_LAST_VALUE_MAPPED,
        Vr::SS,
        Value::I16(1),
    ));
    ds.put_sequence(tag::REAL_WORLD_VALUE_MAPPING_SEQUENCE, vec![item]);
    let mut outer = Dataset::new();
    outer
        .set_gray_frames(&[GrayImage::new(1, 1, 0)], 8, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    let mut nested = ds.clone();
    nested.remove(tag::TRANSFER_SYNTAX_UID);
    outer.put_sequence(tag::REFERENCED_SERIES_SEQUENCE, vec![nested]);
    let parsed = roundtrip(&outer, IMPLICIT_VR_LITTLE_ENDIAN);
    let child = &parsed
        .get_sequence(tag::REFERENCED_SERIES_SEQUENCE)
        .unwrap()[0];
    assert_eq!(child.real_world_mappings(0).unwrap(), [linear()]);
    let parsed = roundtrip(&ds, IMPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(parsed.real_world_mappings(0).unwrap(), [linear()]);
    assert_eq!(parsed.real_world_frame(0, 0).unwrap().data(), &[-1.75]);
}

#[test]
fn invalid_replacements_are_atomic() {
    let mut ds = signed();
    ds.set_frame_real_world_mappings(&[&[linear()]]).unwrap();
    let before = ds.clone();
    for bad in [
        RealWorldMapping {
            label: "",
            ..linear()
        },
        RealWorldMapping {
            range: 0.25..=2.,
            ..linear()
        },
        RealWorldMapping {
            range: -1.0..=f64::INFINITY,
            ..linear()
        },
        RealWorldMapping {
            transform: RealWorldTransform::Lut(&[1.]),
            ..linear()
        },
    ] {
        assert!(ds.set_frame_real_world_mappings(&[&[bad]]).is_err());
        assert_eq!(ds, before);
    }
    assert!(ds.set_frame_real_world_mappings(&[&[]]).is_err());
    assert_eq!(ds, before);
}

#[test]
fn malformed_input_does_not_silently_choose_a_mapping() {
    let key = tag::REAL_WORLD_VALUE_MAPPING_SEQUENCE;
    let mut ds = signed();
    assert!(ds.real_world_mappings(0).unwrap().is_empty());
    ds.set_real_world_mappings(&[linear()]).unwrap();
    let item = ds.get_sequence(key).unwrap()[0].clone();
    for missing in [
        tag::REAL_WORLD_VALUE_INTERCEPT,
        tag::LUT_LABEL,
        tag::MEASUREMENT_UNITS_CODE_SEQUENCE,
        tag::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
    ] {
        let mut bad = item.clone();
        bad.remove(missing);
        ds.put_sequence(key, vec![bad]);
        assert!(ds.real_world_frame(0, 0).is_err());
    }
    let mut both = item.clone();
    both.insert(Element::new(
        tag::REAL_WORLD_VALUE_LUT_DATA,
        Vr::FD,
        Value::F64s(vec![1., 2., 3.]),
    ));
    ds.put_sequence(key, vec![both]);
    assert!(ds.real_world_mappings(0).is_err());
    let mut shared = Dataset::new();
    shared.put_sequence(key, vec![item.clone()]);
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    ds.put_sequence(key, vec![item]);
    assert!(ds.real_world_mappings(0).is_err());
}

#[test]
fn one_entry_table_with_unsigned_compressed_pixels() {
    for uid in [
        DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "rle")]
        RLE_LOSSLESS,
        #[cfg(feature = "jpegls")]
        JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpegli")]
        JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpeg2k")]
        JPEG_2000_LOSSLESS,
        #[cfg(feature = "htj2k")]
        HTJ2K_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_gray_frames(&[GrayImage::new(32, 32, u16::MAX)], 16, uid)
            .unwrap();
        let mut quantity = Dataset::new();
        quantity.put_string(tag::CODE_MEANING, Vr::LO, "Example");
        let mappings = [RealWorldMapping {
            range: 65535.0..=65535.0,
            transform: RealWorldTransform::Lut(&[12.5]),
            quantity_definition: &[quantity],
            ..linear()
        }];
        ds.set_frame_real_world_mappings(&[&mappings]).unwrap();
        let mut bytes = vec![];
        dicos::write(&mut bytes, &ds).unwrap();
        let parsed = dicos::parse(&bytes[..]).unwrap();
        assert_eq!(parsed.real_world_mappings(0).unwrap(), mappings);
        assert_eq!(
            parsed.real_world_frame(0, 0).unwrap(),
            GrayImage::new(32, 32, 12.5),
            "{uid}"
        );
    }
}
