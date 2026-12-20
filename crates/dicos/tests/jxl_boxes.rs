#![cfg(feature = "jpeg-xl")]
use dicos::{
    encode_jpeg_xl_gray, jpeg_xl_boxes, with_jpeg_xl_boxes, GrayImage, JpegXlBox, JpegXlDecoder,
};

#[test]
fn application_boxes() {
    let original = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 30u16), 8).unwrap();
    let raw = if original.starts_with(&[255, 10]) {
        original.as_slice()
    } else {
        jpeg_xl_boxes(&original)
            .map(Result::unwrap)
            .find(|b| b.kind == *b"jxlc")
            .unwrap()
            .payload
    };
    assert!(jpeg_xl_boxes(raw).next().is_none());
    let items = [b"one".as_slice(), b"", b"two"].map(|payload| JpegXlBox {
        kind: *b"test",
        payload,
    });
    let file = with_jpeg_xl_boxes(raw, &items).unwrap();
    let file = with_jpeg_xl_boxes(
        &file,
        &[JpegXlBox {
            kind: *b"more",
            payload: b"new",
        }],
    )
    .unwrap();
    let found: Vec<_> = jpeg_xl_boxes(&file).map(Result::unwrap).collect();
    assert_eq!(found[3].kind, *b"more");
    assert_eq!(&found[4..7], &items);
    assert_eq!(found.last().unwrap().payload, raw);
    assert_eq!(
        JpegXlDecoder::new(&file).unwrap().rgba_frame(0).unwrap(),
        JpegXlDecoder::new(raw).unwrap().rgba_frame(0).unwrap()
    );
    for kind in [
        b"JXL ", b"ftyp", b"jxlc", b"jxlp", b"jxll", b"jxli", b"jbrd", b"brob", b"Exif", b"xml ",
    ] {
        assert!(with_jpeg_xl_boxes(
            raw,
            &[JpegXlBox {
                kind: *kind,
                payload: b"x"
            }]
        )
        .is_err());
    }
}

#[test]
fn framing() {
    let bytes = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x01test\0\0\0\0\0\0\0\x11x\0\0\0\0lastabc";
    let mut items = jpeg_xl_boxes(bytes).skip(1).map(Result::unwrap);
    assert_eq!(items.next().unwrap().payload, b"x");
    assert_eq!(items.next().unwrap().payload, b"abc");
    assert!(items.next().is_none());
    for n in 13..29 {
        let mut bad = jpeg_xl_boxes(&bytes[..n]).skip(1);
        assert!(bad.next().unwrap().is_err());
        assert!(bad.next().is_none());
    }
}

#[cfg(feature = "jpeg-xl-compression")]
#[test]
fn compressed_application_box() {
    use std::io::Read;
    let file = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 30u16), 8).unwrap();
    let item = JpegXlBox {
        kind: *b"test",
        payload: b"example data",
    };
    let wrapped = dicos::with_jpeg_xl_compressed_boxes(&file, &[item]).unwrap();
    let compressed = jpeg_xl_boxes(&wrapped)
        .map(Result::unwrap)
        .find(|b| b.kind == *b"brob")
        .unwrap();
    assert_eq!(&compressed.payload[..4], &item.kind);
    let mut buf = Vec::new();
    brotli::Decompressor::new(&compressed.payload[4..], 4096)
        .read_to_end(&mut buf)
        .unwrap();
    assert_eq!(buf, item.payload);
    JpegXlDecoder::new(&wrapped).unwrap();
}

#[cfg(feature = "jpeg-xl-compression")]
#[test]
fn bounded_box_decode() {
    use std::borrow::Cow;
    let file = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 30u16), 8).unwrap();
    for payload in [b"".as_slice(), b"a", &[42; 16384]] {
        let item = JpegXlBox {
            kind: *b"test",
            payload,
        };
        assert!(matches!(
            item.decoded(payload.len()).unwrap().1,
            Cow::Borrowed(_)
        ));
        let wrapped = dicos::with_jpeg_xl_compressed_boxes(&file, &[item]).unwrap();
        let compressed = jpeg_xl_boxes(&wrapped)
            .map(Result::unwrap)
            .find(|b| b.kind == *b"brob")
            .unwrap();
        let (kind, data) = compressed.decoded(payload.len()).unwrap();
        assert_eq!(kind, item.kind);
        assert_eq!(data.as_ref(), payload);
        if !payload.is_empty() {
            assert!(compressed.decoded(payload.len() - 1).is_err());
            assert!(item.decoded(payload.len() - 1).is_err());
        }
        let check = |bytes: &[u8]| {
            assert!(JpegXlBox {
                payload: bytes,
                ..compressed
            }
            .decoded(usize::MAX)
            .is_err())
        };
        for end in 0..compressed.payload.len() {
            check(&compressed.payload[..end]);
        }
        let mut invalid = compressed.payload.to_vec();
        invalid.push(0);
        check(&invalid);
        invalid.pop();
        for kind in [b"jxlc", b"jxlp", b"JXL ", b"brob", b"ftyp", b"jbrd"] {
            invalid[..4].copy_from_slice(kind);
            check(&invalid);
        }
    }
}
