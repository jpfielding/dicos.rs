#![cfg(feature = "jpeg-xl-compression")]

use dicos::{
    encode_jpeg_xl_gray, jpeg_xl_boxes, with_jpeg_xl_compressed_boxes, GrayImage, JpegXlBox,
};
use std::io::Write;
use std::process::{Command, Stdio};

fn brotli(mode: &str, bytes: &[u8]) -> Vec<u8> {
    let mut child = Command::new("brotli")
        .args(["--stdout", mode])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let result = std::thread::scope(|scope| {
        scope.spawn(move || input.write_all(bytes).unwrap());
        child.wait_with_output().unwrap()
    });
    assert!(result.status.success());
    result.stdout
}

#[test]
#[ignore = "requires the reference brotli command"]
fn reference_brotli_round_trip() {
    let image = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 30u16), 8).unwrap();
    // Cross multiple output buffers and include an incomplete final chunk.
    let pixels: Vec<_> = (0..32769u32)
        .map(|i| (i.wrapping_mul(7919) >> 8) as u8)
        .collect();
    for payload in [&[][..], &pixels] {
        let item = JpegXlBox {
            kind: *b"test",
            payload,
        };
        let file = with_jpeg_xl_compressed_boxes(&image, &[item]).unwrap();
        let encoded = jpeg_xl_boxes(&file)
            .map(Result::unwrap)
            .find(|b| b.kind == *b"brob")
            .unwrap();
        assert_eq!(&encoded.payload[..4], &item.kind);
        assert_eq!(brotli("--decompress", &encoded.payload[4..]), payload);
        for quality in ["-0", "--best"] {
            let mut bytes = item.kind.to_vec();
            bytes.extend(brotli(quality, payload));
            let compressed = JpegXlBox {
                kind: *b"brob",
                payload: &bytes,
            };
            let (kind, result) = compressed.decoded(payload.len()).unwrap();
            assert_eq!(kind, item.kind);
            assert_eq!(result.as_ref(), payload);
        }
    }
}
