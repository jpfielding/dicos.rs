use dicos::{
    parse, parse_dataset, parse_dataset_with_warnings_and_limit, tag, transfer, write_dataset,
    Dataset, DicosError, DicosStorage, Element, GrayImage, ParseWarning, Tag, Value, Vr,
};

const LE: &str = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
const BE: &str = transfer::EXPLICIT_VR_BIG_ENDIAN;
const NATIVE: [&str; 4] = [
    LE,
    BE,
    transfer::IMPLICIT_VR_LITTLE_ENDIAN,
    transfer::DEFLATED_EXPLICIT_VR,
];

fn raw(ds: &Dataset, uid: &str) -> Vec<u8> {
    let mut bytes = vec![];
    assert_eq!(
        write_dataset(&mut bytes, ds, uid).unwrap(),
        bytes.len() as u64
    );
    bytes
}

#[test]
fn native_frames_and_nested_items() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.15", "2.25.16")
        .unwrap();
    let mut item = Dataset::new();
    item.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "Zürich");
    item.insert(Element::new(
        tag::SOURCE_POSITION,
        Vr::FL,
        Value::F32s(vec![1.25, -2.5, 0.]),
    ));
    item.put_tag(tag::DIMENSION_INDEX_POINTER, tag::SOURCE_POSITION);
    ds.put_sequence(tag::ROUTE_SEGMENT_SEQUENCE, vec![item]);
    for bits in [1, 8, 12, 16] {
        let max = u16::MAX >> (16 - bits);
        let frames = [
            GrayImage::from_data(3, 1, vec![max, 0, max]).unwrap(),
            GrayImage::new(3, 1, 0),
            GrayImage::new(3, 1, max),
        ];
        ds.set_gray_frames(&frames, bits, LE).unwrap();
        for uid in NATIVE {
            let bytes = raw(&ds, uid);
            assert!(parse(bytes.as_slice()).is_err());
            let (got, warnings) =
                parse_dataset_with_warnings_and_limit(bytes.as_slice(), uid, 1024).unwrap();
            assert!(warnings.is_empty(), "{uid} {bits} {warnings:?}");
            assert_eq!(got.transfer_syntax().uid(), uid);
            assert_eq!(got.dicos_storage(), Some(DicosStorage::Ct));
            assert_eq!(
                got.tags().filter(|t| t.is_group_0002()).collect::<Vec<_>>(),
                [tag::TRANSFER_SYNTAX_UID]
            );
            assert_eq!(
                got.get_sequence(tag::ROUTE_SEGMENT_SEQUENCE),
                ds.get_sequence(tag::ROUTE_SEGMENT_SEQUENCE)
            );
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(&got.gray_frame(i).unwrap(), frame, "{uid} {bits}");
            }
        }
    }
    assert_eq!(ds.transfer_syntax().uid(), LE);
    ds.validate_dicos_identity().unwrap();
}

#[test]
fn raw_float_and_big_endian_words() {
    let mut ds = Dataset::new();
    let bits = [0x8000000000000000, 0x7ff8000000000042, 1];
    ds.set_double_float_frames(&[
        GrayImage::from_data(3, 1, bits.map(f64::from_bits).to_vec()).unwrap(),
    ])
    .unwrap();
    for uid in NATIVE {
        let bytes = raw(&ds, uid);
        let parsed = parse_dataset(bytes.as_slice(), uid).unwrap();
        assert!(parsed
            .double_float_frame(0)
            .unwrap()
            .iter()
            .map(|v| v.to_bits())
            .eq(bits));
    }
    assert!(write_dataset(&mut Vec::new(), &ds, transfer::RLE_LOSSLESS).is_err());
    let mut ds = Dataset::new();
    let mut item = Dataset::new();
    item.put_u16(tag::ROWS, Vr::US, 0x1234);
    ds.insert(Element::new(
        Tag::new(0x0011, 0x1020),
        Vr::UN,
        Value::Sequence(vec![item]),
    ));
    for key in [tag::RED_PALETTE_COLOR_LUT_DATA, Tag::new(0x0066, 0x0023)] {
        ds.insert(Element::new(key, Vr::OW, Value::Bytes(vec![0x12, 0x34])));
    }
    let bytes = raw(&ds, BE);
    assert!(bytes
        .windows(10)
        .any(|s| s == [40, 0, 16, 0, 2, 0, 0, 0, 52, 18]));
    assert!(bytes
        .windows(14)
        .any(|s| s == [0, 40, 18, 1, 79, 87, 0, 0, 0, 0, 0, 2, 52, 18]));
    assert!(bytes.ends_with(&[18, 52]));
    let mut parsed = parse_dataset(bytes.as_slice(), BE).unwrap();
    parsed.remove(tag::TRANSFER_SYNTAX_UID);
    assert_eq!(parsed, ds);
}

