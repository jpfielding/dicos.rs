use dicos::{
    parse, parse_dicos, parse_dicos_with_limit, tag, transfer, write, write_dicos,
    write_implicit_vr, Dataset, DicosError, DicosStorage, Element, Tag, Value, Vr,
};

fn fixture(class: DicosStorage) -> Dataset {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(class, "2.25.123", "2.25.456")
        .unwrap();
    ds.put_string(tag::IMPLEMENTATION_VERSION_NAME, Vr::SH, "RUST~1");
    ds.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 13");
    ds.put_string(tag::SOURCE_APPLICATION_ENTITY_TITLE, Vr::AE, "SOURCE");
    ds.put_string(tag::SENDING_APPLICATION_ENTITY_TITLE, Vr::AE, "");
    ds.put_string(
        tag::SOURCE_PRESENTATION_ADDRESS,
        Vr::UR,
        "dicom:127.0.0.1:104",
    );
    ds.put_string(
        tag::RECEIVING_PRESENTATION_ADDRESS,
        Vr::UR,
        "http://host.example/service",
    );
    ds.put_string(tag::PRIVATE_INFORMATION_CREATOR_UID, Vr::UI, "2.25.99");
    ds.insert(Element::new(
        tag::PRIVATE_INFORMATION,
        Vr::OB,
        Value::Bytes(vec![7, 8, 9]),
    ));
    ds
}

fn encoded(ds: &Dataset) -> Vec<u8> {
    let mut data = Vec::new();
    assert_eq!(write_dicos(&mut data, ds).unwrap(), data.len() as u64);
    data
}

fn body_offset(data: &[u8]) -> usize {
    assert_eq!(&data[128..140], b"DICM\x02\0\0\0UL\x04\0");
    144 + u32::from_le_bytes(data[140..144].try_into().unwrap()) as usize
}

#[test]
fn checked_files_all_classes_and_encodings() {
    for storage in DicosStorage::ALL {
        for uid in [
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
            transfer::DEFLATED_EXPLICIT_VR,
        ] {
            let mut ds = fixture(storage);
            ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
            ds.insert(Element::new(
                tag::FILE_META_INFORMATION_GROUP_LENGTH,
                Vr::UL,
                Value::U32(9999),
            ));
            let mut bytes = Vec::new();
            if uid == transfer::IMPLICIT_VR_LITTLE_ENDIAN {
                write_implicit_vr(&mut bytes, &ds).unwrap();
            } else {
                bytes = encoded(&ds);
            }
            let end = body_offset(&bytes);
            assert_eq!(&bytes[end - 4..end], &[7, 8, 9, 0]);
            if uid != transfer::DEFLATED_EXPLICIT_VR {
                assert_eq!(&bytes[end..end + 4], &[8, 0, 5, 0]);
            }
            // Ignore the preamble and accept future version bits.
            bytes[8] = 42;
            bytes[156..158].copy_from_slice(&[0xff, 0x81]);
            let parsed = parse_dicos(bytes.as_slice()).unwrap();
            assert_eq!(parsed.validate_dicos_file().unwrap(), storage);
            assert_eq!(parsed.transfer_syntax().uid(), uid);
            assert_eq!(
                parsed.get_string(tag::IMPLEMENTATION_VERSION_NAME),
                Some("RUST~1")
            );
            assert_eq!(
                parse(bytes.as_slice())
                    .unwrap()
                    .get_string(tag::IMPLEMENTATION_VERSION_NAME),
                Some("RUST~1")
            );
        }
    }
}

#[test]
fn wire_checks_precede_normalization() {
    let bytes = encoded(&fixture(DicosStorage::Ct));
    let end = body_offset(&bytes);
    for n in [0, 1, end - 145, end - 143, end, usize::from(u16::MAX)] {
        let mut bad = bytes.clone();
        bad[140..144].copy_from_slice(&(n as u32).to_le_bytes());
        assert!(parse_dicos(bad.as_slice()).is_err(), "group length {n}");
        assert!(parse(bad.as_slice()).is_ok());
    }
    for (pos, v) in [
        (132, 1),
        (136, b'S'),
        (138, 2),
        (148, b'U'),
        (150, 1),
        (152, 1),
        (157, 2),
    ] {
        let mut bad = bytes.clone();
        bad[pos] = v;
        assert!(parse_dicos(bad.as_slice()).is_err(), "offset {pos}");
    }
    let mut bad = bytes.clone();
    let uid = bad.windows(8).position(|b| b == b"2.25.99\0").unwrap();
    bad[uid + 7] = b' ';
    assert!(parse(bad.as_slice()).is_ok());
    assert!(parse_dicos(bad.as_slice()).is_err());
    let mut duplicate = bytes.clone();
    duplicate.splice(158..158, bytes[144..158].iter().copied());
    duplicate[140..144].copy_from_slice(&((end - 144 + 14) as u32).to_le_bytes());
    assert!(parse_dicos(duplicate.as_slice()).is_err());
    assert!(matches!(
        parse_dicos_with_limit(bytes.as_slice(), 8),
        Err(DicosError::LengthExceedsLimit { .. })
    ));
    for i in 0..end {
        assert!(parse_dicos(&bytes[..i]).is_err(), "truncation {i}");
    }
}

#[test]
fn checked_writer_rejects_defects_before_output() {
    let reject = |ds: Dataset| {
        let mut bytes = vec![];
        assert!(write_dicos(&mut bytes, &ds).is_err());
        assert!(bytes.is_empty());
        write(&mut bytes, &ds).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err());
    };
    for key in [
        tag::PRIVATE_INFORMATION_CREATOR_UID,
        tag::PRIVATE_INFORMATION,
        tag::MEDIA_STORAGE_SOP_INSTANCE_UID,
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.remove(key);
        reject(ds);
    }
    for (key, vr, s) in [
        (
            tag::IMPLEMENTATION_VERSION_NAME,
            Vr::SH,
            "12345678901234567",
        ),
        (tag::SOURCE_APPLICATION_ENTITY_TITLE, Vr::AE, "  "),
        (tag::SOURCE_APPLICATION_ENTITY_TITLE, Vr::AE, "a\\b"),
        (tag::SOURCE_PRESENTATION_ADDRESS, Vr::UR, "dicom://host"),
        (
            tag::SOURCE_PRESENTATION_ADDRESS,
            Vr::UR,
            "dicom:example.org:90000",
        ),
        (
            tag::RECEIVING_PRESENTATION_ADDRESS,
            Vr::UR,
            "https://host.example",
        ),
        (tag::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::UI, "2.25.5"),
        (tag::SOURCE_POSITION, Vr::DS, "1"),
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.put_string(key, vr, s);
        reject(ds);
    }
    let mut ds = fixture(DicosStorage::Ct);
    let mut item = Dataset::new();
    item.put_string(tag::IMPLEMENTATION_VERSION_NAME, Vr::SH, "NESTED");
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![item]);
    reject(ds);
    let mut ds = fixture(DicosStorage::Ct);
    let future = Tag::new(2, 0x8888);
    ds.insert(Element::new(future, Vr::UN, Value::Bytes(vec![1, 2])));
    reject(ds.clone());
    ds.insert(Element::new(future, Vr::OB, Value::Bytes(vec![1, 2])));
    assert!(parse_dicos(encoded(&ds).as_slice())
        .unwrap()
        .contains(future));
}

#[test]
fn missing_syntax_cannot_be_masked_by_inference() {
    let ds = fixture(DicosStorage::Ct);
    let mut bytes = Vec::new();
    write_implicit_vr(&mut bytes, &ds).unwrap();
    let end = body_offset(&bytes);
    let ts = bytes
        .windows(6)
        .position(|w| w == b"\x02\0\x10\0UI")
        .unwrap();
    let size = 8 + usize::from(u16::from_le_bytes([bytes[ts + 6], bytes[ts + 7]]));
    bytes.drain(ts..ts + size);
    bytes[140..144].copy_from_slice(&((end - 144 - size) as u32).to_le_bytes());
    let recovered = parse(bytes.as_slice()).unwrap();
    assert_eq!(
        recovered.transfer_syntax().uid(),
        transfer::IMPLICIT_VR_LITTLE_ENDIAN
    );
    assert_eq!(
        recovered.validate_dicos_identity().unwrap(),
        DicosStorage::Ct
    );
    assert!(parse_dicos(bytes.as_slice()).is_err());
}

#[test]
fn big_endian_body_starts_at_declared_boundary() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_u16(tag::ROWS, Vr::US, 0x1234);
    let mut bytes = encoded(&ds);
    bytes.truncate(body_offset(&bytes));
    let le = transfer::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes();
    let be = transfer::EXPLICIT_VR_BIG_ENDIAN;
    let at = bytes.windows(le.len()).position(|w| w == le).unwrap();
    bytes[at..at + le.len()].copy_from_slice(be.as_bytes());
    dicos::write_dataset(&mut bytes, &ds, be).unwrap();
    let parsed = parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.rows(), Some(0x1234));
    assert_eq!(parsed.transfer_syntax().uid(), be);
    assert_eq!(
        parsed.get_string(tag::PRIVATE_INFORMATION_CREATOR_UID),
        Some("2.25.99")
    );
}

#[test]
fn checked_file_rejects_mismatched_storage_and_pixel_warnings() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        &[dicos::GrayImage::new(3, 2, 7)],
        16,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let bytes = encoded(&ds);
    assert_eq!(
        parse_dicos(bytes.as_slice())
            .unwrap()
            .gray_frame(0)
            .unwrap()
            .data(),
        [7; 6]
    );
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
    assert!(ds.validate_dicos_file().is_err());
    ds.put_string(
        tag::TRANSFER_SYNTAX_UID,
        Vr::UI,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    );
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    assert!(ds.validate_dicos_file().is_err());
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
    ds.put_u16(tag::ROWS, Vr::US, 7);
    let mut bytes = Vec::new();
    assert!(write_dicos(&mut bytes, &ds).is_err());
    assert!(bytes.is_empty());
    write(&mut bytes, &ds).unwrap();
    let (_, warnings) = dicos::parse_with_warnings(bytes.as_slice()).unwrap();
    assert!(!warnings.is_empty());
    assert!(parse_dicos(bytes.as_slice()).is_err());
}

