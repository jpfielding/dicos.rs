#![cfg(all(feature = "jpeg-xl-encode", feature = "jpeg-xl-compression"))]

use dicos::{jpeg_xl_boxes, JpegXlDecoder, JpegXlPerceptual, RgbImage};

#[test]
fn compressed_packets_preserve_metadata_and_pixels() {
    let image = RgbImage::new(31, 19, [100, 80, 20]);
    let tiff = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
    let xmp = format!("<xmp>{}</xmp>", "test".repeat(1024));
    let encoder = || JpegXlPerceptual::new(90).unwrap();
    assert!(encoder().with_brotli_effort(12).is_err());
    let plain = encoder().encode(&image, 8).unwrap();
    let reference = JpegXlDecoder::new(&plain).unwrap().rgba_frame(0).unwrap();
    let mut compressed = Vec::new();
    for effort in [0, 4, 11] {
        let encoded = encoder()
            .with_exif(tiff)
            .unwrap()
            .with_brotli_effort(effort)
            .unwrap()
            .with_xmp(xmp.as_bytes())
            .unwrap()
            .encode(&image, 8)
            .unwrap();
        let mut packets = Vec::new();
        for item in jpeg_xl_boxes(&encoded) {
            let item = item.unwrap();
            if item.kind == *b"brob" {
                let (kind, data) = item.decoded(8192).unwrap();
                if kind == *b"xml " {
                    assert!(item.payload.len() < xmp.len());
                    compressed.push(item.payload.to_vec());
                }
                packets.push((kind, data.into_owned()));
            }
        }
        packets.sort_by_key(|p| p.0);
        assert_eq!(
            packets,
            vec![
                (*b"Exif", [&[0u8; 4][..], tiff].concat()),
                (*b"xml ", xmp.as_bytes().to_vec())
            ]
        );
        let decoder = JpegXlDecoder::new(&encoded).unwrap();
        assert_eq!(decoder.exif().unwrap(), Some(tiff.as_slice()));
        assert_eq!(decoder.xml(), Some(xmp.as_bytes()));
        assert_eq!(decoder.rgba_frame(0).unwrap().data(), reference.data());
    }
    assert_ne!(compressed[0], compressed[2]);
}
