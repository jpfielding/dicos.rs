#![cfg(feature = "jpeg-xl-encode")]

use dicos::{JpegXlDecoder, JpegXlPerceptual, RgbImage};

const TIFF: &[u8] = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
const XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"/>"#;

#[test]
fn perceptual_metadata_preserves_pixels() {
    let image = RgbImage::from_data(
        31,
        19,
        (0..31 * 19u16)
            .map(|i| [i % 256, (i * 7) % 256, (i * 19) % 256])
            .collect(),
    )
    .unwrap();
    let encoder = JpegXlPerceptual::new(90).unwrap();
    let plain = encoder.encode(&image, 8).unwrap();
    let reference = JpegXlDecoder::new(&plain).unwrap().rgba_frame(0).unwrap();
    for (exif, xml) in [(true, false), (false, true), (true, true)] {
        let mut encoder = JpegXlPerceptual::new(90).unwrap();
        if exif {
            encoder = encoder.with_exif(TIFF).unwrap();
        }
        if xml {
            encoder = encoder.with_xmp(b"<old/>").unwrap().with_xmp(XMP).unwrap();
        }
        let encoded = encoder.encode(&image, 8).unwrap();
        let decoder = JpegXlDecoder::new(&encoded).unwrap();
        assert_eq!(decoder.exif().unwrap(), exif.then_some(TIFF));
        assert_eq!(decoder.xml(), xml.then_some(XMP));
        assert_eq!(decoder.rgba_frame(0).unwrap().data(), reference.data());
    }
}

#[test]
fn rejects_empty_packets() {
    assert!(JpegXlPerceptual::new(90).unwrap().with_exif(&[]).is_err());
    assert!(JpegXlPerceptual::new(90).unwrap().with_xmp(&[]).is_err());
}

#[test]
fn linear_float_reconfiguration_retains_metadata() {
    let image = dicos::img::Image::new(16, 16, [0.25f32, 0.5, 0.75]);
    let encoder = JpegXlPerceptual::new(90)
        .unwrap()
        .with_xmp(XMP)
        .unwrap()
        .with_exif(TIFF)
        .unwrap();
    let encoded = encoder.encode_linear_float(&image, 16).unwrap();
    let decoder = JpegXlDecoder::new(&encoded).unwrap();
    assert_eq!(decoder.exif().unwrap(), Some(TIFF));
    assert_eq!(decoder.xml(), Some(XMP));
}
