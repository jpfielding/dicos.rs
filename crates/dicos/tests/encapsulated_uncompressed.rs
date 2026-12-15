use dicos::{
    codec_registry, parse, tag, transfer, write, Dataset, Element, GrayImage, PixelData, Value, Vr,
};
const UID: &str = transfer::ENCAPSULATED_UNCOMPRESSED;

fn roundtrip(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    write(&mut bytes, ds).unwrap();
    parse(bytes.as_slice()).unwrap()
}

#[test]
fn odd_native_frames_retain_unpadded_extended_lengths() {
    for (bits, first, second) in [
        (1, vec![1, 0, 1], vec![0, 1, 1]),
        (8, vec![1, 2, 3], vec![4, 5, 6]),
    ] {
        let frames = [first, second].map(|v| GrayImage::from_data(3, 1, v).unwrap());
        let mut ds = Dataset::new();
        ds.set_gray_frames(&frames, bits, UID).unwrap();
        let mut parsed = roundtrip(&ds);
        let n = if bits == 1 { 1 } else { 3 };
        assert_eq!(parsed.get(tag::PIXEL_DATA).unwrap().vr, Vr::OB);
        assert_eq!(
            parsed
                .pixel_data()
                .unwrap()
                .encapsulated_frame(0)
                .unwrap()
                .len(),
            n
        );
        if bits == 1 {
            assert_eq!(
                parsed.pixel_data().unwrap().encapsulated_frame(1).unwrap(),
                [6]
            );
        }
        parsed.set_extended_offsets().unwrap();
        let parsed = roundtrip(&parsed);
        assert_eq!(
            parsed
                .get(tag::EXTENDED_OFFSET_TABLE_LENGTHS)
                .unwrap()
                .value,
            Value::U64s(vec![n as u64; 2])
        );
        assert_eq!(
            parsed.get(tag::EXTENDED_OFFSET_TABLE).unwrap().value,
            Value::U64s(vec![0, n as u64 + 9])
        );
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(&parsed.gray_frame(i).unwrap(), frame);
        }
    }
}

#[test]
fn total_length_excludes_only_the_last_fragment_pad() {
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(3, 1, 1), GrayImage::new(3, 1, 2)];
    ds.set_gray_frames(&frames, 8, UID).unwrap();
    ds.insert(Element::new(
        tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
        Vr::UV,
        Value::U64(0),
    ));
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    let parsed = parse(bytes.as_slice()).unwrap();
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(&parsed.gray_frame(i).unwrap(), frame);
    }
    let pos = bytes
        .windows(6)
        .position(|w| w == [0xe0, 0x7f, 3, 0, b'U', b'V'])
        .unwrap()
        + 12;
    assert_eq!(bytes[pos..pos + 8], 7u64.to_le_bytes());
    bytes[pos] = 8;
    assert!(parse(bytes.as_slice()).is_err());
}

#[test]
fn inconsistent_fragment_metadata_fails_before_output() {
    let mut ds = Dataset::new();
    ds.set_gray_frames(&[GrayImage::new(3, 1, 1)], 8, UID)
        .unwrap();
    let mut bytes = Vec::new();
    write(&mut bytes, &ds).unwrap();
    let pos = bytes
        .windows(8)
        .position(|w| w == [0x28, 0, 0x11, 0, b'U', b'S', 2, 0])
        .unwrap();
    bytes[pos + 8] = 5;
    assert!(parse(bytes.as_slice()).is_err());
    ds.get_mut(tag::PIXEL_DATA).unwrap().vr = Vr::OW;
    let mut out = Vec::new();
    assert!(write(&mut out, &ds).is_err());
    assert!(out.is_empty());
    let elem = ds.get_mut(tag::PIXEL_DATA).unwrap();
    elem.vr = Vr::OB;
    elem.value = Value::PixelData(PixelData::encapsulated(vec![vec![1, 2]], vec![]));
    assert!(ds.gray_frame(0).is_err());
    assert!(write(&mut out, &ds).is_err());
    assert!(out.is_empty());
}

#[test]
fn checked_uncompressed_frames_require_native_color_layout() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.12", "2.25.13")
        .unwrap();
    ds.set_rgb_frames(&[dicos::RgbImage::new(2, 2, [1, 2, 3])], 8, UID)
        .unwrap();
    dicos::write_dicos(&mut Vec::new(), &ds).unwrap();
    for photo in ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"] {
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        let mut bytes = Vec::new();
        assert!(dicos::write_dicos(&mut bytes, &ds).is_err(), "{photo}");
        assert!(bytes.is_empty());
        write(&mut bytes, &ds).unwrap();
        assert!(dicos::parse_dicos(bytes.as_slice()).is_err(), "{photo}");
    }
}

#[test]
fn registry_uses_little_endian_words() {
    let codec = codec_registry::codec_by_name("encapsulated-uncompressed").unwrap();
    assert_eq!(codec.transfer_syntax_uid(), "1.2.840.10008.1.2.1.98");
    let img = GrayImage::from_data(2, 1, vec![0x1234, 0xabcd]).unwrap();
    let mut bytes = Vec::new();
    codec.encode(&img, &mut bytes).unwrap();
    assert_eq!(bytes, [0x34, 0x12, 0xcd, 0xab]);
    assert_eq!(
        codec_registry::decode_frame(&bytes, 2, 1, UID).unwrap(),
        img.data()
    );
    assert!(codec_registry::decode_frame(&bytes, 1, 1, UID).is_err());
}