#[test]
fn checked_multiframe_lossless_storage() {
    let frames = [
        dicos::GrayImage::from_data(9, 7, (0..63).map(|n| n * 61).collect()).unwrap(),
        dicos::GrayImage::new(9, 7, 4095),
    ];
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        #[cfg(feature = "rle")]
        transfer::RLE_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS,
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_MC_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_MC,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS,
        #[cfg(feature = "htj2k")]
        transfer::HTJ2K_LOSSLESS_RPCL,
        #[cfg(feature = "jpeg-xl")]
        transfer::JPEG_XL_LOSSLESS,
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.set_gray_frames(&frames, 12, uid).unwrap();
        let parsed = parse_dicos(encoded(&ds).as_slice()).unwrap();
        assert_eq!(parsed.transfer_syntax().uid(), uid);
        for (i, expected) in frames.iter().enumerate() {
            assert_eq!(&parsed.gray_frame(i).unwrap(), expected, "{uid} frame {i}");
        }
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn checked_part2_collections_without_decoding() {
    let files = std::path::PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for (name, channels) in [("mct1", 1), ("mct2", 3)] {
        let stream = std::fs::read(files.join(format!("codestreams_extended/{name}.j2k"))).unwrap();
        let mut ds = fixture(DicosStorage::Ct);
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_2000_MC);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "60");
        ds.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, channels);
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![stream], vec![])),
        ));
        // The codestream alone supplies the collection count, but the checked
        // wrapper also needs the ISO reference image layout.
        reject_before_output(&ds);
        for (key, value) in [
            (tag::ROWS, 270),
            (tag::COLUMNS, 480),
            (tag::BITS_ALLOCATED, 8),
            (tag::BITS_STORED, 8),
            (tag::HIGH_BIT, 7),
            (tag::PIXEL_REPRESENTATION, 0),
        ] {
            ds.put_u16(key, Vr::US, value);
        }
        ds.put_string(
            tag::PHOTOMETRIC_INTERPRETATION,
            Vr::CS,
            if channels == 3 { "RGB" } else { "MONOCHROME2" },
        );
        if channels == 3 {
            ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
        }
        let mut bytes = Vec::new();
        dicos::write_fragmented(&mut bytes, &ds, 4096).unwrap();
        let parsed = parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.pixel_data().unwrap().num_frames(), 1);
        assert_eq!(parsed.number_of_frames(), 60);
        for (key, value) in [
            (tag::ROWS, 269),
            (tag::COLUMNS, 481),
            (tag::BITS_STORED, 7),
            (tag::PIXEL_REPRESENTATION, 1),
        ] {
            let mut bad = parsed.clone();
            bad.put_u16(key, Vr::US, value);
            if key == tag::BITS_STORED {
                bad.put_u16(tag::HIGH_BIT, Vr::US, value - 1);
            }
            reject_before_output(&bad);
            let mut bytes = Vec::new();
            write(&mut bytes, &bad).unwrap();
            parse(bytes.as_slice()).unwrap();
            assert!(parse_dicos(bytes.as_slice()).is_err());
        }
        #[cfg(not(feature = "jpeg2k"))]
        {
            ds.put_string(tag::STUDY_INSTANCE_UID, Vr::UI, "2.25.10");
            ds.put_string(tag::SERIES_INSTANCE_UID, Vr::UI, "2.25.11");
            let complete = ds
                .extract_frames(
                    dicos::FrameSelection::Calculated(&[[1, u32::MAX, 1]]),
                    "2.25.12",
                    "Test",
                )
                .unwrap();
            assert!(complete.pixel_data() == ds.pixel_data());
            let err = ds
                .extract_frames(dicos::FrameSelection::Simple(&[1]), "2.25.12", "Test")
                .unwrap_err();
            assert!(err.to_string().contains("jpeg2k feature"));
            ds.put_string(tag::INSTANCE_NUMBER, Vr::IS, "1");
            ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
            assert!(ds
                .split_concatenation("2.25.13", &[("2.25.14", 30), ("2.25.15", 30)])
                .unwrap_err()
                .to_string()
                .contains("jpeg2k feature"));
            let stream = ds
                .pixel_data()
                .unwrap()
                .encapsulated_frame(0)
                .unwrap()
                .to_vec();
            ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "120");
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(
                    vec![stream.clone(), stream],
                    vec![],
                )),
            ));
            let parts = ds
                .split_concatenation("2.25.13", &[("2.25.14", 60), ("2.25.15", 60)])
                .unwrap();
            assert!(
                dicos::Concatenation::new(&parts)
                    .unwrap()
                    .reassemble()
                    .unwrap()
                    .pixel_data()
                    == ds.pixel_data()
            );
        }
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
        assert!(ds.validate_dicos_file().is_err());
    }
}

const ROWS: &[u8] = b"\x28\0\x10\0US\x02\0\x07\0";
const COLS: &[u8] = b"\x28\0\x11\0US\x02\0\x09\0";
const ITEM_END: &[u8] = b"\xfe\xff\x0d\xe0\0\0\0\0";
const SQ_END: &[u8] = b"\xfe\xff\xdd\xe0\0\0\0\0";

fn item(value: &[u8], delimited: bool) -> Vec<u8> {
    let mut data = b"\xfe\xff\0\xe0".to_vec();
    let len = if delimited {
        u32::MAX
    } else {
        value.len() as u32
    };
    data.extend(len.to_le_bytes());
    data.extend(value);
    if delimited {
        data.extend(ITEM_END);
    }
    data
}

fn sequence(items: &[u8], delimited: bool) -> Vec<u8> {
    let mut data = encoded(&fixture(DicosStorage::Ct));
    data.extend(b"\x10\x40\x04\0SQ\0\0");
    let len = if delimited {
        u32::MAX
    } else {
        items.len() as u32
    };
    data.extend(len.to_le_bytes());
    data.extend(items);
    if delimited {
        data.extend(SQ_END);
    }
    data
}

#[test]
fn sequence_and_item_lengths_are_independent() {
    let items = [item(ROWS, true), item(COLS, false), item(ROWS, true)].concat();
    for delimited in [false, true] {
        let file = sequence(&items, delimited);
        let ds = parse_dicos(file.as_slice()).unwrap();
        assert_eq!(parse(file.as_slice()).unwrap(), ds);
        let children = ds.get_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE).unwrap();
        assert_eq!(children.len(), 3);
        assert_eq!(children[0].rows(), Some(7));
        assert_eq!(children[1].columns(), Some(9));
        assert_eq!(children[2].rows(), Some(7));
        assert_eq!(parse_dicos(encoded(&ds).as_slice()).unwrap(), ds);
    }
    // A delimiter just outside the SQ is not part of the last item.
    let mut truncated = sequence(&items[..items.len() - 8], false);
    truncated.extend(ITEM_END);
    assert!(matches!(
        parse_dicos(truncated.as_slice()),
        Err(DicosError::Truncated { .. })
    ));
}

#[test]
fn checked_tag_order_before_dataset_insertion() {
    for elements in [[ROWS, ROWS].concat(), [COLS, ROWS].concat()] {
        let mut file = encoded(&fixture(DicosStorage::Ct));
        file.extend(&elements);
        assert!(parse(file.as_slice()).is_ok());
        assert!(parse_dicos(file.as_slice()).is_err());
        for delimited in [true, false] {
            let nested = sequence(&item(&elements, delimited), true);
            assert!(parse(nested.as_slice()).is_ok());
            assert!(parse_dicos(nested.as_slice()).is_err());

            let mut ds = fixture(DicosStorage::Ct);
            ds.put_string(
                tag::TRANSFER_SYNTAX_UID,
                Vr::UI,
                transfer::DEFLATED_EXPLICIT_VR,
            );
            let mut packed = encoded(&ds);
            packed.truncate(body_offset(&packed));
            dicos::deflate::encode_frame(&nested[body_offset(&nested)..], &mut packed).unwrap();
            if packed.len() % 2 != 0 {
                packed.push(0);
            }
            assert!(parse(packed.as_slice()).is_ok());
            assert!(parse_dicos(packed.as_slice()).is_err());
        }
    }
}

#[test]
fn checked_sequence_boundaries_and_headers() {
    let mut bad_item = item(ROWS, true);
    let n = bad_item.len();
    bad_item[n - 4] = 2;
    let mut bad_sequence = sequence(&item(ROWS, false), true);
    let n = bad_sequence.len();
    bad_sequence[n - 4] = 2;
    for bad in [
        bad_sequence,
        sequence(&bad_item, true),
        sequence(&item(ITEM_END, false), true),
        sequence(SQ_END, false),
        sequence(&item(b"\x10\0\x10\0PN\x01\0X", false), true),
        sequence(&item(b"\x11\0\x10\x10OB\x01\0\0\0\0\0", true), false),
    ] {
        assert!(parse(bad.as_slice()).is_ok());
        assert!(parse_dicos(bad.as_slice()).is_err());
    }
}

#[test]
fn checked_writer_rejects_reserved_groups_and_missing_pixel_data() {
    for group in [0, 2, 6, 0xfffe, 0xffff] {
        let mut ds = fixture(DicosStorage::Ct);
        let mut child = Dataset::new();
        child.put_u16(Tag::new(group, 1), Vr::US, 1);
        ds.put_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE, vec![child]);
        let mut output = vec![];
        assert!(write_dicos(&mut output, &ds).is_err());
        assert!(output.is_empty());
    }
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, transfer::JPEG_LS_LOSSLESS);
    assert!(ds.validate_dicos_file().is_err());
}

#[test]
fn checked_encapsulated_headers() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        &[dicos::GrayImage::new(2, 2, 1)],
        16,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    )
    .unwrap();
    let data = encoded(&ds);
    let pixel = data
        .windows(6)
        .position(|w| w == b"\xe0\x7f\x10\0OB")
        .unwrap();
    for (at, value) in [(pixel + 5, b'W'), (data.len() - 4, 2)] {
        let mut bad = data.clone();
        bad[at] = value;
        assert!(parse_dicos(bad.as_slice()).is_err());
    }
}

#[test]
fn mixed_lengths_in_implicit_and_big_endian_datasets() {
    let ds = fixture(DicosStorage::Ct);
    let mut implicit = Vec::new();
    write_implicit_vr(&mut implicit, &ds).unwrap();
    implicit.extend(b"\x10\x40\x04\0\x1a\0\0\0");
    implicit.extend(item(b"\x28\0\x10\0\x02\0\0\0\x07\0", true));

    let mut big = encoded(&ds);
    big.truncate(body_offset(&big));
    let le = transfer::EXPLICIT_VR_LITTLE_ENDIAN.as_bytes();
    let be = transfer::EXPLICIT_VR_BIG_ENDIAN;
    let at = big.windows(le.len()).position(|w| w == le).unwrap();
    big[at..at + le.len()].copy_from_slice(be.as_bytes());
    dicos::write_dataset(&mut big, &ds, be).unwrap();
    big.extend(b"\x40\x10\0\x04SQ\0\0\0\0\0\x1a");
    big.extend(b"\xff\xfe\xe0\0\xff\xff\xff\xff");
    big.extend(b"\0\x28\0\x10US\0\x02\0\x07");
    big.extend(b"\xff\xfe\xe0\x0d\0\0\0\0");

    for file in [implicit, big] {
        let parsed = parse_dicos(file.as_slice()).unwrap();
        let items = parsed
            .get_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE)
            .unwrap();
        assert_eq!(items[0].rows(), Some(7));
    }
}

