use dicos::{
    parse_dataset, parse_dicos, tag, transfer::*, write_dataset, write_dicos, Dataset,
    DicosStorage, Element, GrayImage, PixelPadding, Value, Vr,
};

fn fixture() -> Dataset {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(DicosStorage::Ct, "2.25.112", "2.25.113")
        .unwrap();
    ds
}

fn round_trip(ds: &Dataset, uid: &str) -> Dataset {
    let mut data = vec![];
    write_dataset(&mut data, ds, uid).unwrap();
    parse_dataset(&data[..], uid).unwrap()
}

#[test]
fn signed_and_unsigned_padding_follows_storage_and_polarity() {
    let mut ds = fixture();
    ds.set_signed_gray_frames(
        &[GrayImage::new(1, 1, -2048)],
        12,
        EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    for (photo, value, end) in [("MONOCHROME2", -2048, -2000), ("MONOCHROME1", 2047, 1931)] {
        ds.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        for limit in [None, Some(end)] {
            let pad = PixelPadding::Integer { value, limit };
            ds.set_pixel_padding(Some(pad)).unwrap();
            assert_eq!(ds.get(tag::PIXEL_PADDING_VALUE).unwrap().vr, Vr::SS);
            for uid in [
                IMPLICIT_VR_LITTLE_ENDIAN,
                EXPLICIT_VR_LITTLE_ENDIAN,
                EXPLICIT_VR_BIG_ENDIAN,
                DEFLATED_EXPLICIT_VR,
            ] {
                let parsed = round_trip(&ds, uid);
                assert_eq!(parsed.pixel_padding().unwrap(), Some(pad));
                assert_eq!(parsed.gray_frame(0).unwrap().data()[0] as i16, -2048);
            }
        }
        let before = ds.clone();
        for (value, limit) in [(end, Some(value)), (-2049, None), (2048, None)] {
            assert!(ds
                .set_pixel_padding(Some(PixelPadding::Integer { value, limit }))
                .is_err());
            assert_eq!(ds, before);
        }
    }
    ds.set_pixel_padding(None).unwrap();
    assert_eq!(ds.pixel_padding().unwrap(), None);
    ds.set_gray_frames(
        &[GrayImage::new(2, 1, 65535)],
        16,
        ENCAPSULATED_UNCOMPRESSED,
    )
    .unwrap();
    let pad = PixelPadding::Integer {
        value: 65535,
        limit: None,
    };
    ds.set_pixel_padding(Some(pad)).unwrap();
    assert_eq!(ds.get(tag::PIXEL_PADDING_VALUE).unwrap().vr, Vr::US);
    let mut data = vec![];
    write_dicos(&mut data, &ds).unwrap();
    assert_eq!(
        parse_dicos(&data[..]).unwrap().pixel_padding().unwrap(),
        Some(pad)
    );
}

#[test]
fn floating_point_padding_preserves_ieee_bits() {
    let mut ds = fixture();
    ds.set_float_frames(&[GrayImage::new(2, 1, 4.0)]).unwrap();
    let nan = f32::from_bits(0x7fc00001);
    ds.set_pixel_padding(Some(PixelPadding::Float {
        value: nan,
        limit: nan,
    }))
    .unwrap();
    let mut data = vec![];
    write_dicos(&mut data, &ds).unwrap();
    let parsed = parse_dicos(&data[..]).unwrap();
    let Some(PixelPadding::Float { value, limit }) = parsed.pixel_padding().unwrap() else {
        panic!()
    };
    assert_eq!(
        (value.to_bits(), limit.to_bits()),
        (nan.to_bits(), nan.to_bits())
    );
    ds.set_double_float_frames(&[GrayImage::new(2, 1, 2.)])
        .unwrap();
    assert_eq!(ds.pixel_padding().unwrap(), None);
    let pad = PixelPadding::DoubleFloat {
        value: f64::NEG_INFINITY,
        limit: -1e99,
    };
    ds.set_pixel_padding(Some(pad)).unwrap();
    for uid in [IMPLICIT_VR_LITTLE_ENDIAN, EXPLICIT_VR_BIG_ENDIAN] {
        assert_eq!(round_trip(&ds, uid).pixel_padding().unwrap(), Some(pad));
    }
    ds.remove(tag::DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT);
    assert!(ds.validate_dicos_file().is_err());
}

#[test]
fn wrong_vr_or_missing_value_fails_checked_io() {
    let mut ds = fixture();
    ds.set_gray_frames(&[GrayImage::new(2, 1, 1)], 8, EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    ds.put_u16(tag::PIXEL_PADDING_RANGE_LIMIT, Vr::US, 2);
    assert!(ds.pixel_padding().is_err());
    ds.insert(Element::new(
        tag::PIXEL_PADDING_VALUE,
        Vr::SS,
        Value::I16(1),
    ));
    assert!(ds.validate_dicos_file().is_err());
    ds.put_u16(tag::PIXEL_PADDING_VALUE, Vr::US, 1);
    ds.validate_dicos_file().unwrap();
    ds.insert(Element::new(
        tag::FLOAT_PIXEL_PADDING_VALUE,
        Vr::FL,
        Value::F32(0.),
    ));
    assert!(ds.pixel_padding().is_err());
    let mut out = vec![];
    assert!(write_dicos(&mut out, &ds).is_err());
    assert!(out.is_empty());
}
