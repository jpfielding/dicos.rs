#![cfg(feature = "jpeg-xl")]
use dicos::{encode_jpeg_xl_gray, with_jpeg_xl_metadata, GrayImage, JpegXlDecoder};

#[test]
fn metadata_preserves_pixels_and_rejects_duplicates() {
    let encoded = encode_jpeg_xl_gray(&GrayImage::new(7, 5, 42u16), 8).unwrap();
    let raw = if encoded.starts_with(&[255, 10]) {
        &encoded[..]
    } else {
        &encoded[encoded.windows(4).position(|w| w == b"jxlc").unwrap() + 4..]
    };
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
    let xml = b"<xmp/>";
    let wrapped = with_jpeg_xl_metadata(raw, Some(exif), None).unwrap();
    let both = with_jpeg_xl_metadata(&wrapped, None, Some(xml)).unwrap();
    let decoder = JpegXlDecoder::new(&both).unwrap();
    assert_eq!(decoder.exif().unwrap(), Some(&exif[..]));
    assert_eq!(decoder.xml(), Some(&xml[..]));
    assert_eq!(
        decoder.rgba_frame(0).unwrap(),
        JpegXlDecoder::new(raw).unwrap().rgba_frame(0).unwrap()
    );
    assert!(with_jpeg_xl_metadata(&both, Some(exif), None).is_err());
    assert!(with_jpeg_xl_metadata(&both, None, Some(xml)).is_err());
    assert!(with_jpeg_xl_metadata(raw, Some(&[]), None).is_err());
    assert!(with_jpeg_xl_metadata(&[1, 2], None, Some(xml)).is_err());
    let mut offset = wrapped;
    let pos = offset.windows(4).position(|w| w == b"Exif").unwrap() + 7;
    offset[pos] = 2;
    assert_eq!(
        JpegXlDecoder::new(&offset).unwrap().exif().unwrap(),
        Some(&exif[2..])
    );
    offset[pos] = 255;
    assert!(JpegXlDecoder::new(&offset).unwrap().exif().is_err());
}

#[cfg(feature = "jpeg-xl-compression")]
#[test]
fn brotli_metadata_roundtrip() {
    use dicos::with_jpeg_xl_compressed_metadata as compressed;
    let encoded = encode_jpeg_xl_gray(&GrayImage::new(5, 3, 127u16), 8).unwrap();
    let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
    let xml = b"<xmp/>".repeat(4096);
    let both = compressed(&encoded, Some(exif), Some(&xml)).unwrap();
    assert!(both.len() < xml.len());
    assert!(both.windows(8).any(|w| w == b"brobExif"));
    assert!(both.windows(8).any(|w| w == b"brobxml "));
    let decoder = JpegXlDecoder::new(&both).unwrap();
    assert_eq!(decoder.exif().unwrap(), Some(&exif[..]));
    assert_eq!(decoder.xml(), Some(xml.as_slice()));
    assert_eq!(
        decoder.rgba_frame(0).unwrap(),
        JpegXlDecoder::new(&encoded).unwrap().rgba_frame(0).unwrap()
    );
    assert!(with_jpeg_xl_metadata(&both, Some(exif), None).is_err());
    assert!(compressed(&both, None, Some(&xml)).is_err());
    let plain = with_jpeg_xl_metadata(&encoded, Some(exif), None).unwrap();
    assert!(compressed(&plain, Some(exif), None).is_err());
    assert!(compressed(&encoded, Some(&[]), None).is_err());
}