#[test]
fn checked_writer_rejects_mismatched_sequence_values() {
    for (vr, value) in [
        (Vr::OB, Value::Sequence(vec![Dataset::new()])),
        (Vr::SQ, Value::Bytes(vec![1, 2])),
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.put_private(0x0011, "TEST", 0x10, vr, value).unwrap();
        let mut output = Vec::new();
        assert!(write_dicos(&mut output, &ds).is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn private_blocks_are_local_and_use_the_default_repertoire() {
    let mut ds = fixture(DicosStorage::Ct);
    let group = 0x29;
    ds.put_string(Tag::new(group, 0x10), Vr::LO, "OTHER");
    ds.put_string(Tag::new(group, 0xff), Vr::LO, "EXAMPLE~1");
    let mut item = Dataset::new();
    let inner = item
        .put_private(group, "EXAMPLE~1", 0xff, Vr::OB, Value::Bytes(vec![7, 8]))
        .unwrap();
    assert_eq!(inner, Tag::new(group, 0x10ff));
    let outer = ds
        .put_private(
            group,
            "EXAMPLE~1",
            0xff,
            Vr::SQ,
            Value::Sequence(vec![item]),
        )
        .unwrap();
    assert_eq!(outer, Tag::new(group, 0xffff));
    ds.put_private(0x11, "EXAMPLE~1", 1, Vr::US, Value::U16(3))
        .unwrap();

    for implicit in [false, true] {
        let mut data = vec![];
        if implicit {
            write_implicit_vr(&mut data, &ds).unwrap();
        } else {
            write_dicos(&mut data, &ds).unwrap();
        }
        let parsed = parse_dicos(data.as_slice()).unwrap();
        let seq = parsed
            .get_private(group, "EXAMPLE~1", 0xff)
            .unwrap()
            .unwrap();
        assert_eq!(seq.tag, outer);
        let child = &parsed.get_sequence(seq.tag).unwrap()[0];
        let elem = child
            .get_private(group, "EXAMPLE~1", 0xff)
            .unwrap()
            .unwrap();
        assert_eq!(elem.tag, inner);
        assert_eq!(elem.value.as_bytes().unwrap(), [7, 8]);
        assert!(child.get_private(group, "OTHER", 0xff).unwrap().is_none());
    }
}

#[test]
fn private_allocation_avoids_orphans_and_fails_atomically() {
    let mut ds = Dataset::new();
    ds.put_u16(Tag::new(9, 0x1012), Vr::US, 42);
    let put = |ds: &mut Dataset, name: &str| ds.put_private(9, name, 0, Vr::US, Value::U16(5));
    assert_eq!(put(&mut ds, "A").unwrap(), Tag::new(9, 0x1100));
    assert_eq!(put(&mut ds, " A ").unwrap(), Tag::new(9, 0x1100));
    assert_eq!(ds.get_u16(Tag::new(9, 0x1012)), Some(42));
    let before = ds.clone();
    for bad in ["", " ", "A\\B", "é", "A\x1b", &"x".repeat(65)] {
        assert!(put(&mut ds, bad).is_err());
    }
    for group in [1, 3, 5, 7, 8, 0xffff] {
        assert!(ds
            .put_private(group, "A", 1, Vr::US, Value::U16(1))
            .is_err());
    }
    assert_eq!(ds, before);
    for n in 0x12..=0xff {
        ds.put_string(Tag::new(9, n), Vr::LO, format!("OWNER{n}"));
    }
    let before = ds.clone();
    assert!(put(&mut ds, "NEW").is_err());
    assert_eq!(ds, before);
    assert!(put(&mut ds, "A").is_ok());
}

#[test]
fn checked_private_block_errors_do_not_affect_recovery() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_string(Tag::new(9, 0x10), Vr::LO, "PARENT");
    let mut child = Dataset::new();
    child.put_u16(Tag::new(9, 0x1001), Vr::US, 1);
    ds.put_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE, vec![child]);
    let mut bytes = vec![];
    assert!(write_dicos(&mut bytes, &ds).is_err());
    assert!(bytes.is_empty());
    write(&mut bytes, &ds).unwrap();
    assert!(parse(bytes.as_slice()).is_ok());
    assert!(parse_dicos(bytes.as_slice()).is_err());
    ds.remove(tag::DETECTOR_GEOMETRY_SEQUENCE);
    let mut wire = encoded(&ds);
    let at = wire.windows(6).position(|v| v == b"PARENT").unwrap();
    wire[at + 5] = 0;
    assert!(parse_dicos(wire.as_slice()).is_err());
    for (key, vr, name) in [
        (Tag::new(9, 0x11), Vr::LO, "PARENT "),
        (Tag::new(9, 0x11), Vr::SH, "BAD"),
        (Tag::new(9, 0x11), Vr::LO, "A\\B"),
        (Tag::new(9, 0x01), Vr::LO, "BAD"),
        (Tag::new(9, 0x100), Vr::LO, "BAD"),
        (Tag::new(7, 0x10), Vr::LO, "BAD"),
    ] {
        let mut bad = ds.clone();
        bad.put_string(key, vr, name);
        assert!(bad.validate_dicos_file().is_err());
    }
    ds.put_string(Tag::new(9, 0x11), Vr::LO, "PARENT");
    assert!(ds.get_private(9, "PARENT", 1).is_err());
    let before = ds.clone();
    assert!(ds
        .put_private(9, "PARENT", 1, Vr::US, Value::U16(1))
        .is_err());
    assert_eq!(ds, before);
}

fn reject_before_output(ds: &Dataset) {
    assert!(ds.validate_dicos_file().is_err());
    let mut out = Vec::new();
    assert!(write_dicos(&mut out, ds).is_err());
    assert!(out.is_empty());
}

#[test]
fn checked_pixel_metadata_before_normalization() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        &[dicos::GrayImage::new(2, 1, 1024)],
        12,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let mut bytes = encoded(&ds);
    let i = bytes
        .windows(6)
        .position(|s| s == b"\xe0\x7f\x10\0OW")
        .unwrap();
    bytes[i + 5] = b'B';
    assert!(parse_dicos(&bytes[..]).is_err());
    assert_eq!(
        parse(&bytes[..]).unwrap().gray_frame(0).unwrap().data(),
        &[1024; 2]
    );
    for (key, value) in [
        (tag::BITS_STORED, 0),
        (tag::BITS_STORED, 17),
        (tag::HIGH_BIT, 12),
        (tag::PIXEL_REPRESENTATION, 2),
        (tag::PLANAR_CONFIGURATION, 0),
    ] {
        let mut bad = ds.clone();
        bad.put_u16(key, Vr::US, value);
        reject_before_output(&bad);
        let mut bytes = vec![];
        write(&mut bytes, &bad).unwrap();
        assert!(parse_dicos(&bytes[..]).is_err());
        assert!(parse(&bytes[..]).is_ok());
    }
    for key in [
        tag::ROWS,
        tag::COLUMNS,
        tag::SAMPLES_PER_PIXEL,
        tag::BITS_ALLOCATED,
        tag::BITS_STORED,
        tag::HIGH_BIT,
        tag::PIXEL_REPRESENTATION,
        tag::PHOTOMETRIC_INTERPRETATION,
    ] {
        let mut bad = ds.clone();
        bad.remove(key);
        reject_before_output(&bad);
    }
    ds.put_string(tag::ROWS, Vr::IS, "1");
    reject_before_output(&ds);
}

#[test]
fn checked_pixel_cells_and_encapsulated_layout() {
    use dicos::{GrayImage, PixelData, RgbImage};
    let mut ds = fixture(DicosStorage::Ct);
    for bits in [1, 8] {
        ds.set_gray_frames(
            &[GrayImage::new(3, 1, 1)],
            bits,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        )
        .unwrap();
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::native_single(vec![0, 1, 1 << bits])),
        ));
        reject_before_output(&ds);
    }
    ds.set_rgb_frames(
        &[RgbImage::new(1, 1, [1, 2, 3])],
        8,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    )
    .unwrap();
    assert_eq!(
        parse_dicos(&encoded(&ds)[..])
            .unwrap()
            .rgb_frame(0)
            .unwrap()
            .data(),
        &[[1, 2, 3]]
    );
    for (key, value) in [
        (tag::ROWS, 0),
        (tag::COLUMNS, 2),
        (tag::SAMPLES_PER_PIXEL, 1),
        (tag::PLANAR_CONFIGURATION, 2),
        (tag::BITS_ALLOCATED, 12),
    ] {
        let mut bad = ds.clone();
        bad.put_u16(key, Vr::US, value);
        reject_before_output(&bad);
    }
    let mut bad = ds.clone();
    bad.remove(tag::PLANAR_CONFIGURATION);
    reject_before_output(&bad);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
    reject_before_output(&ds);
    ds.set_rgb_frames(
        &[RgbImage::new(1, 1, [1, 2, 3])],
        8,
        transfer::DEFLATED_IMAGE_FRAME,
    )
    .unwrap();
    ds.get_mut(tag::PIXEL_DATA).unwrap().vr = Vr::OW;
    reject_before_output(&ds);
}

#[test]
fn checked_nested_native_image_has_its_own_layout() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        &[dicos::GrayImage::new(2, 2, 1)],
        12,
        transfer::DEFLATED_IMAGE_FRAME,
    )
    .unwrap();
    let mut icon = Dataset::new();
    icon.set_gray_frames(
        &[dicos::GrayImage::new(1, 1, 2)],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.set_icon_image(icon).unwrap();
    let mut bad = ds.icon_image().unwrap().unwrap().clone();
    bad.put_u16(tag::HIGH_BIT, Vr::US, 8);
    ds.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![bad]);
    reject_before_output(&ds);
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    assert!(parse_dicos(&bytes[..]).is_err());
    assert!(parse(&bytes[..]).is_ok());
}

#[test]
fn temporal_metadata_preserves_precision_and_uses_instance_offset() {
    let mut ds = fixture(DicosStorage::Ct);
    assert_eq!(ds.timezone_offset_minutes().unwrap(), None);
    assert_eq!(ds.date_time(tag::ACQUISITION_DATE_TIME).unwrap(), None);
    ds.set_timezone_offset_minutes(345).unwrap();
    ds.put_string(tag::DATE_OF_LAST_CALIBRATION, Vr::DA, "20000229\\20261201");
    ds.put_string(tag::TIME_OF_LAST_CALIBRATION, Vr::TM, "13\\143022.001");
    ds.put_string(tag::DATE_TIME_OF_LAST_CALIBRATION, Vr::DT, "200002");
    ds.put_string(tag::CALIBRATION_DATE_TIME, Vr::DT, "2026120114");
    let mut item = Dataset::new();
    item.put_string(tag::ROUTE_SEGMENT_START_TIME, Vr::DT, "202612011423");
    item.put_string(
        tag::ROUTE_SEGMENT_END_TIME,
        Vr::DT,
        "20261201152509.001200-0330",
    );
    ds.put_sequence(tag::ROUTE_SEGMENT_SEQUENCE, vec![item]);
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        let mut bytes = vec![];
        if uid == transfer::IMPLICIT_VR_LITTLE_ENDIAN {
            write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            bytes = encoded(&ds);
        }
        let file = parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(
            file.get_string(tag::TIMEZONE_OFFSET_FROM_UTC),
            Some("+0545")
        );
        let partial = file
            .date_time(tag::DATE_TIME_OF_LAST_CALIBRATION)
            .unwrap()
            .unwrap();
        assert_eq!(
            (partial.year, partial.month, partial.day),
            (2000, Some(2), None)
        );
        assert_eq!(
            file.date_time(tag::CALIBRATION_DATE_TIME)
                .unwrap()
                .unwrap()
                .hour,
            Some(14)
        );
        let route = &file.get_sequence(tag::ROUTE_SEGMENT_SEQUENCE).unwrap()[0];
        let start = route
            .date_time(tag::ROUTE_SEGMENT_START_TIME)
            .unwrap()
            .unwrap();
        assert_eq!(
            (start.minute, start.second, start.offset_minutes),
            (Some(23), None, None)
        );
        assert_eq!(start.effective_offset_minutes(&file).unwrap(), Some(345));
        let end = route
            .date_time(tag::ROUTE_SEGMENT_END_TIME)
            .unwrap()
            .unwrap();
        assert_eq!((end.second, end.fraction), (Some(9), Some("001200")));
        assert_eq!(end.effective_offset_minutes(&file).unwrap(), Some(-210));
    }
}

#[test]
fn checked_temporal_metadata_rejects_bad_dates_offsets_and_padding() {
    let mut ds = fixture(DicosStorage::Ct);
    for (offset, expected) in [(-720, "-1200"), (-1, "-0001"), (840, "+1400"), (0, "+0000")] {
        ds.set_timezone_offset_minutes(offset).unwrap();
        assert_eq!(ds.get_string(tag::TIMEZONE_OFFSET_FROM_UTC), Some(expected));
        assert_eq!(ds.timezone_offset_minutes().unwrap(), Some(offset));
    }
    for bad in [-721, 841, i16::MIN, i16::MAX] {
        assert!(ds.set_timezone_offset_minutes(bad).is_err());
        assert_eq!(ds.timezone_offset_minutes().unwrap(), Some(0));
    }
    let mut bytes = encoded(&ds);
    let offset = bytes.windows(6).position(|b| b == b"+0000 ").unwrap();
    bytes[offset + 5] = 0;
    assert!(parse_dicos(bytes.as_slice()).is_err());
    assert_eq!(
        parse(bytes.as_slice())
            .unwrap()
            .timezone_offset_minutes()
            .unwrap(),
        Some(0)
    );
    for bad in [
        "-0000",
        "+1401",
        "-1201",
        "+0060",
        "-010",
        " +0100",
        "+0100\\+0000",
    ] {
        let mut copy = ds.clone();
        copy.put_string(tag::TIMEZONE_OFFSET_FROM_UTC, Vr::SH, bad);
        assert!(copy.timezone_offset_minutes().is_err(), "{bad}");
        assert!(copy.validate_dicos_file().is_err(), "{bad}");
    }
    for (key, vr, s) in [
        (tag::STUDY_DATE, Vr::DA, "21000229"),
        (tag::STUDY_DATE, Vr::DA, "20261201  "),
        (tag::STUDY_DATE, Vr::DA, "202601"),
        (tag::STUDY_DATE, Vr::DA, "20260101\\20260102"),
        (tag::STUDY_TIME, Vr::TM, "2400"),
        (tag::STUDY_TIME, Vr::TM, "1230.1"),
        (tag::STUDY_TIME, Vr::TM, "12:30"),
        (tag::TIME_OF_LAST_CALIBRATION, Vr::TM, "1200\\1260"),
        (
            tag::FRAME_REFERENCE_DATE_TIME,
            Vr::DT,
            "20260101121212.1234567",
        ),
        (tag::ACQUISITION_DATE_TIME, Vr::LO, "2026"),
    ] {
        let mut item = Dataset::new();
        item.put_string(key, vr, s);
        ds.put_sequence(tag::DETECTOR_GEOMETRY_SEQUENCE, vec![item]);
        let mut bytes = Vec::new();
        assert!(write_dicos(&mut bytes, &ds).is_err(), "{key} {s}");
        assert!(bytes.is_empty());
        write(&mut bytes, &ds).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err(), "{key} {s}");
    }
}

