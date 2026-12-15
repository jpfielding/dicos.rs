use dicos::{
    parse, tag, transfer, write_implicit_vr, Dataset, Element, GrayImage, PixelData, Tag, Value, Vr,
};

fn encode(ds: &Dataset) -> Vec<u8> {
    let mut file = Vec::new();
    assert_eq!(write_implicit_vr(&mut file, ds).unwrap(), file.len() as u64);
    file
}

#[test]
fn metadata_stays_explicit_and_nested_items_use_implicit_headers() {
    let mut ds = Dataset::new();
    let mut item = Dataset::new();
    item.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "ABC");
    ds.put_sequence(tag::ROUTE_SEGMENT_SEQUENCE, vec![item]);
    let bytes = encode(&ds);
    assert_eq!(&bytes[132..144], b"\x02\0\0\0UL\x04\0\x1a\0\0\0");
    assert_eq!(
        &bytes[144..170],
        b"\x02\0\x10\0UI\x12\x001.2.840.10008.1.2\0"
    );
    assert_eq!(
        &bytes[170..],
        &[
            0x10, 0x40, 10, 0x10, 255, 255, 255, 255, 254, 255, 0, 224, 12, 0, 0, 0, 0x10, 0x40, 7,
            0x10, 4, 0, 0, 0, b'A', b'B', b'C', 32, 254, 255, 221, 224, 0, 0, 0, 0
        ]
    );
    assert_eq!(
        parse(bytes.as_slice())
            .unwrap()
            .get_sequence(tag::ROUTE_SEGMENT_SEQUENCE),
        ds.get_sequence(tag::ROUTE_SEGMENT_SEQUENCE)
    );
}

#[test]
fn signed_pixels_utf8_and_long_values() {
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(3, 1, -2048i16), GrayImage::new(3, 1, 2047)];
    ds.set_signed_gray_frames(&frames, 12, transfer::DEFLATED_EXPLICIT_VR)
        .unwrap();
    ds.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "München");
    ds.insert(Element::new(
        tag::PIXEL_PADDING_VALUE,
        Vr::SS,
        Value::I16(-1),
    ));
    ds.insert(Element::new(
        tag::BOUNDING_POLYGON,
        Vr::FL,
        Value::F32s(vec![1.25; 18000]),
    ));
    ds.insert(Element::new(
        tag::DETECTOR_CALIBRATION_DATA,
        Vr::OB,
        Value::Bytes(vec![17, 18, 19]),
    ));
    let file = encode(&ds);
    assert_eq!(ds.transfer_syntax().uid(), transfer::DEFLATED_EXPLICIT_VR);
    let parsed = parse(file.as_slice()).unwrap();
    assert_eq!(
        parsed.transfer_syntax().uid(),
        transfer::IMPLICIT_VR_LITTLE_ENDIAN
    );
    for key in [
        tag::PIXEL_PADDING_VALUE,
        tag::BOUNDING_POLYGON,
        tag::ROUTE_SEGMENT_ID,
    ] {
        assert_eq!(parsed.get(key), ds.get(key));
    }
    assert_eq!(
        parsed.get(tag::DETECTOR_CALIBRATION_DATA).unwrap().value,
        Value::Bytes(vec![17, 18, 19, 0])
    );
    assert_eq!(
        parsed.gray_frame(0).unwrap().data(),
        &[(-2048i16) as u16; 3]
    );
    assert_eq!(parsed.gray_frame(1).unwrap().data(), &[2047; 3]);
}

#[test]
fn no_silent_reinterpretation_or_encapsulation() {
    for bad in [
        Element::new(
            tag::legacy::ALARM_DECISION,
            Vr::CS,
            Value::Str("TEST".into()),
        ),
        Element::new(
            tag::ROUTE_SEGMENT_ID,
            Vr::SQ,
            Value::Sequence(vec![Dataset::new()]),
        ),
        Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![vec![1, 2]], vec![])),
        ),
    ] {
        let mut child = Dataset::new();
        child.insert(bad);
        let mut ds = Dataset::new();
        ds.put_sequence(tag::SOURCE_IMAGE_SEQUENCE, vec![child]);
        let mut out = Vec::new();
        assert!(write_implicit_vr(&mut out, &ds).is_err());
        assert!(out.is_empty());
    }
    let mut ds = Dataset::new();
    ds.set_gray_frames(
        &[GrayImage::new(3, 1, 7)],
        8,
        transfer::ENCAPSULATED_UNCOMPRESSED,
    )
    .unwrap();
    assert!(write_implicit_vr(&mut Vec::new(), &ds).is_err());
}

#[test]
fn private_sequences_keep_structure_and_opaque_values() {
    let creator = Tag::new(0x0011, 0x0010);
    let seq = Tag::new(0x0011, 0x1010);
    let opaque = Tag::new(0x0011, 0x1011);
    let mut item = Dataset::new();
    item.put_string(creator, Vr::LO, "EXAMPLE");
    item.insert(Element::new(
        opaque,
        Vr::OB,
        Value::Bytes(vec![254, 255, 0, 224, 0, 0, 0, 0]),
    ));
    item.put_string(tag::ROUTE_SEGMENT_ID, Vr::SH, "abc");
    let mut ds = Dataset::new();
    ds.put_string(creator, Vr::LO, "EXAMPLE");
    ds.put_sequence(seq, vec![Dataset::new(), item]);
    let parsed = parse(encode(&ds).as_slice()).unwrap();
    assert_eq!(parsed.get_string(creator), Some("EXAMPLE"));
    let items = parsed.get_sequence(seq).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].get_string(tag::ROUTE_SEGMENT_ID), Some("abc"));
    assert_eq!(items[1].get(opaque).unwrap().vr, Vr::UN);
    assert_eq!(
        items[1].get(opaque).unwrap().value,
        ds.get_sequence(seq).unwrap()[1].get(opaque).unwrap().value
    );
}
