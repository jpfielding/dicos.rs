use dicos::{
    parse_dataset, parse_dicos, parse_dicos_with_limit, tag, transfer::*, write_dataset,
    write_dicos, Dataset, DicosError, DicosStorage, Element, Tag, Value, Vr,
};

fn file() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.13", "2.25.14")
        .unwrap();
    ds
}

fn body(ds: &Dataset, uid: &str) -> Vec<u8> {
    let mut buf = vec![];
    assert_eq!(write_dataset(&mut buf, ds, uid).unwrap(), buf.len() as u64);
    buf
}

#[test]
fn polygon_crosses_explicit_length_boundary() {
    for n in [16383, 16384] {
        let mut ds = Dataset::new();
        let key = tag::BOUNDING_POLYGON;
        let floats: Vec<_> = (0..n).map(|i| i as f32 - 23.5).collect();
        ds.put_dicos_attribute(key, Value::F32s(floats.clone()))
            .unwrap();
        for uid in [
            EXPLICIT_VR_LITTLE_ENDIAN,
            EXPLICIT_VR_BIG_ENDIAN,
            IMPLICIT_VR_LITTLE_ENDIAN,
        ] {
            let encoded = body(&ds, uid);
            let big = uid == EXPLICIT_VR_BIG_ENDIAN;
            let implicit = uid == IMPLICIT_VR_LITTLE_ENDIAN;
            let long = n == 16384;
            let start = if implicit {
                assert_eq!(&encoded[4..8], &((n * 4) as u32).to_le_bytes());
                8
            } else if long {
                let len = if big {
                    65536u32.to_be_bytes()
                } else {
                    65536u32.to_le_bytes()
                };
                assert_eq!(&encoded[4..8], b"UN\0\0");
                assert_eq!(&encoded[8..12], &len);
                12
            } else {
                assert_eq!(&encoded[4..6], b"FL");
                assert_eq!(&encoded[6..8], if big { b"\xff\xfc" } else { b"\xfc\xff" });
                8
            };
            let first = if big && !long {
                floats[0].to_be_bytes()
            } else {
                floats[0].to_le_bytes()
            };
            assert_eq!(&encoded[start..start + 4], &first);
            let parsed = parse_dataset(encoded.as_slice(), uid).unwrap();
            assert_eq!(parsed.get(key), ds.get(key));
            assert_eq!(body(&parsed, uid), encoded);
        }
    }
}

#[test]
fn text_boundary_uses_encoded_and_padded_byte_count() {
    // 32767 single-character values plus delimiters occupy 65533 bytes.
    // One extra byte fits. A second byte requires UN and a trailing space.
    for (extra, vr, size) in [(0, b"CS", 65534), (1, b"CS", 65534), (2, b"UN", 65536)] {
        let mut values = vec!["A".to_owned(); 32767];
        values[0].push_str(&"B".repeat(extra));
        let mut ds = Dataset::new();
        ds.put_dicos_attribute(tag::ABORT_REASON, Value::Strings(values))
            .unwrap();
        let encoded = body(&ds, EXPLICIT_VR_LITTLE_ENDIAN);
        assert_eq!(&encoded[4..6], vr);
        assert_eq!(encoded.len(), size + if size == 65536 { 12 } else { 8 });
        assert_eq!(encoded.last(), Some(if extra == 1 { &b'A' } else { &b' ' }));
        let read = parse_dataset(&encoded[..], EXPLICIT_VR_LITTLE_ENDIAN).unwrap();
        assert_eq!(read.get(tag::ABORT_REASON), ds.get(tag::ABORT_REASON));
    }
}

#[test]
fn nested_dicos_text_uses_inherited_character_set() {
    let key = tag::THREAT_DETECTION_ALGORITHM_AND_VERSION;
    let mut child = Dataset::new();
    child
        .put_dicos_attribute(key, Value::Strings(vec!["é".repeat(32); 1024]))
        .unwrap();
    let mut ds = file();
    ds.put_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE, vec![child]);
    // Same characters encoded in one or two bytes.
    for (charset, wire) in [("ISO_IR 100", b"LO"), ("ISO_IR 192", b"UN")] {
        ds.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, charset);
        let mut encoded = vec![];
        write_dicos(&mut encoded, &ds).unwrap();
        let pos = encoded
            .windows(4)
            .position(|w| w == b"\x10\x40\x29\x10")
            .unwrap();
        assert_eq!(&encoded[pos + 4..pos + 6], wire);
        let parsed = parse_dicos(&encoded[..]).unwrap();
        assert_eq!(
            parsed.get_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE),
            ds.get_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE)
        );
    }
}