#[test]
fn checked_pixel_words_follow_local_and_inherited_representation() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_signed_gray_frames(
        &[dicos::GrayImage::new(2, 2, -3)],
        12,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let key = tag::SMALLEST_IMAGE_PIXEL_VALUE;
    ds.insert(Element::new(key, Vr::SS, Value::I16(-3)));
    let mut icon = Dataset::new();
    icon.set_gray_frames(
        &[dicos::GrayImage::new(1, 1, 200)],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    icon.put_u16(key, Vr::US, 200);
    ds.set_icon_image(icon).unwrap();
    let mut item = Dataset::new();
    item.insert(Element::new(
        tag::ZERO_VELOCITY_PIXEL_VALUE,
        Vr::SS,
        Value::I16(-5),
    ));
    ds.put_sequence(tag::US_IMAGE_DESCRIPTION_SEQUENCE, vec![item]);
    for implicit in [false, true] {
        let mut bytes = Vec::new();
        if implicit {
            write_implicit_vr(&mut bytes, &ds).unwrap();
        } else {
            write_dicos(&mut bytes, &ds).unwrap();
        }
        let parsed = parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.get(key), ds.get(key));
        assert_eq!(
            parsed.icon_image().unwrap().unwrap().get_u16(key),
            Some(200)
        );
        assert_eq!(
            parsed.get(tag::US_IMAGE_DESCRIPTION_SEQUENCE),
            ds.get(tag::US_IMAGE_DESCRIPTION_SEQUENCE)
        );
    }
    let mut invalid = ds.clone();
    invalid.put_u16(key, Vr::US, 65533);
    invalid.validate_standard_attributes().unwrap();
    reject_before_output(&invalid);
    let mut bytes = Vec::new();
    write(&mut bytes, &invalid).unwrap();
    assert!(parse_dicos(bytes.as_slice()).is_err());
    assert_eq!(parse(bytes.as_slice()).unwrap().get_u16(key), Some(65533));
    let mut wrong = ds.icon_image().unwrap().unwrap().clone();
    wrong.insert(Element::new(key, Vr::SS, Value::I16(-1)));
    ds.put_sequence(tag::ICON_IMAGE_SEQUENCE, vec![wrong]);
    let message = ds.validate_dicos_file().unwrap_err().to_string();
    assert!(
        message.contains("(0088,0200)[0]/SmallestImagePixelValue"),
        "{message}"
    );
}

fn derivation_item() -> Dataset {
    let mut item = Dataset::new();
    item.put_string(tag::CODE_VALUE, Vr::SH, "113040");
    item.put_string(tag::CODING_SCHEME_DESIGNATOR, Vr::SH, "DCM");
    item.put_string(tag::CODE_MEANING, Vr::LO, "Lossy Compression");
    item
}

#[test]
fn jis_roman_yen_survives_ascii_only_wire_text() {
    for syntax in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
        let mut item = derivation_item();
        let fields = [
            (tag::DERIVATION_DESCRIPTION, Vr::ST),
            (tag::PATIENT_COMMENTS, Vr::LT),
            (Tag::new(0x0040, 0xa160), Vr::UT),
        ];
        for (key, vr) in fields {
            item.put_string(key, vr, "cost ¥100");
        }
        item.put_string(tag::IMAGE_TYPE, Vr::CS, r"ORIGINAL\PRIMARY");
        ds.put_sequence(tag::DERIVATION_CODE_SEQUENCE, vec![item]);
        let bytes = encoded(&ds);
        for decoded in [
            parse_dicos(bytes.as_slice()).unwrap(),
            parse(bytes.as_slice()).unwrap(),
        ] {
            let nested = &decoded.get_sequence(tag::DERIVATION_CODE_SEQUENCE).unwrap()[0];
            for (key, _) in fields {
                assert_eq!(nested.get_string(key), Some("cost ¥100"));
            }
            assert_eq!(
                nested.get_strs(tag::IMAGE_TYPE).unwrap(),
                ["ORIGINAL", "PRIMARY"]
            );
        }
    }
}

#[test]
fn iso2022_restores_initial_alphabet_at_boundaries() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_string(
        tag::SPECIFIC_CHARACTER_SET,
        Vr::CS,
        r"ISO 2022 IR 100\ISO 2022 IR 144",
    );
    ds.put_string(tag::PATIENT_COMMENTS, Vr::LT, "Л\r\nЛ\x0cЛ");
    ds.put_string(tag::PATIENT_NAME, Vr::PN, "Л^é=Л");
    let bytes = encoded(&ds);
    for expected in [
        &b"\x1b-L\xbb\x1b-A^\xe9=\x1b-L\xbb\x1b-A"[..],
        b"\x1b-L\xbb\x1b-A\r\n\x1b-L\xbb\x1b-A\x0c\x1b-L\xbb\x1b-A",
    ] {
        assert!(bytes.windows(expected.len()).any(|w| w == expected));
    }
    let decoded = parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(decoded.get_string(tag::PATIENT_NAME), Some("Л^é=Л"));
    assert_eq!(
        decoded.get_string(tag::PATIENT_COMMENTS),
        Some("Л\r\nЛ\x0cЛ")
    );
}

#[test]
fn checked_character_sets_follow_item_scope_before_output() {
    for name in [
        r"ISO_IR 100\ISO 2022 IR 144",
        r"ISO 2022 IR 100\ISO 2022 IR 100",
        r"\ISO 2022 IR 6",
        r"ISO 2022 IR 87\ISO 2022 IR 6",
        r"ISO_IR 192\ISO 2022 IR 87",
        "ISO_IR 999",
        "ISO_IR 0100",
        "ISO_IR 87",
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        let mut item = derivation_item();
        item.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, name);
        ds.put_sequence(tag::DERIVATION_CODE_SEQUENCE, vec![item]);
        let mut checked = Vec::new();
        assert!(write_dicos(&mut checked, &ds).is_err(), "{name}");
        assert!(checked.is_empty());
        let mut bytes = Vec::new();
        write(&mut bytes, &ds).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err(), "{name}");
        assert!(parse(bytes.as_slice()).is_ok());
    }
    let mut ds = fixture(DicosStorage::Ct);
    let mut item = derivation_item();
    item.put_string(tag::EXTENDED_CODE_MEANING, Vr::LT, "中文");
    ds.put_sequence(tag::DERIVATION_CODE_SEQUENCE, vec![item.clone()]);
    let mut checked = Vec::new();
    assert!(write_dicos(&mut checked, &ds).is_err());
    assert!(checked.is_empty());
    item.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, "ISO_IR 192");
    ds.put_sequence(tag::DERIVATION_CODE_SEQUENCE, vec![item]);
    let bytes = encoded(&ds);
    assert!(parse_dicos(bytes.as_slice()).is_ok());
}

#[test]
fn checked_wire_character_sets_distinguish_recovery_and_new_output() {
    let mut ds = fixture(DicosStorage::Ct);
    ds.remove(tag::SPECIFIC_CHARACTER_SET);
    ds.put_string(tag::EXTENDED_CODE_MEANING, Vr::LT, "日本");
    let valid = encoded(&ds);
    assert_eq!(
        parse_dicos(valid.as_slice())
            .unwrap()
            .get_string(tag::SPECIFIC_CHARACTER_SET),
        Some("ISO_IR 192")
    );
    assert!(!ds.contains(tag::SPECIFIC_CHARACTER_SET));

    for (declaration, raw, recovered) in [
        (None, "日本".as_bytes(), "日本"),
        (Some("ISO_IR 100"), &b"\x1b-A\xe9"[..], "é"),
        (Some(r"ISO 2022 IR 100\ISO 2022 IR 144"), b"\x1b-L\xbb", "Л"),
        (
            Some(r"ISO 2022 IR 100\ISO 2022 IR 144"),
            b"\x1b-L\xbb\r\n\xe9",
            "Л\r\né",
        ),
        (Some(r"\ISO 2022 IR 87"), b"\x1b$B;3ED", "山田"),
    ] {
        if let Some(name) = declaration {
            ds.put_string(tag::SPECIFIC_CHARACTER_SET, Vr::CS, name);
        }
        ds.insert(Element::new(
            tag::EXTENDED_CODE_MEANING,
            Vr::LT,
            Value::Bytes(raw.to_vec()),
        ));
        let mut bytes = Vec::new();
        write(&mut bytes, &ds).unwrap();
        assert_eq!(
            parse(bytes.as_slice())
                .unwrap()
                .get_string(tag::EXTENDED_CODE_MEANING),
            Some(recovered)
        );
        assert!(
            parse_dicos(bytes.as_slice()).is_err(),
            "{declaration:?} {raw:?}"
        );
    }
    ds.put_string(tag::EXTENDED_CODE_MEANING, Vr::LT, "\x1b(B");
    reject_before_output(&ds);
}

#[test]
fn checked_functional_group_structure() {
    use tag::{
        FRAME_CONTENT_SEQUENCE as CONTENT, PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE as LOCAL,
        PIXEL_MEASURES_SEQUENCE as MEASURES, SHARED_FUNCTIONAL_GROUPS_SEQUENCE as SHARED,
    };
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        &[dicos::GrayImage::new(2, 1, 7)],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "1");
    let mut shared = Dataset::new();
    shared.put_sequence(MEASURES, vec![Dataset::new()]);
    ds.put_sequence(SHARED, vec![shared.clone()]);
    parse_dicos(encoded(&ds).as_slice()).unwrap();
    let mut frame = Dataset::new();
    frame.put_sequence(CONTENT, vec![Dataset::new()]);
    ds.put_sequence(LOCAL, vec![frame.clone()]);
    parse_dicos(encoded(&ds).as_slice()).unwrap();
    let reject = |bad: &Dataset| {
        reject_before_output(bad);
        let mut bytes = Vec::new();
        write(&mut bytes, bad).unwrap();
        assert!(parse(bytes.as_slice()).is_ok());
        assert!(parse_dicos(bytes.as_slice()).is_err());
    };
    for key in [SHARED, LOCAL] {
        for n in [0, 2] {
            let mut bad = ds.clone();
            bad.put_sequence(key, vec![Dataset::new(); n]);
            reject(&bad);
        }
    }
    for key in [SHARED, tag::NUMBER_OF_FRAMES] {
        let mut bad = ds.clone();
        bad.remove(key);
        reject(&bad);
    }
    for (key, item) in [(SHARED, frame), (LOCAL, shared)] {
        let mut bad = ds.clone();
        bad.put_sequence(key, vec![item]);
        reject(&bad);
    }
    for n in [0, 2] {
        let mut bad = ds.clone();
        let mut frame = Dataset::new();
        frame.put_sequence(CONTENT, vec![Dataset::new(); n]);
        bad.put_sequence(LOCAL, vec![frame]);
        reject(&bad);
    }
}

// Structural JPEG headers for the codec-free file checks. Include a fake
// SOF and EOI in APP1 and a stuffed FF in every non-interleaved scan.
fn jpeg_headers(marker: u8, bits: u8, count: u8) -> Vec<u8> {
    let mut data = vec![0xff, 0xd8, 0xff, 0xe1, 0, 6, 0xff, 0xc0, 0xff, 0xd9];
    data.extend([0xff, marker, 0, 8 + 3 * count, bits, 0, 1, 0, 2, count]);
    for id in 1..=count {
        data.extend([id, 0x11, 0]);
    }
    if marker != 0xf7 {
        // One DC code, plus an AC code and quantizer for DCT frames.
        let dct = marker != 0xc3;
        data.extend([255, 196, 0, if dct { 38 } else { 20 }]);
        for class in if dct { &[0, 16][..] } else { &[0][..] } {
            data.extend([*class, 1]);
            data.extend([0; 16]);
        }
        if dct {
            data.extend([255, 219, 0, 67, 0]);
            data.extend([1; 64]);
        }
    }
    for id in 1..=count {
        data.extend([0xff, 0xda, 0, 8, 1, id, 0]);
        data.extend(match marker {
            0xc3 => [1, 0, 0],
            0xf7 => [0, 0, 0],
            _ => [0, 63, 0],
        });
        data.extend([0x23, 0xff, if marker == 0xf7 { 0x49 } else { 0 }, 0x43]);
    }
    data.extend([0xff, 0xd9]);
    data
}

