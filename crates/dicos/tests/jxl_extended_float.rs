#![cfg(feature = "jpeg-xl-encode")]
use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual};
#[test]
fn extended_linear_range() {
    for bits in [16, 32] {
        let writer = JpegXlPerceptual::new(98).unwrap();
        for (bytes, expected) in [
            (
                writer.encode_linear_float(&Image::new(17, 13, [1.75]), bits),
                vec![1.75; 3],
            ),
            (
                writer.encode_linear_float(&Image::new(17, 13, [-0.5, 0.25, 7.5]), bits),
                vec![-0.5, 0.25, 7.5],
            ),
            (
                writer.encode_linear_float(&Image::new(17, 13, [-0.25, 1.5, 2.5, 0.3]), bits),
                vec![-0.25, 1.5, 2.5, 0.3],
            ),
        ] {
            let bytes = bytes.unwrap();
            let parsed = jxl_oxide::JxlImage::builder()
                .read(bytes.as_slice())
                .unwrap();
            let jxl_color::ColourEncoding::Enum(color) =
                &parsed.image_header().metadata.colour_encoding
            else {
                panic!("expected linear RGB")
            };
            assert_eq!(color.tf, jxl_color::TransferFunction::Linear);
            assert_eq!(color.colour_space, jxl_color::ColourSpace::Rgb);
            let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
            assert!(
                matches!(decoder.bit_depth(), dicos::JpegXlBitDepth::FloatSample { bits_per_sample, .. } if bits_per_sample == u32::from(bits))
            );
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(planes.len(), expected.len());
            for (plane, v) in planes.iter().zip(expected) {
                for &x in plane.data() {
                    assert!((x - v).abs() < 0.015, "{x} != {v}");
                }
            }
        }
    }
}
#[test]
fn reject_invalid_samples() {
    let writer = JpegXlPerceptual::new(98).unwrap();
    for v in [-0.51, 7.51, f32::NAN, f32::INFINITY] {
        assert!(writer
            .encode_linear_float(&Image::new(1, 1, [v]), 16)
            .is_err());
    }
    let img = Image::new(1, 1, [1.5, 0.5, 0.5]);
    assert!(writer.encode_float(&img, 16).is_err());
    assert!(writer
        .encode_linear_float(&Image::new(1, 1, [0.5, 0.5, 0.5, 1.5]), 16)
        .is_err());
    assert!(writer
        .with_hlg(1000.)
        .unwrap()
        .encode_linear_float(&img, 16)
        .is_err());
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn reference_textured_linear_range() {
    use jxl::api::{Event, JxlDecoder, JxlDecoderOptions, ProfileLevel};
    let writer = JpegXlPerceptual::new(100).unwrap();
    let mut image = Image::new(37, 29, [0.; 4]);
    for (i, pixel) in image.data_mut().iter_mut().enumerate() {
        let x = (i % 37) as f32 / 36.;
        let y = (i / 37) as f32 / 28.;
        *pixel = [
            x - 0.5,
            1. + 6.5 * y,
            2. + ((i * 17) % 11) as f32 / 5.,
            ((i * 173) % 1021) as f32 / 1020.,
        ];
    }
    for bits in [16, 32] {
        let bytes = writer.encode_linear_float(&image, bits).unwrap();
        let encode_alpha = |distance| {
            JpegXlPerceptual::new(100)
                .unwrap()
                .with_alpha_distance(distance)
                .unwrap()
                .encode_linear_float(&image, bits)
                .unwrap()
        };
        assert_eq!(bytes, encode_alpha(0.));
        assert_ne!(bytes, encode_alpha(2.));
        let mut options = JxlDecoderOptions::default();
        options.max_profile_level = ProfileLevel::Main10;
        let mut decoder = JxlDecoder::new(options);
        assert_eq!(
            decoder.process(&mut bytes.as_slice(), None, None).unwrap(),
            Event::BasicInfo
        );
        let info = decoder.basic_info().unwrap();
        assert!(
            matches!(info.bit_depth, jxl::api::JxlBitDepth::Float { bits_per_sample, exponent_bits_per_sample }
            if bits_per_sample == u32::from(bits) && exponent_bits_per_sample == if bits == 16 {5} else {8})
        );
        let frame = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
        assert_eq!(frame.extras.len(), 1);
        assert_eq!(frame.rgba.data().len(), image.data().len());

        for (i, (p, q)) in image.data().iter().zip(frame.rgba.data()).enumerate() {
            // The perceptual encoder may replace invisible colors.
            if p[3] > 0. {
                for c in 0..3 {
                    assert!((p[c] - q[c]).abs() < 0.1, "{i}: {p:?} vs {q:?}");
                }
            }
            assert!((p[3] - q[3]).abs() <= 1. / 65535.);
            assert_eq!(frame.extras[0].data()[i], q[3]);
        }
    }
}
