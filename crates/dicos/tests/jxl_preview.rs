#![cfg(feature = "jpeg-xl-reference-decode")]
use dicos::decode_jpeg_xl_preview;
#[cfg(feature = "jpeg-xl")]
use dicos::{encode_jpeg_xl_rgb, img::Image};

#[cfg(feature = "jpeg-xl")]
#[test]
fn no_preview() {
    let image = Image::new(8, 8, [0u16, 0, 255]);
    let data = encode_jpeg_xl_rgb(&image, 8).unwrap();
    assert!(decode_jpeg_xl_preview(&data).unwrap().is_none());
    assert!(decode_jpeg_xl_preview(&data[..2]).is_err());
}

#[test]
#[ignore = "requires jxl-rs resources/test/with_preview.jxl"]
fn reference_preview() {
    let data = std::fs::read(std::env::var_os("JXL_PREVIEW").unwrap()).unwrap();
    let raw = dicos::JpegXlDecoder::new(&data).unwrap();
    assert_eq!(raw.preview_dimensions(), Some((16, 16)));
    let xml = b"<xmp/>";
    let wrapped = dicos::with_jpeg_xl_metadata(&data, None, Some(xml)).unwrap();
    let decoder = dicos::JpegXlDecoder::new(&wrapped).unwrap();
    assert_eq!(decoder.preview_dimensions(), raw.preview_dimensions());
    assert_eq!(decoder.xml(), Some(&xml[..]));
    assert_eq!(decoder.rgba_frame(0).unwrap(), raw.rgba_frame(0).unwrap());
    let image = decode_jpeg_xl_preview(&data).unwrap().unwrap();
    assert_eq!(decode_jpeg_xl_preview(&wrapped).unwrap().unwrap(), image);
    let parts = dicos::with_jpeg_xl_parts(&wrapped, 7).unwrap();
    let joined = dicos::with_jpeg_xl_codestream_box(&parts).unwrap();
    for stream in [&parts, &joined] {
        let mut progressive = dicos::JpegXlProgressiveDecoder::with_preview();
        progressive.feed(stream).unwrap();
        progressive.finish().unwrap();
        assert_eq!(progressive.preview(), Some(&image));
        assert_eq!(decode_jpeg_xl_preview(stream).unwrap().unwrap(), image);
        assert_eq!(
            dicos::JpegXlDecoder::new(stream).unwrap().xml(),
            Some(&xml[..])
        );
    }
    assert_eq!((image.width(), image.height()), (16, 16));
    for &[r, g, b, a] in image.data() {
        assert!((r - 0.8).abs() < 0.1 && (g - 0.1).abs() < 0.1 && (b - 0.1).abs() < 0.1);
        assert_eq!(a, 1.0);
    }
}

// Insert preview metadata in the 8-bit Modular RGB header. The preview
// and main image use distinct dimensions and colors to detect substitution.
#[cfg(feature = "jpeg-xl")]
#[test]
fn preview_before_main() {
    let main = encode_jpeg_xl_rgb(&Image::new(32, 24, [0u16, 0, 255]), 8).unwrap();
    let preview = encode_jpeg_xl_rgb(&Image::new(8, 5, [255u16, 0, 0]), 8).unwrap();
    assert_eq!(&main[..2], &[255, 10]);
    let mut data = main[..8].to_vec();
    data.resize(11, 0);
    // 42 size bits, explicit metadata, extra fields, identity orientation.
    data[5] = (data[5] & 7) | 8;
    // Preview present, explicit 5x8 dimensions, no animation.
    data[6] = 1 | (4 << 4);
    data[7] = 7 << 7;
    data[8] = 7 >> 1;
    // Copy the depth, extra channel count and color fields.
    for i in 0..14 {
        let bit = (main[(44 + i) / 8] >> ((44 + i) % 8)) & 1;
        data[(70 + i) / 8] |= bit << ((70 + i) % 8);
    }
    data[10] |= 0x90; // default tone mapping and transform data
    data.extend_from_slice(&preview[8..]);
    let image = decode_jpeg_xl_preview(&data).unwrap().unwrap();
    assert_eq!(image, Image::new(8, 5, [1., 0., 0., 1.]));
    assert!(decode_jpeg_xl_preview(&data[..data.len() - 2]).is_err());
    data.extend_from_slice(&main[8..]);
    assert_eq!(decode_jpeg_xl_preview(&data).unwrap().unwrap(), image);
    assert_eq!(
        dicos::decode_jpeg_xl_rgba(&data, 0).unwrap(),
        Image::new(32, 24, [0., 0., 1., 1.])
    );
    assert_eq!(
        dicos::JpegXlDecoder::new(&data)
            .unwrap()
            .preview_dimensions(),
        Some((8, 5))
    );
    // Ratio 5 implies floor(5 * 16 / 9) = 8. Omit the eight width bits.
    let mut implied = data.clone();
    implied[7] = (data[7] & 3) | (5 << 2) | (data[8] & 0xe0);
    implied.remove(8);
    assert_eq!(decode_jpeg_xl_preview(&implied).unwrap().unwrap(), image);
    let decoder = dicos::JpegXlDecoder::new(&implied).unwrap();
    assert_eq!(decoder.preview_dimensions(), Some((8, 5)));
    assert_eq!(
        decoder.rgba_frame(0).unwrap(),
        Image::new(32, 24, [0., 0., 1., 1.])
    );
    data[5] |= 5 << 4; // EXIF orientation 6 rotates the preview by 90 degrees.
    assert_eq!(
        decode_jpeg_xl_preview(&data).unwrap().unwrap(),
        Image::new(5, 8, [1., 0., 0., 1.])
    );
}