fn rle_frame(planes: u16, segment: &[u8]) -> Vec<u8> {
    let mut frame = vec![0; 64];
    frame[..4].copy_from_slice(&u32::from(planes).to_le_bytes());
    for i in 1..=usize::from(planes) {
        let offset = frame.len() as u32;
        frame[4 * i..4 * i + 4].copy_from_slice(&offset.to_le_bytes());
        frame.extend(segment);
    }
    frame
}

#[test]
fn checked_rle_frames_without_decoding() {
    let mut ds = header_image(transfer::RLE_LOSSLESS, "MONOCHROME2", 1, 1);
    ds.put_u16(tag::ROWS, Vr::US, 2);
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let good = rle_frame(1, &[255, 0, 1, 1, 0, 0]);
    let mut check = |frame, valid| {
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(
                vec![good.clone(), frame],
                vec![],
            )),
        ));
        let mut bytes = vec![];
        if valid {
            write_dicos(&mut bytes, &ds).unwrap();
            parse_dicos(bytes.as_slice()).unwrap();
        } else {
            reject_before_output(&ds);
            write(&mut bytes, &ds).unwrap();
            parse(bytes.as_slice()).unwrap();
            assert!(parse_dicos(bytes.as_slice()).is_err());
        }
    };
    check(good.clone(), true);
    for (index, value) in [(0, 2), (4, 66), (7, 1), (8, 1), (65, 2), (67, 2), (69, 1)] {
        let mut frame = good.clone();
        frame[index] = value;
        check(frame, false);
    }
    for segment in [
        &[253, 0][..],           // four samples in a single run across two rows
        &[255, 1],               // missing second row
        &[255, 0, 1, 0],         // short literal
        &[255, 0, 255, 0, 0, 0], // excess padding
    ] {
        check(rle_frame(1, segment), false);
    }
    check(vec![1; 62], false);

    let mut rgb = header_image(transfer::RLE_LOSSLESS, "RGB", 16, 12);
    rgb.validate_dicos_file().unwrap();
    for offset in [64, 67, 80, u32::MAX] {
        let mut frame = rle_frame(6, &[255, 1]);
        frame[8..12].copy_from_slice(&offset.to_le_bytes());
        rgb.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![frame], vec![])),
        ));
        reject_before_output(&rgb);
    }
}

#[test]
fn checked_rle_requires_padding_per_segment() {
    let mut ds = header_image(transfer::RLE_LOSSLESS, "MONOCHROME2", 16, 16);
    for padded in [true, false] {
        let segment = if padded {
            &[1, 0, 1, 0][..]
        } else {
            &[1, 0, 1]
        };
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(
                vec![rle_frame(2, segment)],
                vec![],
            )),
        ));
        if padded {
            ds.validate_dicos_file().unwrap();
        } else {
            reject_before_output(&ds);
        }
        #[cfg(feature = "rle")]
        assert_eq!(ds.gray_frame(0).unwrap().data(), [0, 257]);
    }
}

const JXL_CONTAINER: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ";
const JXL_RGB: &[u8] = b"\xff\x0a\0\0\x02\xe0\x23\x02"; // 2 by 1, 8-bit RGB

#[test]
fn checked_jpeg_xl_headers_without_decoding() {
    let mut ds = header_image(transfer::JPEG_XL_LOSSLESS, "RGB", 8, 8);
    let mut check = |bytes: &[u8], valid| {
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![bytes.to_vec()], vec![])),
        ));
        if valid {
            let mut bytes = vec![];
            write_dicos(&mut bytes, &ds).unwrap();
            parse_dicos(bytes.as_slice()).unwrap();
        } else {
            reject_before_output(&ds);
        }
    };
    check(JXL_RGB, true);
    // 1 by 2 rotated to 2 by 1, with intrinsic dimensions and a square preview.
    check(b"\xff\x0a\x08\0\0\xc8\x41\x26\x10\x01", true);
    for n in 0..JXL_RGB.len() {
        check(&JXL_RGB[..n], false);
    }
    // Signature, height, width, floating point, precision, extra channel, XYB, grayscale.
    for (i, mask) in [
        (0, 1),
        (2, 8),
        (4, 2),
        (5, 16),
        (6, 1),
        (6, 64),
        (7, 1),
        (7, 10),
    ] {
        let mut bad = JXL_RGB.to_vec();
        bad[i] ^= mask;
        check(&bad, false);
    }
    let mut split = [JXL_CONTAINER, b"\0\0\0\x0djxlp\0\0\0\0", &JXL_RGB[..1]].concat();
    check(&split, false);
    split.extend(b"\0\0\0\x13jxlp\x80\0\0\x01");
    split.extend(&JXL_RGB[1..]);
    check(&split, true);
    split[56] = 2;
    check(&split, false);
    let mut extended = [
        JXL_CONTAINER,
        b"\0\0\0\x01jxlc",
        &24u64.to_be_bytes(),
        JXL_RGB,
    ]
    .concat();
    check(&extended, true);
    for end in 1..extended.len() {
        check(&extended[..end], false);
    }
    extended[40] = 255;
    check(&extended, false);

    let mut ds = header_image(transfer::JPEG_XL_JPEG_RECOMPRESSION, "RGB", 8, 8);
    let original = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let mut missing = original.clone();
    missing[36..40].copy_from_slice(b"free");
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(dicos::PixelData::encapsulated(
            vec![original, missing],
            vec![],
        )),
    ));
    reject_before_output(&ds);
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    assert!(parse_dicos(bytes.as_slice()).is_err());
    parse(bytes.as_slice()).unwrap();
}

fn header_image(uid: &str, photo: &str, allocated: u16, stored: u16) -> Dataset {
    use transfer::*;
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
    ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
    let color = !matches!(photo, "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR");
    for (key, value) in [
        (tag::ROWS, 1),
        (tag::COLUMNS, 2),
        (tag::SAMPLES_PER_PIXEL, if color { 3 } else { 1 }),
        (tag::BITS_ALLOCATED, allocated),
        (tag::BITS_STORED, stored),
        (tag::HIGH_BIT, stored - 1),
        (tag::PIXEL_REPRESENTATION, 0),
    ] {
        ds.put_u16(key, Vr::US, value);
    }
    if color {
        ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 0);
    }
    let jpeg_marker = match uid {
        JPEG_BASELINE => Some(0xc0),
        JPEG_EXTENDED => Some(0xc1),
        JPEG_LOSSLESS | JPEG_LOSSLESS_FIRST_ORDER => Some(0xc3),
        JPEG_LS_LOSSLESS | JPEG_LS_NEAR_LOSSLESS => Some(0xf7),
        _ => None,
    };
    let mut stream = jpeg_marker.map_or_else(
        || vec![1, 2],
        |marker| jpeg_headers(marker, stored as u8, if color { 3 } else { 1 }),
    );
    if ds.transfer_syntax().is_jpeg_xl() {
        stream = JXL_RGB.to_vec();
        if stored == 24 {
            stream[6] = 0x0b;
        }
        if uid == JPEG_XL_JPEG_RECOMPRESSION {
            stream = [JXL_CONTAINER, b"\0\0\0\x09jbrd\x01\0\0\0\x10jxlc", &stream].concat();
        }
    }
    if uid == RLE_LOSSLESS {
        stream = rle_frame(allocated.div_ceil(8) * if color { 3 } else { 1 }, &[255, 1]);
    }
    if ds.transfer_syntax().is_jpeg_2000() || ds.transfer_syntax().is_htj2k() {
        let n = if color { 3u16 } else { 1 };
        stream = vec![0xff, 0x4f, 0xff, 0x51];
        stream.extend((38 + 3 * n).to_be_bytes());
        stream.extend([
            if ds.transfer_syntax().is_htj2k() {
                0x40
            } else {
                0
            },
            0,
        ]);
        for value in [5u32, 3, 3, 2, 8, 8, 0, 0] {
            stream.extend(value.to_be_bytes());
        }
        stream.extend(n.to_be_bytes());
        for _ in 0..n {
            stream.extend([(stored - 1) as u8, 1, 1]);
        }
        let mct = u8::from(matches!(photo, "YBR_RCT" | "YBR_ICT"));
        let wavelet = u8::from(photo != "YBR_ICT");
        let order = if uid == HTJ2K_LOSSLESS_RPCL {
            stream.extend([0xff, 0x55, 0, 6, 0, 0, 0, 15]);
            2
        } else {
            0
        };
        stream.extend([0xff, 0x52, 0, 12, 0, order, 0, 1, mct, 0, 4, 4, 0, wavelet]);
        stream.extend([0xff, 0x5c, 0, 4, 0x40, 64]);
        stream.extend([0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1, 0xff, 0x93, 0]);
        stream.extend([0xff, 0xd9]);
    }
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(dicos::PixelData::encapsulated(vec![stream], vec![])),
    ));
    ds
}

#[test]
fn checked_jpeg_headers_without_decoding() {
    use transfer::*;
    let image = header_image;
    for (uid, marker) in [
        (JPEG_BASELINE, 0xc0),
        (JPEG_EXTENDED, 0xc1),
        (JPEG_LOSSLESS, 0xc3),
        (JPEG_LOSSLESS_FIRST_ORDER, 0xc3),
        (JPEG_LS_LOSSLESS, 0xf7),
        (JPEG_LS_NEAR_LOSSLESS, 0xf7),
    ] {
        let mut ds = image(uid, "MONOCHROME2", 8, 8);
        let first = jpeg_headers(marker, 8, 1);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
        let sos = first.windows(2).position(|w| w == [255, 218]).unwrap();
        for pos in [0, 11, 13, 14, 16, 18, 19, sos + 1, sos + 5] {
            let mut bad = first.clone();
            bad[pos] ^= 1;
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(
                    vec![first.clone(), bad],
                    vec![],
                )),
            ));
            reject_before_output(&ds);
            let mut bytes = vec![];
            write(&mut bytes, &ds).unwrap();
            assert!(parse_dicos(bytes.as_slice()).is_err(), "{uid} {pos}");
        }
    }
    let mut ds = image(JPEG_LOSSLESS, "RGB", 8, 8);
    for selector in [0x01, 0x40] {
        let mut bytes = jpeg_headers(0xc3, 8, 3);
        let last_scan = bytes.windows(2).rposition(|m| m == [0xff, 0xda]).unwrap();
        bytes[last_scan + 6] = selector;
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![bytes], vec![])),
        ));
        reject_before_output(&ds);
    }
    for (uid, other, marker) in [
        (JPEG_LOSSLESS_FIRST_ORDER, JPEG_LOSSLESS, 0xc3),
        (JPEG_LS_LOSSLESS, JPEG_LS_NEAR_LOSSLESS, 0xf7),
    ] {
        let mut ds = image(uid, "RGB", 8, 8);
        let mut bytes = jpeg_headers(marker, 8, 3);
        let last = bytes.len() - 9;
        bytes[last] = 2;
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![bytes], vec![])),
        ));
        reject_before_output(&ds);
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, other);
        ds.validate_dicos_file().unwrap();
    }
}