#[test]
fn checked_numeric_roundtrip_obeys_allocation_limit() {
    let mut ds = file();
    ds.put_dicos_attribute(tag::BOUNDING_POLYGON, Value::F32s(vec![0.125; 16384]))
        .unwrap();
    let mut bytes = vec![];
    write_dicos(&mut bytes, &ds).unwrap();
    assert!(matches!(
        parse_dicos_with_limit(&bytes[..], 65534),
        Err(DicosError::LengthExceedsLimit { length: 65536, .. })
    ));
    let read = parse_dicos_with_limit(&bytes[..], 65536).unwrap();
    assert_eq!(
        read.get(tag::BOUNDING_POLYGON),
        ds.get(tag::BOUNDING_POLYGON)
    );
    // Wrong FL alignment in a long, even-length UN value.
    let at = bytes
        .windows(6)
        .position(|b| b == b"\x10\x40\x1d\x10UN")
        .unwrap();
    bytes[at + 8..at + 12].copy_from_slice(&65538u32.to_le_bytes());
    bytes.extend([0, 0]);
    assert!(parse_dicos(&bytes[..]).is_err());
}

#[test]
fn oversized_attributes_and_opaque_values_survive_transcoding() {
    let mut ds = Dataset::new();
    ds.insert(Element::new(
        tag::FRAME_INCREMENT_POINTER,
        Vr::AT,
        Value::Tags(vec![tag::COLUMNS; 16384]),
    ));
    let opaque = Tag::new(0x7776, 0x1234);
    ds.insert(Element::new(opaque, Vr::UN, Value::Bytes(vec![17; 65536])));
    let mut read = ds.clone();
    for uid in [
        EXPLICIT_VR_BIG_ENDIAN,
        IMPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
        EXPLICIT_VR_LITTLE_ENDIAN,
    ] {
        read = parse_dataset(&body(&read, uid)[..], uid).unwrap();
        for key in [tag::FRAME_INCREMENT_POINTER, opaque] {
            assert_eq!(read.get(key), ds.get(key));
        }
    }
}

#[test]
fn dimension_values_can_exceed_short_ul_length() {
    let mut ds = Dataset::new();
    let dimensions: Vec<_> = (1..=16384)
        .map(|n| {
            dicos::DimensionIndex::new(
                "2.25.123",
                Tag::new(0x7776, n),
                Some(tag::FRAME_CONTENT_SEQUENCE),
                &[1],
            )
        })
        .collect();
    ds.set_frame_dimensions(&dimensions).unwrap();
    let uid = EXPLICIT_VR_BIG_ENDIAN;
    let parsed = parse_dataset(&body(&ds, uid)[..], uid).unwrap();
    assert_eq!(parsed.frame_dimensions(0).unwrap().len(), dimensions.len());
}

