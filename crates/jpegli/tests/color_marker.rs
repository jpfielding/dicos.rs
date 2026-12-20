#![cfg(feature = "encode")]
use jpegli::{
    decode_planes, encode_abbreviated, encode_planes, read_adobe_header, read_jfif_header,
    write_marker, AdobeHeader, ColorMarker, Component, EncodeOptions, HuffmanTables, JfifHeader,
};

fn planes(count: u8) -> Vec<Component> {
    (1..=count)
        .map(|id| Component {
            id,
            sampling: (1, 1),
            samples: vec![u16::from(id), 127, 255],
        })
        .collect()
}

fn options(marker: ColorMarker) -> EncodeOptions {
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.color_marker = marker;
    opts
}

#[test]
fn marker_defaults_and_suppression() {
    assert_eq!(EncodeOptions::default().color_marker, ColorMarker::Auto);
    assert_eq!(
        AdobeHeader::default(),
        AdobeHeader {
            version: 100,
            flags0: 0,
            flags1: 0,
            transform: 0
        }
    );
    for count in 1..=4 {
        let input = planes(count);
        for marker in [ColorMarker::Auto, ColorMarker::None] {
            let jfif = (count == 1 && marker == ColorMarker::Auto).then(JfifHeader::default);
            let mut bytes = Vec::new();
            encode_planes(&input, 3, 1, &options(marker), &mut bytes).unwrap();
            assert_eq!(read_jfif_header(&bytes).unwrap(), jfif);
            assert_eq!(read_adobe_header(&bytes).unwrap(), None);
            assert_eq!(decode_planes(&bytes, 3, 1).unwrap(), input);
        }
    }
}

#[test]
fn explicit_headers_belong_to_the_image() {
    let jfif = JfifHeader {
        version: (1, 2),
        density_unit: 2,
        x_density: 100,
        y_density: 200,
    };
    for (count, transform) in [
        (1, None),
        (3, None),
        (3, Some(0)),
        (3, Some(1)),
        (4, Some(0)),
        (4, Some(2)),
    ] {
        let input = planes(count);
        let adobe = transform.map(|transform| AdobeHeader {
            version: 101,
            flags0: 0x1234,
            flags1: 0xabcd,
            transform,
        });
        let opts = options(adobe.map_or(ColorMarker::Jfif(jfif), ColorMarker::Adobe));
        let mut full = Vec::new();
        encode_planes(&input, 3, 1, &opts, &mut full).unwrap();
        let (mut tables, mut image) = (Vec::new(), Vec::new());
        encode_abbreviated(&input, 3, 1, &opts, &mut tables, &mut image).unwrap();
        assert_eq!(&tables[..4], &[255, 216, 255, 196]);
        for bytes in [&full, &image] {
            assert_eq!(
                read_jfif_header(bytes).unwrap(),
                transform.is_none().then_some(jfif)
            );
            assert_eq!(read_adobe_header(bytes).unwrap(), adobe);
            if let Some(t) = transform {
                assert_eq!(
                    &bytes[2..18],
                    &[
                        255, 238, 0, 14, b'A', b'd', b'o', b'b', b'e', 0, 101, 0x12, 0x34, 0xab,
                        0xcd, t
                    ]
                );
            }
        }
        assert_eq!(decode_planes(&full, 3, 1).unwrap(), input);
        let mut decoder = HuffmanTables::default();
        decoder.install(&tables).unwrap();
        assert_eq!(decoder.decode_image(&image, 3, 1).unwrap().planes, input);
    }
}

#[test]
fn invalid_color_marker_never_writes() {
    let jfif = ColorMarker::Jfif(JfifHeader::default());
    let adobe = |transform| {
        ColorMarker::Adobe(AdobeHeader {
            transform,
            ..Default::default()
        })
    };
    for (count, marker) in [
        (
            1,
            ColorMarker::Jfif(JfifHeader {
                y_density: 0,
                ..Default::default()
            }),
        ),
        (
            3,
            ColorMarker::Jfif(JfifHeader {
                density_unit: 3,
                ..Default::default()
            }),
        ),
        (2, jfif),
        (4, jfif),
        (1, adobe(0)),
        (2, adobe(0)),
        (4, adobe(1)),
        (3, adobe(2)),
        (3, adobe(3)),
    ] {
        let opts = options(marker);
        let input = planes(count);
        let (mut tables, mut image) = (vec![1], vec![2]);
        assert!(encode_planes(&input, 3, 1, &opts, &mut image).is_err());
        assert!(encode_abbreviated(&input, 3, 1, &opts, &mut tables, &mut image).is_err());
        assert_eq!(tables, [1]);
        assert_eq!(image, [2]);
    }
}

#[test]
fn adobe_reader_rejects_malformed_and_duplicate_headers() {
    let mut frame = Vec::new();
    encode_planes(&planes(3), 3, 1, &options(ColorMarker::None), &mut frame).unwrap();
    let other = write_marker(&frame, 0xee, b"unrelated").unwrap();
    assert_eq!(read_adobe_header(&other).unwrap(), None);
    let payload = b"Adobe\0d\0\0\0\0\0";
    let valid = write_marker(&other, 0xee, payload).unwrap();
    assert_eq!(
        read_adobe_header(&valid).unwrap(),
        Some(AdobeHeader::default())
    );
    let duplicate = write_marker(&valid, 0xee, payload).unwrap();
    assert!(read_adobe_header(&duplicate).is_err());
    let unknown = write_marker(&frame, 0xee, b"Adobe\0d\0\0\0\0\x03").unwrap();
    assert_eq!(read_adobe_header(&unknown).unwrap().unwrap().transform, 3);
    for invalid in [&payload[..11], b"Adobe\0d\0\0\0\0\0\0"] {
        let broken = write_marker(&frame, 0xee, invalid).unwrap();
        assert!(read_adobe_header(&broken).is_err());
    }
}
