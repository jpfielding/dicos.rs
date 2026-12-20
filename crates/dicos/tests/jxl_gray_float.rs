#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlPerceptual};
use jxl_color::{icc::colour_encoding_to_icc, EnumColourEncoding, RenderingIntent};

fn gradient(linear: bool) -> Image<[f32; 2]> {
    let mut image = Image::new(33, 19, [0.; 2]);
    for (i, pixel) in image.data_mut().iter_mut().enumerate() {
        let x = (i % 33) as f32 / 32.;
        let alpha = (i / 33) as f32 / 18.;
        *pixel = [if linear { x * 2. - 0.25 } else { x }, alpha];
    }
    image
}

fn check(bytes: &[u8], image: &Image<[f32; 2]>, bits: u16, linear: bool, icc: Option<&[u8]>) {
    let parsed = jxl_oxide::JxlImage::builder().read(bytes).unwrap();
    assert_eq!(parsed.image_header().metadata.grayscale(), !linear);
    let decoder = JpegXlDecoder::new(bytes).unwrap();
    assert_eq!(decoder.original_icc(), icc);
    assert!(
        matches!(decoder.bit_depth(), JpegXlBitDepth::FloatSample { bits_per_sample, .. } if bits_per_sample == u32::from(bits))
    );
    let planes = decoder.planar_frame(0).unwrap();
    assert_eq!(planes.len(), if linear { 4 } else { 2 });
    let rgba = decoder.rgba_frame(0).unwrap();
    assert_eq!(rgba.data().len(), image.data().len());
    for (&[gray, alpha], &[r, g, b, a]) in image.data().iter().zip(rgba.data()) {
        assert!((a - alpha).abs() <= 1. / 65535., "{alpha} -> {a}");
        // Encoding may smooth colors behind transparent pixels.
        if alpha > 0. {
            for channel in [r, g, b] {
                assert!((gray - channel).abs() < 0.025, "{gray} -> {channel}");
            }
        }
    }
}

#[test]
fn native_gray_alpha() {
    let profile = colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    let image = gradient(false);
    for icc in [None, Some(profile.as_slice())] {
        let mut writer = JpegXlPerceptual::new(98)
            .unwrap()
            .with_alpha_distance(0.)
            .unwrap();
        if let Some(profile) = icc {
            writer = writer.with_icc_profile(profile).unwrap();
        }
        for bits in [16, 32] {
            let bytes = writer.encode_float(&image, bits).unwrap();
            check(&bytes, &image, bits, false, icc);
        }
    }
}

#[test]
fn linear_gray_alpha() {
    let image = gradient(true);
    let writer = JpegXlPerceptual::new(98).unwrap();
    for bits in [16, 32] {
        let bytes = writer.encode_linear_float(&image, bits).unwrap();
        check(&bytes, &image, bits, true, None);
    }
}

#[test]
fn invalid_gray_alpha() {
    let writer = JpegXlPerceptual::new(98).unwrap();
    for alpha in [-0.01, 1.01, f32::INFINITY, f32::NAN] {
        let image = Image::new(9, 7, [0.5, alpha]);
        assert!(writer.encode_float(&image, 16).is_err());
        assert!(writer.encode_linear_float(&image, 32).is_err());
    }
    for gray in [-0.51, 7.51, f32::NAN] {
        let image = Image::new(9, 7, [gray, 0.5]);
        assert!(writer.encode_float(&image, 16).is_err());
        assert!(writer.encode_linear_float(&image, 32).is_err());
    }
    let image = gradient(false);
    assert!(writer.encode_float(&image, 8).is_err());
    assert!(writer.encode_linear_float(&image, 12).is_err());
}

#[test]
fn rotated_gray_alpha_with_metadata() {
    let image = gradient(false);
    let profile = colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    for tagged in [false, true] {
        let mut writer = JpegXlPerceptual::new(98)
            .unwrap()
            .with_orientation(dicos::JpegXlOrientation::from_exif(6).unwrap())
            .with_xmp(b"<gray/>")
            .unwrap()
            .with_alpha_distance(0.)
            .unwrap();
        if tagged {
            writer = writer.with_icc_profile(&profile).unwrap();
        }
        let bytes = writer.encode_float(&image, 32).unwrap();
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        assert_eq!(decoder.dimensions(), (19, 33));
        assert_eq!(decoder.xml(), Some(b"<gray/>".as_slice()));
        assert_eq!(decoder.original_icc(), tagged.then_some(profile.as_slice()));
        let rgba = decoder.rgba_frame(0).unwrap();
        for (i, pixel) in rgba.data().iter().enumerate() {
            let [gray, alpha] = image.data()[(18 - i % 19) * 33 + i / 19];
            assert!((pixel[3] - alpha).abs() <= 1. / 65535.);
            if alpha > 0. {
                assert!((pixel[0] - gray).abs() < 0.025);
            }
        }
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let peer = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            assert_eq!(peer.data().len(), rgba.data().len());
            for (a, b) in rgba.data().iter().zip(peer.data()) {
                assert!((a[3] - b[3]).abs() <= 1. / 65535.);
                assert!((a[0] - b[0]).abs() < 0.003);
            }
        }
    }
}