#[test]
fn checked_part2_rejects_irreversible_or_custom_coding() {
    use transfer::{JPEG_2000_MC, JPEG_2000_MC_LOSSLESS};
    let mut ds = header_image(JPEG_2000_MC_LOSSLESS, "MONOCHROME2", 8, 8);
    let mut frame = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    frame[6] = 0x81;
    let cod = 45;
    frame[cod + 8] = 4;
    let mcc = cod + 14 + 6;
    frame.splice(
        mcc..mcc,
        [
            0xff, 0x75, 0, 23, 0, 0, 1, 0, 0, 0, 1, // one MCC stage
            3, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, // reversible component wavelet
            0xff, 0x77, 0, 4, 1, 1, // MCO
            0xff, 0x78, 0, 5, 0x80, 1, 7, // shared CBD
        ],
    );
    let replace = |bytes| {
        Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![bytes], vec![])),
        )
    };
    ds.insert(replace(frame.clone()));
    ds.validate_dicos_file().unwrap();
    // Split the MCC inside its component list. Only the first marker carries Ymcc.
    let mut split = frame.clone();
    split[mcc + 3] = 12;
    split[mcc + 8] = 1;
    split.splice(mcc + 14..mcc + 14, [0xff, 0x75, 0, 16, 0, 1, 1]);
    ds.insert(replace(split.clone()));
    ds.validate_dicos_file().unwrap();
    split[mcc + 19] = 2;
    ds.insert(replace(split));
    reject_before_output(&ds);

    // A tile stage replaces the reversible main definition with a 9/7 kernel.
    let mut local = frame.clone();
    let sot = mcc + 38;
    local[sot + 9] += 25;
    local.splice(sot + 12..sot + 12, frame[mcc..mcc + 25].iter().copied());
    ds.insert(replace(local.clone()));
    ds.validate_dicos_file().unwrap();
    local[sot + 12 + 20] = 0;
    ds.insert(replace(local));
    reject_before_output(&ds);

    for (at, value) in [
        (42, 38),
        (43, 0),
        (cod + 13, 0),
        (mcc + 14, 1), // missing input zero
        (mcc + 17, 1), // output beyond CBD
        (mcc + 20, 0),
        (mcc + 20, 2),
        (mcc + 30, 2),
    ] {
        let mut bad = frame.clone();
        bad[at] = value;
        ds.insert(replace(bad));
        reject_before_output(&ds);
    }
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, JPEG_2000_MC);
    frame[mcc + 20] = 0;
    ds.insert(replace(frame.clone()));
    ds.validate_dicos_file().unwrap();
    frame[mcc + 20] = 2;
    ds.insert(replace(frame));
    reject_before_output(&ds);
}

#[test]
fn checked_jpeg2000_coding_styles_without_decoding() {
    use transfer::*;
    for uid in [JPEG_2000_LOSSLESS, HTJ2K_LOSSLESS, HTJ2K_LOSSLESS_RPCL] {
        let mut ds = header_image(uid, "YBR_RCT", 8, 8);
        ds.validate_dicos_file().unwrap();
        let original = ds
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .to_vec();
        let cod = 51 + if uid == HTJ2K_LOSSLESS_RPCL { 8 } else { 0 };
        let sot = cod + 14 + 6;
        let replace = |bytes: Vec<u8>| {
            Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(vec![bytes], vec![])),
            )
        };
        for (at, value) in [
            (cod + 4, 1), // missing explicit precinct table
            (cod + 5, 5), // invalid progression
            (cod + 7, 0), // zero layers
            (cod + 8, 0),
            (cod + 10, 5), // oversized code block
            (cod + 13, 0),
            (cod + 18, 0x41),
            (sot + 9, 13),
            (sot + 9, 16),
            (sot + 10, 1),
            (sot + 11, 2),
            (sot + 5, 1),
            (27, 0),
        ] {
            let mut bad = original.clone();
            bad[at] = value;
            ds.insert(replace(bad));
            reject_before_output(&ds);
            let mut file = vec![];
            write(&mut file, &ds).unwrap();
            assert!(parse(file.as_slice()).is_ok());
            assert!(parse_dicos(file.as_slice()).is_err());
        }
        // A final tile-part may extend to EOC without a declared length.
        let mut open = original.clone();
        open[sot + 9] = 0;
        ds.insert(replace(open));
        ds.validate_dicos_file().unwrap();
        for extra in [
            &[0xff, 0x53, 0, 9, 1, 0, 0, 4, 4, 0, 0][..], // irreversible COC
            &[0xff, 0x5d, 0, 6, 2, 0x41, 0, 0],           // quantized QCC
            &[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1], // independent tile
        ] {
            let mut bad = original.clone();
            bad[sot + 9] += extra.len() as u8;
            if uid == HTJ2K_LOSSLESS_RPCL {
                bad[cod - 1] = bad[sot + 9];
            }
            bad.splice(sot + 12..sot + 12, extra.iter().copied());
            ds.insert(replace(bad));
            reject_before_output(&ds);
        }
        // A tile COD supersedes a main-header COC. A second tile that
        // inherits the original COC still needs its own override.
        let mut two = original.clone();
        two[27] = 4;
        let mut tile = original[sot..sot + 15].to_vec();
        tile[9] += 14;
        tile.splice(12..12, original[cod..cod + 14].iter().copied());
        two.splice(sot..sot + 15, tile.iter().copied());
        two.splice(sot..sot, [0xff, 0x53, 0, 9, 1, 0, 0, 4, 4, 0, 0]);
        if uid == HTJ2K_LOSSLESS_RPCL {
            two.splice(51..cod, [0xff, 0x55, 0, 8, 0, 0, 0, 29, 0, 15]);
        }
        let end = two.len() - 2;
        let mut second = original[sot..sot + 15].to_vec();
        second[5] = 1;
        two.splice(end..end, second);
        ds.insert(replace(two.clone()));
        reject_before_output(&ds);
        tile[5] = 1;
        if uid == HTJ2K_LOSSLESS_RPCL {
            two[60] = 29;
        }
        two.splice(end..end + 15, tile);
        ds.insert(replace(two));
        ds.validate_dicos_file().unwrap();
        ds.insert(replace(original));
        for photo in ["RGB", "YBR_FULL"] {
            ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
            reject_before_output(&ds);
        }
    }
    for uid in [JPEG_2000, HTJ2K] {
        let mut ds = header_image(uid, "YBR_ICT", 8, 8);
        ds.validate_dicos_file().unwrap();
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_RCT");
        reject_before_output(&ds);
    }
}

#[test]
fn checked_rpcl_requires_order_thumbnail_and_complete_tile_lengths() {
    use transfer::*;
    let mut ds = header_image(HTJ2K_LOSSLESS_RPCL, "MONOCHROME2", 8, 8);
    let frame = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap()
        .to_vec();
    let replace = |bytes| {
        Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![bytes], vec![])),
        )
    };
    let tlm = 45;
    let cod = tlm + 8;
    for (at, value) in [
        (tlm + 1, 0x64),
        (tlm + 4, 1),
        (tlm + 5, 0x30),
        (tlm + 7, 14),
        (cod + 5, 0),
    ] {
        let mut bad = frame.clone();
        bad[at] = value;
        ds.insert(replace(bad));
        reject_before_output(&ds);
    }
    let mut poc = frame.clone();
    poc.splice(cod + 14..cod + 14, [0xff, 0x5f, 0, 9, 0, 0, 0, 1, 1, 1, 0]);
    ds.insert(replace(poc));
    reject_before_output(&ds);
    let mut large = frame;
    for offset in [8, 12, 24, 28] {
        large[offset..offset + 4].copy_from_slice(&128u32.to_be_bytes());
    }
    ds.put_u16(tag::COLUMNS, Vr::US, 125);
    ds.put_u16(tag::ROWS, Vr::US, 126);
    ds.insert(replace(large.clone()));
    reject_before_output(&ds);
    large[cod + 9] = 1;
    ds.insert(replace(large));
    ds.validate_dicos_file().unwrap();
}

#[test]
fn checked_codec_pixel_attributes_without_decoding() {
    use transfer::*;
    let image = header_image;
    for uid in [JPEG_2000_LOSSLESS, HTJ2K] {
        let mut ds = image(uid, "MONOCHROME2", 16, 12);
        let first = ds
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .to_vec();
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
        for (offset, mask) in [
            (4, 1),
            (6, 0x40),
            (11, 1),
            (19, 1),
            (23, 1),
            (41, 1),
            (42, 128),
            (42, 1),
            (43, 1),
            (44, 1),
            (45, 0),
        ] {
            let mut second = first.clone();
            if mask == 0 {
                second.truncate(44);
            } else {
                second[offset] ^= mask;
            }
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(
                    vec![first.clone(), second],
                    vec![],
                )),
            ));
            reject_before_output(&ds);
        }
    }
    for (uid, photo, allocated, stored) in [
        (JPEG_LS_LOSSLESS, "RGB", 8, 1),
        (JPEG_LS_NEAR_LOSSLESS, "PALETTE COLOR", 8, 8),
        (JPEG_LS_LOSSLESS, "YBR_FULL_422", 8, 8),
        (JPEG_LOSSLESS, "RGB", 24, 12),
        (JPEG_BASELINE, "MONOCHROME2", 16, 8),
        (JPEG_EXTENDED, "RGB", 8, 8),
        (JPEG_EXTENDED, "MONOCHROME2", 16, 10),
        (RLE_LOSSLESS, "MONOCHROME2", 32, 32),
        (JPEG_2000_LOSSLESS, "YBR_ICT", 8, 8),
        (JPEG_2000, "PALETTE COLOR", 8, 8),
        (JPEG_2000, "RGB", 40, 39),
        (HTJ2K_LOSSLESS_RPCL, "YBR_ICT", 8, 8),
        (HTJ2K, "MONOCHROME2", 1, 1),
        (JPEG_XL_LOSSLESS, "RGB", 8, 7),
        (JPEG_XL, "YBR_FULL", 8, 8),
        (JPEG_XL_JPEG_RECOMPRESSION, "MONOCHROME1", 8, 8),
    ] {
        let ds = image(uid, photo, allocated, stored);
        reject_before_output(&ds);
        let mut bytes = Vec::new();
        write(&mut bytes, &ds).unwrap();
        parse(bytes.as_slice()).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err(), "{uid} {photo}");
    }
    for uid in [
        JPEG_LS_LOSSLESS,
        JPEG_LS_NEAR_LOSSLESS,
        JPEG_LOSSLESS,
        JPEG_LOSSLESS_FIRST_ORDER,
        JPEG_BASELINE,
        JPEG_2000_LOSSLESS,
        JPEG_2000,
        HTJ2K_LOSSLESS,
        HTJ2K_LOSSLESS_RPCL,
        HTJ2K,
        JPEG_XL,
        JPEG_XL_LOSSLESS,
        JPEG_XL_JPEG_RECOMPRESSION,
        RLE_LOSSLESS,
    ] {
        let mut ds = image(uid, "RGB", 8, 8);
        ds.validate_dicos_file().unwrap();
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
        reject_before_output(&ds);
        ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 0);
        ds.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        if uid == RLE_LOSSLESS {
            ds.validate_dicos_file().unwrap();
        } else {
            reject_before_output(&ds);
        }
    }
    for (uid, photo, allocated, stored) in [
        (JPEG_LS_LOSSLESS, "PALETTE COLOR", 8, 2),
        (JPEG_EXTENDED, "MONOCHROME1", 16, 12),
        (JPEG_2000_LOSSLESS, "MONOCHROME2", 1, 1),
        (HTJ2K, "YBR_ICT", 40, 38),
        (JPEG_XL_JPEG_RECOMPRESSION, "YBR_FULL_422", 8, 8),
        (JPEG_XL, "XYB", 24, 24),
    ] {
        image(uid, photo, allocated, stored)
            .validate_dicos_file()
            .unwrap();
    }
}

#[cfg(feature = "jpeg2k")]
#[test]
fn boxed_jp2_requires_permissive_io() {
    let image = dicos::GrayImage::new(8, 8, 117);
    let mut ds = fixture(DicosStorage::Ct);
    ds.set_gray_frames(
        std::slice::from_ref(&image),
        16,
        transfer::JPEG_2000_LOSSLESS,
    )
    .unwrap();
    ds.validate_dicos_file().unwrap();
    let raw = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    let planes = jpeg2k::decode_planar(raw, Default::default()).unwrap();
    let mut jp2 = Vec::new();
    jpeg2k::encode_jp2_planar(
        &planes,
        jpeg2k::Jp2ColorSpace::Gray,
        &Default::default(),
        &mut jp2,
    )
    .unwrap();
    assert_eq!(
        dicos::codec_registry::decode_frame_sniffed(&jp2, 8, 8).unwrap(),
        image.data()
    );
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(dicos::PixelData::encapsulated(vec![jp2], vec![])),
    ));
    reject_before_output(&ds);
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    assert_eq!(
        parse(bytes.as_slice()).unwrap().gray_frame(0).unwrap(),
        image
    );
    assert!(parse_dicos(bytes.as_slice()).is_err());
}

