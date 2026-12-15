use dicos::{parse, tag, transfer, write_fragmented, Dataset, Element, PixelData, Value, Vr};

fn dataset(uid: &str, frames: Vec<Vec<u8>>, offsets: Vec<u32>) -> Dataset {
    let mut ds = Dataset::new();
    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OW,
        Value::PixelData(PixelData::encapsulated(frames, offsets)),
    ));
    ds
}

#[test]
fn offsets_include_item_headers_and_only_trailing_padding() {
    let mut ds = dataset(
        transfer::JPEG_LOSSLESS,
        vec![vec![1, 2, 3, 4, 5, 6, 7], vec![8, 9, 10, 11], vec![12]],
        vec![],
    );
    ds.set_extended_offsets().unwrap();
    ds.insert(Element::new(
        tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
        Vr::UV,
        Value::U64(0),
    ));
    let before = ds.clone();
    let mut file = vec![];
    assert_eq!(
        write_fragmented(&mut file, &ds, 4).unwrap(),
        file.len() as u64
    );
    assert_eq!(ds, before);
    let marker = b"\xe0\x7f\x10\x00OB\0\0\xff\xff\xff\xff";
    let start = file
        .windows(marker.len())
        .position(|w| w == marker)
        .unwrap()
        + marker.len();
    let mut expected = vec![];
    for item in [
        &[0, 0, 0, 0, 24, 0, 0, 0, 36, 0, 0, 0][..],
        &[1, 2, 3, 4],
        &[5, 6, 7, 0],
        &[8, 9, 10, 11],
        &[12, 0],
    ] {
        expected.extend_from_slice(&[254, 255, 0, 224]);
        expected.extend_from_slice(&(item.len() as u32).to_le_bytes());
        expected.extend_from_slice(item);
    }
    expected.extend_from_slice(&[254, 255, 221, 224, 0, 0, 0, 0]);
    assert_eq!(&file[start..], expected);
    let parsed = parse(file.as_slice()).unwrap();
    assert_eq!(parsed.number_of_frames(), 3);
    assert!(!parsed.contains(tag::EXTENDED_OFFSET_TABLE));
    assert!(!parsed.contains(tag::EXTENDED_OFFSET_TABLE_LENGTHS));
    assert_eq!(
        parsed
            .get(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH)
            .unwrap()
            .value,
        Value::U64(13)
    );
    let pd = parsed.pixel_data().unwrap();
    assert_eq!(pd.offsets(), [0, 24, 36]);
    assert_eq!(pd.encapsulated_frame(2).unwrap(), [12]);
}

#[test]
fn split_marker_and_stale_offsets() {
    for uid in [
        transfer::JPEG_BASELINE,
        transfer::JPEG_EXTENDED,
        transfer::JPEG_LOSSLESS,
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        transfer::JPEG_LS_LOSSLESS,
        transfer::JPEG_LS_NEAR_LOSSLESS,
        transfer::JPEG_2000_LOSSLESS,
        transfer::JPEG_2000,
    ] {
        let frame = vec![255, 216, 3, 255, 217];
        let ds = dataset(uid, vec![frame.clone(); 2], vec![0, 12]);
        let mut file = vec![];
        write_fragmented(&mut file, &ds, 2).unwrap();
        let parsed = parse(file.as_slice()).unwrap();
        let pd = parsed.pixel_data().unwrap();
        assert_eq!(pd.offsets(), [0, 30]);
        for i in 0..2 {
            assert_eq!(
                pd.encapsulated_frame(i).unwrap(),
                [255, 216, 3, 255, 217, 0]
            );
        }
    }
}

#[test]
fn invalid_requests_fail_before_writing() {
    let mut out = vec![];
    let mut ds = dataset(transfer::JPEG_BASELINE, vec![vec![1, 2]], vec![]);
    for limit in [0, 1, 3, usize::MAX] {
        assert!(write_fragmented(&mut out, &ds, limit).is_err());
    }
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    assert!(write_fragmented(&mut out, &ds, 2).is_err());
    for uid in [
        transfer::RLE_LOSSLESS,
        transfer::ENCAPSULATED_UNCOMPRESSED,
        transfer::DEFLATED_IMAGE_FRAME,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        "1.2.3",
    ] {
        let ds = dataset(uid, vec![vec![1, 2, 3, 4]], vec![]);
        assert!(write_fragmented(&mut out, &ds, 2).is_err());
    }
    for frames in [vec![], vec![vec![]]] {
        let ds = dataset(transfer::JPEG_2000, frames, vec![]);
        assert!(write_fragmented(&mut out, &ds, 2).is_err());
    }
    assert!(out.is_empty());
}

#[cfg(any(feature = "jpegli", feature = "jpegls", feature = "jpeg2k"))]
#[test]
fn embedded_markers_survive_empty_table_and_two_byte_fragments() {
    let images = [0, 57].map(|offset| {
        dicos::GrayImage::from_data(13, 11, (0..143).map(|i| (i * 17 + offset) % 256).collect())
            .unwrap()
    });
    for uid in [
        #[cfg(feature = "jpegli")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER,
        #[cfg(feature = "jpegls")]
        transfer::JPEG_LS_LOSSLESS,
        #[cfg(feature = "jpeg2k")]
        transfer::JPEG_2000_LOSSLESS,
    ] {
        let mut ds = Dataset::new();
        ds.set_gray_frames(&images, 8, uid).unwrap();
        let mut streams = ds
            .pixel_data()
            .unwrap()
            .encapsulated_frames()
            .unwrap()
            .to_vec();
        for data in &mut streams {
            // Insert a binary comment after SOI or JPEG 2000 SIZ. The
            // embedded end/start pair straddles an item boundary.
            if uid == transfer::JPEG_2000_LOSSLESS {
                let pos = 4 + usize::from(u16::from_be_bytes([data[4], data[5]]));
                assert_eq!(pos % 2, 1);
                data.splice(
                    pos..pos,
                    [0xff, 0x64, 0, 9, 0, 0, 0, 0xff, 0xd9, 0xff, 0x4f],
                );
            } else {
                data.splice(2..2, [0xff, 0xfe, 0, 6, 0xff, 0xd9, 0xff, 0xd8]);
            }
        }
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(streams, vec![])),
        ));
        let mut file = Vec::new();
        write_fragmented(&mut file, &ds, 2).unwrap();
        // Simulate a producer that omits the Basic Offset Table entries.
        let header = b"\xe0\x7f\x10\x00OB\0\0\xff\xff\xff\xff\xfe\xff\0\xe0";
        let pos = file
            .windows(header.len())
            .position(|w| w == header)
            .unwrap()
            + header.len();
        assert_eq!(&file[pos..pos + 4], &8u32.to_le_bytes());
        file.splice(pos..pos + 12, [0; 4]);
        let parsed = parse(file.as_slice()).unwrap();
        for (i, expected) in images.iter().enumerate() {
            assert_eq!(&parsed.gray_frame(i).unwrap(), expected, "{uid}");
        }
    }
}
