use dicos::{
    parse, parse_with_limit, tag, transfer, write, Dataset, DicosError, Element, GrayImage,
    RgbImage, Value, Vr,
};

fn encode(ds: &Dataset) -> Vec<u8> {
    let mut file = Vec::new();
    assert_eq!(write(&mut file, ds).unwrap(), file.len() as u64);
    file
}

#[test]
fn ieee_bits_and_frame_boundaries() {
    let first = [0x7fc01234, 0x80000000, 0xff800000, 0x00000001];
    let second = [
        0x7ff8000000004321,
        0x8000000000000000,
        0x7ff0000000000000,
        1,
    ];
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        let mut ds = Dataset::new();
        ds.set_float_frames(&[
            GrayImage::new(2, 2, 1.25),
            GrayImage::from_data(2, 2, first.map(f32::from_bits).to_vec()).unwrap(),
        ])
        .unwrap();
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        let file = encode(&ds);
        let mut parsed = parse(file.as_slice()).unwrap();
        assert_eq!(parsed.float_frame(0).unwrap(), [1.25; 4]);
        assert!(parsed
            .float_frame(1)
            .unwrap()
            .iter()
            .map(|v| v.to_bits())
            .eq(first));
        assert!(parsed.float_frame(usize::MAX).is_err());
        assert!(parsed.double_float_frame(0).is_err());
        assert!(matches!(
            parse_with_limit(file.as_slice(), 30),
            Err(DicosError::LengthExceedsLimit { length: 32, .. })
        ));
        parsed
            .set_double_float_frames(&[GrayImage::from_data(
                2,
                2,
                second.map(f64::from_bits).to_vec(),
            )
            .unwrap()])
            .unwrap();
        parsed.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        let parsed = parse(encode(&parsed).as_slice()).unwrap();
        assert!(parsed
            .double_float_frame(0)
            .unwrap()
            .iter()
            .map(|v| v.to_bits())
            .eq(second));
        assert!(!parsed.contains(tag::FLOAT_PIXEL_DATA));
        assert!(parsed.double_float_frame(1).is_err());
    }
}

#[test]
fn implicit_little_and_explicit_big_endian() {
    for big in [false, true] {
        let uid = if big {
            transfer::EXPLICIT_VR_BIG_ENDIAN
        } else {
            transfer::IMPLICIT_VR_LITTLE_ENDIAN
        };
        let mut file = vec![0; 128];
        file.extend_from_slice(b"DICM\x02\0\x10\0UI");
        file.extend_from_slice(&(uid.len().next_multiple_of(2) as u16).to_le_bytes());
        file.extend_from_slice(uid.as_bytes());
        if file.len() % 2 != 0 {
            file.push(0);
        }
        let word = |n: u16| {
            if big {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        let mut element = |key: dicos::Tag, vr: &[u8], value: &[u8]| {
            file.extend_from_slice(&word(key.group));
            file.extend_from_slice(&word(key.element));
            if big {
                file.extend_from_slice(vr);
                if vr == b"OD" {
                    file.extend_from_slice(&[0; 4]);
                }
                file.extend_from_slice(&word(value.len() as u16));
            } else {
                file.extend_from_slice(&(value.len() as u32).to_le_bytes());
            }
            file.extend_from_slice(value);
        };
        element(tag::SAMPLES_PER_PIXEL, b"US", &word(1));
        element(tag::PHOTOMETRIC_INTERPRETATION, b"CS", b"MONOCHROME2 ");
        element(tag::ROWS, b"US", &word(1));
        element(tag::COLUMNS, b"US", &word(1));
        element(tag::BITS_ALLOCATED, b"US", &word(64));
        let expected = -123.456_f64;
        let value = if big {
            expected.to_be_bytes()
        } else {
            expected.to_le_bytes()
        };
        element(tag::DOUBLE_FLOAT_PIXEL_DATA, b"OD", &value);
        let ds = parse(file.as_slice()).unwrap();
        assert_eq!(ds.double_float_frame(0).unwrap(), [expected]);
        let rewritten = encode(&ds);
        assert!(rewritten.ends_with(&expected.to_le_bytes()));
        assert_eq!(
            parse(rewritten.as_slice())
                .unwrap()
                .double_float_frame(0)
                .unwrap(),
            [expected]
        );
    }
}

#[test]
fn setters_are_atomic_and_clear_incompatible_tags() {
    let mut ds = Dataset::new();
    let rgb = RgbImage::new(1, 1, [1, 2, 3]);
    ds.set_rgb_frames(
        std::slice::from_ref(&rgb),
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let before = ds.clone();
    assert!(ds.set_float_frames(&[]).is_err());
    assert!(ds
        .set_float_frames(&[GrayImage::new(1, 2, 0.), GrayImage::new(2, 1, 0.)])
        .is_err());
    assert_eq!(ds, before);
    ds.set_float_frames(&[GrayImage::new(1, 1, 3.)]).unwrap();
    for key in [
        tag::PIXEL_DATA,
        tag::BITS_STORED,
        tag::HIGH_BIT,
        tag::PIXEL_REPRESENTATION,
        tag::PLANAR_CONFIGURATION,
    ] {
        assert!(!ds.contains(key));
    }
    assert_eq!(
        parse(encode(&ds).as_slice())
            .unwrap()
            .float_frame(0)
            .unwrap(),
        [3.]
    );
    ds.set_rgb_frames(&[rgb], 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert_eq!(ds, before);
}

#[test]
fn reject_invalid_storage_and_malformed_payloads() {
    let mut ds = Dataset::new();
    ds.set_float_frames(&[GrayImage::new(1, 1, 0.)]).unwrap();
    for elem in [
        Element::new(tag::HIGH_BIT, Vr::US, Value::U16(31)),
        Element::new(tag::DOUBLE_FLOAT_PIXEL_DATA, Vr::OD, Value::F64s(vec![0.])),
        Element::new(tag::PIXEL_DATA, Vr::OW, Value::Bytes(vec![0; 2])),
        Element::new(
            tag::PIXEL_DATA_PROVIDER_URL,
            Vr::UR,
            Value::Str("external".into()),
        ),
        Element::new(tag::NUMBER_OF_FRAMES, Vr::IS, Value::Str("2".into())),
        Element::new(
            tag::TRANSFER_SYNTAX_UID,
            Vr::UI,
            Value::Str(transfer::RLE_LOSSLESS.into()),
        ),
    ] {
        let mut bad = ds.clone();
        bad.insert(elem);
        let mut file = Vec::new();
        assert!(write(&mut file, &bad).is_err());
        assert!(file.is_empty());
        assert!(bad.float_frame(0).is_err());
    }
    let mut file = encode(&ds);
    let vl = file.len() - 8;
    for size in [0u32, 2, 8, u32::MAX] {
        file[vl..vl + 4].copy_from_slice(&size.to_le_bytes());
        assert!(parse(file.as_slice()).is_err());
    }
}