#[cfg(feature = "jpeg2k")]
#[test]
fn checked_part2_checks_every_collection_output() {
    use dicos::{GrayImage, PixelData};
    for uid in [transfer::JPEG_2000_MC_LOSSLESS, transfer::JPEG_2000_MC] {
        let mut ds = fixture(DicosStorage::Ct);
        let frames = [GrayImage::new(8, 8, 13), GrayImage::new(8, 8, 14)];
        ds.set_gray_frames(&frames, 12, uid).unwrap();
        let stream = |ds: &Dataset| {
            ds.pixel_data()
                .unwrap()
                .encapsulated_frame(0)
                .unwrap()
                .to_vec()
        };
        let first = stream(&ds);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "4");
        let mut other = Dataset::new();
        other.set_gray_frames(&frames, 11, uid).unwrap();
        let shallower = stream(&other);
        other
            .set_signed_gray_frames(
                &[GrayImage::new(8, 8, -1), GrayImage::new(8, 8, 0)],
                12,
                uid,
            )
            .unwrap();
        for (second, valid) in [
            (first.clone(), true),
            (shallower, false),
            (stream(&other), false),
        ] {
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(PixelData::encapsulated(vec![first.clone(), second], vec![])),
            ));
            if valid {
                ds.validate_dicos_file().unwrap();
                assert_eq!(ds.gray_frame(3).unwrap(), frames[1]);
            } else {
                reject_before_output(&ds);
                let mut bytes = Vec::new();
                write(&mut bytes, &ds).unwrap();
                assert!(parse_dicos(bytes.as_slice()).is_err());
            }
        }
    }
}

#[test]
fn typed_dates_times_and_route_timestamps() {
    use dicos::{DicomDate, DicomDateTime, DicomTime};
    let mut ds = fixture(DicosStorage::Ct);
    let date = DicomDate::parse("20000229").unwrap();
    let time = DicomTime::parse("010203.001200 ").unwrap();
    assert_eq!(time.fraction, Some("001200"));
    ds.set_date(tag::CONTENT_DATE, date).unwrap();
    ds.set_time(tag::CONTENT_TIME, time).unwrap();
    ds.set_date_time(tag::ACQUISITION_DATE_TIME, date.at(time))
        .unwrap();
    assert_eq!(
        ds.get_string(tag::ACQUISITION_DATE_TIME),
        Some("20000229010203.001200")
    );
    let mut item = Dataset::new();
    let start = DicomDateTime::parse("200002-0330").unwrap();
    let end = DicomDateTime {
        offset_minutes: Some(345),
        ..date.at(time)
    };
    item.set_date_time(tag::ROUTE_SEGMENT_START_TIME, start)
        .unwrap();
    item.set_date_time(tag::ROUTE_SEGMENT_END_TIME, end)
        .unwrap();
    ds.put_sequence(tag::ROUTE_SEGMENT_SEQUENCE, vec![item]);
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        let mut bytes = vec![];
        write_dicos(&mut bytes, &ds).unwrap();
        let parsed = parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.date(tag::CONTENT_DATE).unwrap(), Some(date));
        assert_eq!(parsed.time(tag::CONTENT_TIME).unwrap(), Some(time));
        let route = &parsed.get_sequence(tag::ROUTE_SEGMENT_SEQUENCE).unwrap()[0];
        assert_eq!(
            route.date_time(tag::ROUTE_SEGMENT_START_TIME).unwrap(),
            Some(start)
        );
        assert_eq!(
            route.get_string(tag::ROUTE_SEGMENT_END_TIME),
            Some("20000229010203.001200+0545")
        );
        assert_eq!(
            route.date_time(tag::ROUTE_SEGMENT_END_TIME).unwrap(),
            Some(end)
        );
    }
    for raw in ["00", "0012", "235960", "000000.0", "000000.000000"] {
        let t = DicomTime::parse(raw).unwrap();
        ds.set_time(tag::STUDY_TIME, t).unwrap();
        assert_eq!(ds.get_string(tag::STUDY_TIME), Some(raw));
        assert_eq!(ds.time(tag::STUDY_TIME).unwrap(), Some(t));
    }
}

#[test]
fn typed_temporal_errors_preserve_existing_values() {
    use dicos::{DicomDate, DicomDateTime, DicomTime};
    let mut ds = Dataset::new();
    assert_eq!(ds.date(tag::STUDY_DATE).unwrap(), None);
    ds.put_string(tag::STUDY_TIME, Vr::TM, "");
    assert_eq!(ds.time(tag::STUDY_TIME).unwrap(), None);
    ds.put_string(tag::TIME_OF_LAST_CALIBRATION, Vr::TM, r"00\12");
    assert!(ds.time(tag::TIME_OF_LAST_CALIBRATION).is_err());
    for raw in [
        "2024",
        "20230229",
        "19000229",
        "20240230",
        "2024.01.01",
        "20240101 ",
    ] {
        assert!(DicomDate::parse(raw).is_none(), "{raw}");
    }
    for raw in [
        " 120000",
        "240000",
        "1260",
        "125961",
        "12.1",
        "120000.0000000",
        "12:34:56",
    ] {
        assert!(DicomTime::parse(raw).is_none(), "{raw}");
    }
    let date = DicomDate::parse("20240229").unwrap();
    let time = DicomTime::parse("235959.01").unwrap();
    let dt = date.at(time);
    ds.set_date(tag::STUDY_DATE, date).unwrap();
    ds.set_time(tag::STUDY_TIME, time).unwrap();
    ds.set_date_time(tag::ALARM_DECISION_TIME, dt).unwrap();
    assert!(ds.set_date(tag::STUDY_TIME, date).is_err());
    assert!(ds
        .set_date(tag::STUDY_DATE, DicomDate { year: 1900, ..date })
        .is_err());
    for bad in [
        DicomTime { hour: 24, ..time },
        DicomTime {
            minute: None,
            ..time
        },
        DicomTime {
            fraction: Some(""),
            ..time
        },
        DicomTime {
            second: None,
            ..time
        },
    ] {
        assert!(ds.set_time(tag::STUDY_TIME, bad).is_err());
    }
    for bad in [
        DicomDateTime { month: None, ..dt },
        DicomDateTime { year: 10000, ..dt },
        DicomDateTime {
            offset_minutes: Some(i16::MIN),
            ..dt
        },
        DicomDateTime {
            fraction: Some("1234567"),
            ..dt
        },
    ] {
        assert!(ds.set_date_time(tag::ALARM_DECISION_TIME, bad).is_err());
    }
    assert_eq!(ds.date(tag::STUDY_DATE).unwrap(), Some(date));
    assert_eq!(ds.time(tag::STUDY_TIME).unwrap(), Some(time));
    assert_eq!(ds.date_time(tag::ALARM_DECISION_TIME).unwrap(), Some(dt));
}

#[test]
fn checked_equipment_calibrations_are_paired_and_ordered() {
    for (dates, times) in [
        ("", "120000"),
        (r"20251231\20260101", "12"),
        ("20260101", r"09\10"),
        (r"20260101\20251231", ""),
        (r"20260101\20260101", r"100000.2\100000.10"),
        (r"20260101\20260101\20260101", r"1059\10\1020"),
        (r"20260101\\20260102", r"10\11\12"),
        (r"20260102\\20260101", r"10\\12"),
    ] {
        let mut ds = fixture(DicosStorage::Ct);
        ds.put_string(tag::DATE_OF_LAST_CALIBRATION, Vr::DA, dates);
        ds.put_string(tag::TIME_OF_LAST_CALIBRATION, Vr::TM, times);
        ds.validate_standard_attributes().unwrap();
        reject_before_output(&ds);
        let mut bytes = vec![];
        write(&mut bytes, &ds).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err(), "{dates} {times}");
        assert!(parse(bytes.as_slice()).is_ok());
    }
}

#[test]
fn calibration_history_preserves_slots_and_precision() {
    use dicos::{DicomDate, DicomTime, EquipmentCalibration};
    let history = [
        ("20240229", "235959.100000"),
        ("20240229", "23"),
        ("", ""),
        ("20240301", "00"),
        ("20240301", "000001.010"),
        ("20240302", ""),
    ]
    .map(|(d, t)| EquipmentCalibration {
        date: DicomDate::parse(d),
        time: DicomTime::parse(t),
    });
    let mut ds = fixture(DicosStorage::Ct);
    ds.put_string(tag::DATE_TIME_OF_LAST_CALIBRATION, Vr::DT, "2024");
    ds.set_calibrations(&history).unwrap();
    assert_eq!(ds.calibrations().unwrap(), history);
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::DEFLATED_EXPLICIT_VR,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        let mut bytes = vec![];
        write_dicos(&mut bytes, &ds).unwrap();
        let parsed = parse_dicos(bytes.as_slice()).unwrap();
        assert_eq!(parsed.calibrations().unwrap(), history);
        assert_eq!(
            parsed
                .get(tag::TIME_OF_LAST_CALIBRATION)
                .unwrap()
                .value
                .as_strings()
                .unwrap(),
            ["235959.100000", "23", "", "00", "000001.010", ""]
        );
    }
    let mut bad = history;
    bad[2].time = DicomTime::parse("12");
    assert!(ds.set_calibrations(&bad).is_err());
    bad[2] = history[2];
    bad[4].time.as_mut().unwrap().hour = 24;
    assert!(ds.set_calibrations(&bad).is_err());
    bad[4] = history[4];
    bad.reverse();
    assert!(ds.set_calibrations(&bad).is_err());
    assert_eq!(ds.calibrations().unwrap(), history);
    let dates = history.map(|e| EquipmentCalibration {
        date: e.date,
        time: None,
    });
    ds.set_calibrations(&dates).unwrap();
    assert_eq!(ds.calibrations().unwrap(), dates);
    assert!(!ds.contains(tag::TIME_OF_LAST_CALIBRATION));
    ds.set_calibrations(&[]).unwrap();
    assert!(ds.calibrations().unwrap().is_empty());
    assert!(!ds.contains(tag::DATE_OF_LAST_CALIBRATION));
    assert_eq!(
        ds.get_string(tag::DATE_TIME_OF_LAST_CALIBRATION),
        Some("2024")
    );
    ds.put_string(tag::DATE_OF_LAST_CALIBRATION, Vr::DA, r"\\");
    ds.put_string(tag::TIME_OF_LAST_CALIBRATION, Vr::TM, r"\");
    assert!(ds.calibrations().unwrap().is_empty());
}

#[test]
fn checked_jpeg_deferred_dimensions() {
    use transfer::*;
    for (uid, marker) in [
        (JPEG_BASELINE, 0xc0),
        (JPEG_EXTENDED, 0xc1),
        (JPEG_LOSSLESS, 0xc3),
        (JPEG_LS_LOSSLESS, 0xf7),
    ] {
        let mut ds = header_image(uid, "MONOCHROME2", 8, 8);
        let mut check = |frame: Vec<u8>, valid: bool| {
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(vec![frame], vec![])),
            ));
            if valid {
                let mut out = vec![];
                write_dicos(&mut out, &ds).unwrap();
                parse_dicos(out.as_slice()).unwrap();
            } else {
                reject_before_output(&ds);
            }
        };
        let mut stream = jpeg_headers(marker, 8, 1);
        for n in 0..stream.len() {
            check(stream[..n].to_vec(), false);
        }
        stream[16] = 0;
        check(stream.clone(), false);
        let end = stream.len() - 2;
        stream.splice(end..end, [0xff, 0xdc, 0, 4, 0, 1]);
        check(stream.clone(), true);
        let mut revised = stream.clone();
        revised[16] = 9;
        check(revised.clone(), marker != 0xf7);
        revised.splice(end..end, [0xff, 0xfe, 0, 2]);
        check(revised, false);
        if marker != 0xf7 {
            let mut longer = stream.clone();
            longer[end + 3] = 6;
            longer.splice(end + 6..end + 6, [0xff, 0xd9]);
            check(longer, true);
        }
        stream[end + 5] = 2;
        check(stream, false);
        if marker == 0xf7 {
            let mut extended = jpeg_headers(marker, 8, 1);
            extended[16] = 0;
            extended[18] = 0;
            extended.splice(23..23, [0xff, 0xf8, 0, 10, 4, 3, 0, 0, 1, 0, 0, 2]);
            check(extended.clone(), true);
            // T.87 Table C.5 allows another LSE to complete a zero Ye.
            let mut pending = extended.clone();
            pending[31] = 0;
            let complete = [0xff, 0xf8, 0, 8, 4, 2, 0, 1, 0, 2];
            let mut direct = jpeg_headers(marker, 8, 1);
            direct[16] = 0;
            let mut early = direct.clone();
            early.splice(23..23, complete);
            check(early, true);
            let end = direct.len() - 2;
            direct.splice(end..end, complete);
            check(direct, true);
            for pos in [35, pending.len() - 2] {
                let mut frame = pending.clone();
                frame.splice(pos..pos, complete);
                check(frame.clone(), true);
                for (field, value) in [(7, 0), (7, 2), (9, 3)] {
                    let mut bad = frame.clone();
                    bad[pos + field] = value;
                    check(bad, false);
                }
                frame.splice(pos..pos, complete);
                check(frame, false);
            }
            let end = pending.len() - 2;
            pending.splice(end..end, [0xff, 0xfe, 0, 2].into_iter().chain(complete));
            check(pending, false);
            extended[29] = 1;
            check(extended, false);
        }
    }
}

