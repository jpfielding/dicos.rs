#![cfg(feature = "jpeg-xl")]

use dicos::{
    encode_jpeg_xl_gray, jpeg_xl_boxes, with_jpeg_xl_codestream_box, with_jpeg_xl_parts, GrayImage,
    JpegXlDecoder,
};

fn raw() -> Vec<u8> {
    let image = GrayImage::from_data(11, 7, (0..77u16).map(|i| i * 53).collect()).unwrap();
    let encoded = encode_jpeg_xl_gray(&image, 12).unwrap();
    if encoded.starts_with(&[255, 10]) {
        return encoded;
    }
    let stream = jpeg_xl_boxes(&encoded)
        .map(Result::unwrap)
        .find(|b| b.kind == *b"jxlc")
        .unwrap()
        .payload
        .to_vec();
    stream
}

#[test]
fn split_and_join_preserve_codestream_and_pixels() {
    let raw = raw();
    let expected = JpegXlDecoder::new(&raw).unwrap().rgba_frame(0).unwrap();
    let boxed = with_jpeg_xl_codestream_box(&raw).unwrap();
    for source in [&raw, &boxed] {
        assert!(with_jpeg_xl_parts(source, 0).is_err());
        for size in [1, 7, raw.len(), usize::MAX] {
            let split = with_jpeg_xl_parts(source, size).unwrap();
            let mut parts = jpeg_xl_boxes(&split)
                .map(Result::unwrap)
                .filter(|b| b.kind == *b"jxlp");
            let chunks = raw.chunks(size);
            let count = chunks.len();
            for (i, chunk) in chunks.enumerate() {
                let payload = parts.next().unwrap().payload;
                let id = i as u32 | (u32::from(i + 1 == count) << 31);
                assert_eq!(payload[..4], id.to_be_bytes());
                assert_eq!(&payload[4..], chunk);
            }
            assert!(parts.next().is_none());
            assert_eq!(with_jpeg_xl_codestream_box(&split).unwrap(), boxed);
            assert_eq!(
                JpegXlDecoder::new(&split).unwrap().rgba_frame(0).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn extended_and_open_boxes_keep_opaque_metadata() {
    let raw = raw();
    let mut source = with_jpeg_xl_codestream_box(&raw).unwrap();
    source.truncate(source.len() - raw.len() - 8);
    source.extend(b"\0\0\0\x01jxlp");
    source.extend(21u64.to_be_bytes());
    source.extend(0u32.to_be_bytes());
    source.push(raw[0]);
    let opaque = b"\0\0\0\x01test\0\0\0\0\0\0\0\x14jxlp";
    source.extend(opaque);
    source.extend(b"\0\0\0\0jxlp\x80\0\0\x01");
    source.extend(&raw[1..]);

    let split = with_jpeg_xl_parts(&source, 3).unwrap();
    for input in [&source, &split] {
        assert!(input.windows(opaque.len()).any(|bytes| bytes == opaque));
        let joined = with_jpeg_xl_codestream_box(input).unwrap();
        assert!(joined.windows(opaque.len()).any(|bytes| bytes == opaque));
        let mut boxes = jpeg_xl_boxes(&joined).map(Result::unwrap);
        assert_eq!(boxes.find(|b| b.kind == *b"test").unwrap().payload, b"jxlp");
        assert_eq!(boxes.next().unwrap().payload, raw);
        assert!(boxes.next().is_none());
    }
}

#[test]
fn reject_missing_final_duplicate_skipped_or_premature_indices() {
    let raw = raw();
    let split = with_jpeg_xl_parts(&raw, raw.len() - 1).unwrap();
    let first = split.len() - raw.len() - 24 + 8;
    let last = split.len() - 5;
    for (offset, id) in [
        (first, 1u32),
        (first, 1 << 31),
        (last, 1),
        (last, 1 << 31),
        (last, 0x8000_0002),
    ] {
        let mut bad = split.clone();
        bad[offset..offset + 4].copy_from_slice(&id.to_be_bytes());
        assert!(with_jpeg_xl_parts(&bad, 7).is_err());
        assert!(with_jpeg_xl_codestream_box(&bad).is_err());
    }
}