#[test]
fn bulk_words_preserve_bits_and_singleton_arrays() {
    let points = Tag::new(0x0066, 0x0016);
    let doubles = Tag::new(0x0066, 0x0022);
    let indices = Tag::new(0x0066, 0x0040);
    let words = Tag::new(0x0072, 0x0081);
    let signed = Tag::new(0x0072, 0x0082);
    let unsigned = Tag::new(0x0072, 0x0083);
    let single = [0x7fc01234, 0x80000000, 1];
    let double = [0x7ff8000000001234, 0xfff0000000000000, 1];
    let mut ds = Dataset::new();
    for (key, vr, value) in [
        (
            points,
            Vr::OF,
            Value::F32s(single.map(f32::from_bits).to_vec()),
        ),
        (
            doubles,
            Vr::OD,
            Value::F64s(double.map(f64::from_bits).to_vec()),
        ),
        (indices, Vr::OL, Value::U32s(vec![0x12345678])),
        (words, Vr::OV, Value::U64s(vec![0x0102030405060708])),
        (signed, Vr::SV, Value::I64s(vec![i64::MIN, i64::MAX])),
        (unsigned, Vr::UV, Value::U64(u64::MAX)),
    ] {
        ds.insert(Element::new(key, vr, value));
    }
    for uid in [
        EXPLICIT_VR_LITTLE_ENDIAN,
        EXPLICIT_VR_BIG_ENDIAN,
        IMPLICIT_VR_LITTLE_ENDIAN,
        DEFLATED_EXPLICIT_VR,
    ] {
        let bytes = body(&ds, uid);
        if uid == EXPLICIT_VR_BIG_ENDIAN {
            assert_eq!(&bytes[12..16], &single[0].to_be_bytes());
            assert_eq!(&bytes[36..44], &double[0].to_be_bytes());
            assert_eq!(&bytes[72..76], &0x12345678u32.to_be_bytes());
            assert_eq!(&bytes[88..96], &0x0102030405060708u64.to_be_bytes());
        }
        let parsed = parse_dataset(bytes.as_slice(), uid).unwrap();
        assert!(parsed
            .get_f32s(points)
            .unwrap()
            .iter()
            .map(|x| x.to_bits())
            .eq(single));
        assert!(parsed
            .get_f64s(doubles)
            .unwrap()
            .iter()
            .map(|x| x.to_bits())
            .eq(double));
        assert_eq!(parsed.get(indices), ds.get(indices));
        assert_eq!(parsed.get(words), ds.get(words));
        assert_eq!(parsed.get_u64(words), Some(0x0102030405060708));
        assert_eq!(parsed.get_i64s(signed).unwrap(), [i64::MIN, i64::MAX]);
        assert_eq!(parsed.get_i64(signed), None);
        assert_eq!(parsed.get_u64s(unsigned).unwrap(), [u64::MAX]);
        assert_eq!(body(&parsed, uid), bytes);
    }
}

#[test]
fn checked_files_distinguish_bulk_words_from_multiple_scalars() {
    let key = Tag::new(0x0066, 0x0040);
    let mut ds = file();
    ds.insert(Element::new(key, Vr::OL, Value::U32s(vec![1, 2, 3])));
    let mut bytes = vec![];
    write_dicos(&mut bytes, &ds).unwrap();
    assert_eq!(parse_dicos(bytes.as_slice()).unwrap().get(key), ds.get(key));

    for (key, vr, value) in [
        (key, Vr::UL, Value::U32(1)),
        (key, Vr::OL, Value::Bytes(vec![1, 2])),
        (key, Vr::OL, Value::F32s(vec![1.0])),
        (Tag::new(0x0008, 0x040c), Vr::UV, Value::U64s(vec![1, 2])),
    ] {
        let mut bad = file();
        bad.insert(Element::new(key, vr, value));
        let mut out = vec![];
        assert!(write_dicos(&mut out, &bad).is_err());
        assert!(out.is_empty());
    }

    ds.insert(Element::new(key, Vr::OL, Value::Bytes(vec![1, 2])));
    let mut out = vec![];
    dicos::write(&mut out, &ds).unwrap();
    assert!(parse_dicos(out.as_slice()).is_err());
    assert_eq!(
        dicos::parse(out.as_slice())
            .unwrap()
            .get_bytes(key)
            .unwrap(),
        [1, 2]
    );
}

#[test]
fn cine_vector_crosses_short_explicit_length() {
    let mut ds = file();
    let mut increments = vec![12.5; 14_000];
    increments[0] = 0.;
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, increments.len().to_string());
    ds.set_frame_time_vector_ms(1.25, &increments).unwrap();
    let mut bytes = vec![];
    write_dicos(&mut bytes, &ds).unwrap();
    assert!(bytes.windows(6).any(|w| w == b"\x18\x00\x65\x10UN"));
    let parsed = parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.get(tag::FRAME_TIME_VECTOR).unwrap().vr, Vr::DS);
    let times = parsed.frame_times_ms().unwrap().unwrap();
    assert_eq!(times.len(), 14_000);
    assert_eq!(times.last(), Some(1.25 + 13_999. * 12.5));
}