#[test]
fn checked_lossy_compression_history() {
    use dicos::LossyCompressionStep;
    use tag::{
        LOSSY_IMAGE_COMPRESSION as FLAG, LOSSY_IMAGE_COMPRESSION_METHOD as METHOD,
        LOSSY_IMAGE_COMPRESSION_RATIO as RATIO,
    };
    let mut ds = fixture(DicosStorage::Ct);
    assert_eq!(ds.has_lossy_compression().unwrap(), None);
    ds.put_string(FLAG, Vr::CS, "00");
    assert_eq!(ds.has_lossy_compression().unwrap(), Some(false));
    ds.put_string(FLAG, Vr::CS, "01");
    assert!(ds.lossy_compression_steps().unwrap().is_empty());
    assert_eq!(ds.has_lossy_compression().unwrap(), Some(true));
    ds.remove(FLAG);
    ds.put_string(METHOD, Vr::CS, "VENDOR_X\\\\ISO_10918_1");
    ds.put_string(RATIO, Vr::DS, "\\2.500E+1\\0.125");
    let expected = [
        LossyCompressionStep {
            method: Some("VENDOR_X"),
            ratio: None,
        },
        LossyCompressionStep {
            method: None,
            ratio: Some(25.),
        },
        LossyCompressionStep {
            method: Some("ISO_10918_1"),
            ratio: Some(0.125),
        },
    ];
    assert_eq!(ds.lossy_compression_steps().unwrap(), expected);
    for uid in [
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        let parsed = parse_dicos(encoded(&ds).as_slice()).unwrap();
        assert_eq!(parsed.lossy_compression_steps().unwrap(), expected);
        assert_eq!(parsed.has_lossy_compression().unwrap(), Some(true));
    }
    for (key, vr, value) in [
        (FLAG, Vr::CS, "00"),
        (FLAG, Vr::CS, "02"),
        (FLAG, Vr::CS, "01\\01"),
        (METHOD, Vr::CS, "ISO_10918_1"),
        (RATIO, Vr::DS, "1\\2"),
        (RATIO, Vr::DS, "0\\1\\2"),
        (RATIO, Vr::DS, "1\\2\\1e999"),
        (RATIO, Vr::DS, "1\\-2\\3"),
    ] {
        let mut bad = ds.clone();
        bad.put_string(key, vr, value);
        assert!(bad.lossy_compression_steps().is_err(), "{value}");
        reject_before_output(&bad);
        let mut bytes = vec![];
        write(&mut bytes, &bad).unwrap();
        parse(bytes.as_slice()).unwrap();
        assert!(parse_dicos(bytes.as_slice()).is_err());
    }
    for syntax in [
        transfer::JPEG_BASELINE,
        transfer::JPEG_EXTENDED,
        transfer::JPEG_XL_JPEG_RECOMPRESSION,
    ] {
        let photo = if syntax == transfer::JPEG_EXTENDED {
            "MONOCHROME2"
        } else {
            "RGB"
        };
        let mut jpeg = header_image(syntax, photo, 8, 8);
        jpeg.validate_dicos_file().unwrap();
        jpeg.put_string(FLAG, Vr::CS, "00");
        reject_before_output(&jpeg);
    }
}

#[test]
fn checked_jpegls_requires_embedded_mapping_tables() {
    let mut ds = header_image(transfer::JPEG_LS_LOSSLESS, "MONOCHROME2", 8, 2);
    let mut stream = jpeg_headers(0xf7, 2, 1);
    stream[29] = 7; // SOS mapping selector
    let mut check = |segments: &[u8], valid| {
        let mut frame = stream.clone();
        frame.splice(23..23, segments.iter().copied());
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![frame], vec![])),
        ));
        if valid {
            parse_dicos(encoded(&ds).as_slice()).unwrap();
        } else {
            reject_before_output(&ds);
        }
    };
    check(&[], false);
    let table = [255, 248, 0, 7, 2, 7, 1, 11, 12];
    let continuation = [255, 248, 0, 7, 3, 7, 1, 13, 14];
    check(&table, false);
    check(&continuation, false);
    let mut joined = [table, continuation].concat();
    check(&joined, true);
    for (i, value) in [(5, 0), (6, 0), (14, 8), (15, 2), (13, 2)] {
        let mut bad = joined.clone();
        bad[i] = value;
        check(&bad, false);
    }
    joined.extend([255, 248, 0, 13, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    check(&joined, false); // MAXVAL 2 requires only three entries
    check(
        &[
            255, 248, 0, 13, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 255, 248, 0, 8, 2, 7, 1, 1, 2, 3,
        ],
        true,
    );
}

#[test]
fn embed_jpegls_without_pixel_decoder() {
    let table = [255, 248, 0, 7, 2, 7, 1, 11, 12];
    let continuation = [255, 248, 0, 7, 3, 7, 1, 13, 14];
    let mut spec = vec![255, 216, 255, 254, 0, 3, 42];
    spec.extend(table);
    spec.extend(continuation);
    spec.extend([255, 217]);
    for uid in [transfer::JPEG_LS_LOSSLESS, transfer::JPEG_LS_NEAR_LOSSLESS] {
        let mut ds = header_image(uid, "MONOCHROME2", 8, 2);
        let mut frame = jpeg_headers(0xf7, 2, 1);
        frame[29] = 7;
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![frame.clone()], vec![])),
        ));
        let original = ds.clone();
        for (offset, value) in [(12, 0), (21, 8), (22, 2), (20, 2)] {
            let mut bad = spec.clone();
            bad[offset] = value;
            assert!(ds.embed_jpeg_tables(0, &bad).is_err());
            assert_eq!(ds, original);
        }
        ds.embed_jpeg_tables(0, &spec).unwrap();
        // Preserve the leading APP1 segment and omit the table stream comment.
        frame.splice(10..10, [table, continuation].concat());
        assert_eq!(
            ds.pixel_data().unwrap().encapsulated_frame(0).unwrap(),
            frame
        );
        let complete = ds.clone();
        ds.embed_jpeg_tables(0, &spec).unwrap();
        assert_eq!(ds, complete);
        parse_dicos(encoded(&ds).as_slice()).unwrap();
    }
}

#[test]
fn checked_jpeg_icc_segments_and_dataset_padding() {
    let frame = |parts: &[(u8, u8, &[u8])]| {
        let mut bytes = jpeg_headers(0xc3, 8, 3);
        for &(seq, count, payload) in parts {
            let mut marker = vec![0xff, 0xe2];
            marker.extend(((payload.len() + 16) as u16).to_be_bytes());
            marker.extend(b"ICC_PROFILE\0");
            marker.extend([seq, count]);
            marker.extend(payload);
            bytes.splice(2..2, marker);
        }
        bytes
    };
    let mut ds = header_image(transfer::JPEG_LOSSLESS, "RGB", 8, 8);
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let with_frame = |data| {
        let mut copy = ds.clone();
        copy.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(
                vec![frame(&[]), data],
                vec![],
            )),
        ));
        copy
    };
    // Split the size field across APP2 markers in reverse order.
    let mut profile = vec![0; 133];
    profile[3] = 133;
    profile[132] = 7;
    let mut good = with_frame(frame(&[(1, 2, &profile[..2]), (2, 2, &profile[2..])]));
    assert!(good.jpeg_icc_profile(0).unwrap().is_none());
    assert!(good.jpeg_icc_profile(2).is_err());
    assert_eq!(good.jpeg_icc_profile(1).unwrap().unwrap().as_ref(), profile);
    good.validate_dicos_file().unwrap();
    let set = |ds: &mut Dataset, bytes: &[u8]| {
        ds.insert(Element::new(
            tag::ICC_PROFILE,
            Vr::OB,
            Value::Bytes(bytes.to_vec()),
        ))
    };
    set(&mut good, &profile);
    let mut file = vec![];
    write_dicos(&mut file, &good).unwrap();
    let parsed = parse_dicos(file.as_slice()).unwrap();
    profile.push(0);
    assert_eq!(parsed.icc_profile().unwrap().unwrap(), profile);
    for i in [0, 132, 133] {
        profile[i] ^= 1;
        set(&mut good, &profile);
        reject_before_output(&good);
        profile[i] ^= 1;
    }
    // A final zero inside the declared size must also be in APP2.
    profile[3] = 134;
    let mut short = with_frame(frame(&[(1, 1, &profile[..133])]));
    set(&mut short, &profile);
    reject_before_output(&short);
    let mut exact = with_frame(frame(&[(1, 1, &profile)]));
    set(&mut exact, &profile);
    exact.validate_dicos_file().unwrap();
    for data in [
        frame(&[(1, 2, b"a")]),
        frame(&[(0, 1, b"a")]),
        frame(&[(2, 1, b"a")]),
        frame(&[(1, 2, b"a"), (1, 2, b"b")]),
        frame(&[(1, 2, b"a"), (2, 3, b"b")]),
        frame(&[(1, 1, b"")]),
    ] {
        let bad = with_frame(data);
        assert!(bad.jpeg_icc_profile(1).is_err());
        reject_before_output(&bad);
    }
}

#[cfg(feature = "jpegls")]
#[test]
fn checked_jpegls_deferred_lse_roundtrip() {
    let mut ds = fixture(DicosStorage::Ct);
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(12);
    opts.defer_height_lse = true;
    let image = dicos::GrayImage::from_data(3, 2, vec![0, 4095, 123, 7, 3210, 42]).unwrap();
    ds.set_jpegls_gray_frames(std::slice::from_ref(&image), &opts)
        .unwrap();
    let file = encoded(&ds);
    let parsed = parse_dicos(file.as_slice()).unwrap();
    assert_eq!(parsed.gray_frame(0).unwrap(), image);
}

#[test]
fn checked_jpeg_tables_are_local_to_each_frame_and_scan() {
    use transfer::*;
    for (uid, marker) in [
        (JPEG_BASELINE, 0xc0),
        (JPEG_EXTENDED, 0xc1),
        (JPEG_LOSSLESS, 0xc3),
        (JPEG_LOSSLESS_FIRST_ORDER, 0xc3),
    ] {
        let mut ds = header_image(uid, "RGB", 8, 8);
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
        let frame = jpeg_headers(marker, 8, 3);
        let start = frame.windows(2).position(|w| w == [255, 218]).unwrap();
        let last = frame.windows(2).rposition(|w| w == [255, 218]).unwrap();
        let mut check = |second: Vec<u8>| {
            ds.insert(Element::new(
                tag::PIXEL_DATA,
                Vr::OB,
                Value::PixelData(dicos::PixelData::encapsulated(
                    vec![frame.clone(), second],
                    vec![],
                )),
            ));
            reject_before_output(&ds);
        };
        let mut missing = frame.clone();
        let tables: Vec<_> = missing.drain(29..start).collect();
        check(missing.clone());
        let second_scan = missing
            .windows(2)
            .enumerate()
            .filter(|(_, w)| *w == [255, 218])
            .nth(1)
            .unwrap()
            .0;
        missing.splice(second_scan..second_scan, tables);
        check(missing);
        let mut unavailable = frame.clone();
        unavailable[last + 6] = 0x10;
        check(unavailable);
        if marker != 0xc3 {
            let mut bad_ac = frame.clone();
            bad_ac[last + 6] = 1;
            check(bad_ac);
            let mut bad_quant = frame.clone();
            bad_quant[28] = 1;
            check(bad_quant);
        }
    }
}