#[test]
fn raw_encapsulation_preserves_tables_and_rejects_relabeling() {
    for uid in [
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        let frames = [GrayImage::new(31, 17, 231), GrayImage::new(31, 17, 115)];
        ds.set_gray_frames(&frames, 8, uid).unwrap();
        ds.set_extended_offsets().unwrap();
        let bytes = raw(&ds, uid);
        let got = parse_dataset(bytes.as_slice(), uid).unwrap();
        assert!(got.contains(tag::EXTENDED_OFFSET_TABLE));
        assert_eq!(got.gray_frame(1).unwrap(), frames[1]);
        assert!(parse_dataset(bytes.as_slice(), LE).is_err());
        for target in [LE, transfer::JPEG_BASELINE] {
            let mut out = vec![];
            assert!(write_dataset(&mut out, &ds, target).is_err());
            assert!(out.is_empty());
        }
    }
}

#[test]
fn raw_limits_warnings_and_boundaries() {
    let mut ds = Dataset::new();
    ds.set_gray_frames(&[GrayImage::new(16, 16, 42)], 16, LE)
        .unwrap();
    ds.put_u16(tag::ROWS, Vr::US, 17);
    for uid in NATIVE {
        let bytes = raw(&ds, uid);
        let (_, warnings) =
            parse_dataset_with_warnings_and_limit(bytes.as_slice(), uid, 512).unwrap();
        assert!(matches!(
            warnings.as_slice(),
            [ParseWarning::PixelCountMismatch {
                actual: 256,
                expected: 272
            }]
        ));
        assert!(matches!(
            parse_dataset_with_warnings_and_limit(bytes.as_slice(), uid, 511),
            Err(DicosError::LengthExceedsLimit {
                length: 512,
                limit: 511
            })
        ));
        assert!(parse_dataset(&bytes[..bytes.len() - 2], uid).is_err());
    }
    assert!(parse_dataset(&b"\x02\0\x10\0UI\x04\x001.2\0"[..], LE).is_err());
    assert!(parse_dataset(&[254, 255, 221, 224, 0, 0, 0, 0][..], LE).is_err());
    assert!(parse_dataset(&[][..], "1.2.3").is_err());
    assert!(write_dataset(&mut vec![], &ds, transfer::JPEG_BASELINE).is_err());
}

#[test]
fn explicit_unknown_restores_only_unambiguous_implicit_values() {
    let mut ds = Dataset::new();
    let mut child = Dataset::new();
    child.put_u16(tag::ROWS, Vr::US, 0x1234);
    let mut item = vec![0xfe, 0xff, 0x00, 0xe0];
    let data = raw(&child, transfer::IMPLICIT_VR_LITTLE_ENDIAN);
    item.extend((data.len() as u32).to_le_bytes());
    item.extend(data);
    let sequence = tag::REFERENCED_SERIES_SEQUENCE;
    let pointer = tag::FRAME_INCREMENT_POINTER;
    let unknown = Tag::new(0x7776, 0x9721);
    let ambiguous = Tag::new(0x0028, 0x0106);
    for (key, bytes) in [
        (sequence, item),
        (pointer, vec![0x18, 0, 0x63, 0x10]),
        (ambiguous, vec![1, 2]),
        (unknown, vec![1, 2]),
    ] {
        ds.insert(Element::new(key, Vr::UN, Value::Bytes(bytes)));
    }
    ds.put_u16(tag::ROWS, Vr::US, 0x3456);
    for syntax in [LE, BE] {
        let mut bytes = raw(&ds, syntax);
        let parsed = parse_dataset(bytes.as_slice(), syntax).unwrap();
        assert_eq!(
            parsed.get_sequence(sequence).unwrap()[0].get_u16(tag::ROWS),
            Some(0x1234)
        );
        assert_eq!(parsed.get(sequence).unwrap().vr, Vr::SQ);
        assert_eq!(parsed.get_tag(pointer), Some(tag::FRAME_TIME));
        assert_eq!(parsed.get_u16(tag::ROWS), Some(0x3456));
        for key in [ambiguous, unknown] {
            assert_eq!(parsed.get(key), ds.get(key));
        }
        bytes[4..6].copy_from_slice(b"ZZ");
        let future = parse_dataset(bytes.as_slice(), syntax).unwrap();
        assert_eq!(future.get(sequence), ds.get(sequence));
    }
}
