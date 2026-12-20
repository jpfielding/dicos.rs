#![cfg(feature = "jpeg-xl-encode")]
use dicos::{tag, transfer, Dataset, GrayImage, RgbImage};
fn round_trip(ds: &Dataset) -> Dataset {
    let mut bytes = vec![];
    let mut checked = ds.clone();
    checked
        .set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
        .unwrap();
    dicos::write_dicos(&mut bytes, &checked).unwrap();
    dicos::parse_dicos(bytes.as_slice()).unwrap()
}

fn ramp(bits: u16) -> (GrayImage<u16>, RgbImage) {
    let (w, h) = (67, 41);
    let max = (1u32 << bits) - 1;
    let values = (0..w * h).map(|i| {
        let r = (i % w) * max / (w - 1);
        let g = (i / w) * max / (h - 1);
        [r as u16, g as u16, ((r + g) / 2) as u16]
    });
    (
        GrayImage::from_data(w, h, values.clone().map(|v| v[2]).collect()).unwrap(),
        RgbImage::from_data(w, h, values.collect()).unwrap(),
    )
}

#[test]
fn perceptual_grayscale_and_rgb() {
    for bits in [8, 10, 12, 16] {
        let (gray, rgb) = ramp(bits);
        let mut ds = Dataset::new();
        ds.set_jpeg_xl_perceptual_gray_frames(std::slice::from_ref(&gray), bits, 95)
            .unwrap();
        let gray_result = round_trip(&ds);
        let result = &gray_result;
        assert_eq!(result.transfer_syntax().uid(), transfer::JPEG_XL);
        assert_eq!(
            result.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
            Some("ISO_18181_1")
        );
        let decoded = result.gray_frame(0).unwrap();
        let max = 1u32 << bits;
        assert!(
            gray.data()
                .iter()
                .zip(decoded.data())
                .all(|(a, b)| u32::from(a.abs_diff(*b)) < max / 10),
            "{bits}"
        );
        ds.set_jpeg_xl_perceptual_rgb_frames(&[rgb.clone(), rgb.clone()], bits, 95)
            .unwrap();
        let result = round_trip(&ds);
        assert_eq!(
            result.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("XYB")
        );
        let decoded = result.rgb_frame(1).unwrap();
        assert!(
            rgb.data()
                .iter()
                .flatten()
                .zip(decoded.data().iter().flatten())
                .all(|(a, b)| u32::from(a.abs_diff(*b)) < max / 10),
            "{bits}"
        );
        for ds in [&result, &gray_result] {
            let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
            let image = jxl_oxide::JxlImage::builder().read(data).unwrap();
            assert_eq!(
                image.frame_header(0).unwrap().encoding,
                jxl_oxide::frame::Encoding::VarDct
            );
        }
    }
}

#[test]
fn invalid_input_preserves_frames() {
    let mut ds = Dataset::new();
    let (gray, rgb) = ramp(8);
    ds.set_gray_frames(
        std::slice::from_ref(&gray),
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    let before = ds.clone();
    for (bits, q) in [(9, 90), (8, 0), (8, 101), (24, 80)] {
        assert!(ds
            .set_jpeg_xl_perceptual_gray_frames(std::slice::from_ref(&gray), bits, q)
            .is_err());
        assert!(ds
            .set_jpeg_xl_perceptual_rgb_frames(std::slice::from_ref(&rgb), bits, q)
            .is_err());
    }
    assert!(ds
        .set_jpeg_xl_perceptual_rgb_frames(&[rgb, RgbImage::new(67, 41, [256; 3])], 8, 90)
        .is_err());
    assert!(ds.recompress_jpeg_baseline().is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "color-jpeg")]
#[test]
fn recompression_preserves_every_byte() {
    use dicos::{JpegBaselineColor as Color, PixelData, Value};
    let (gray, rgb) = ramp(8);
    for color in [None, Some(Color::Rgb), Some(Color::YbrFull422)] {
        let mut ds = Dataset::new();
        if let Some(color) = color {
            ds.set_jpeg_baseline_rgb_frames_with_color(
                &[rgb.clone(), RgbImage::new(67, 41, [13, 9, 71])],
                91,
                color,
            )
            .unwrap();
        } else {
            ds.set_jpeg_baseline_frames(&[gray.clone(), GrayImage::new(67, 41, 37)], 91)
                .unwrap();
        }
        let mut broken = ds.clone();
        if let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
            &mut broken.get_mut(tag::PIXEL_DATA).unwrap().value
        {
            frames[1].truncate(15);
        }
        let copy = broken.clone();
        assert!(broken.recompress_jpeg_baseline().is_err());
        assert_eq!(broken, copy);
        let original = ds.clone();
        ds.recompress_jpeg_baseline().unwrap();
        assert_eq!(
            ds.transfer_syntax().uid(),
            transfer::JPEG_XL_JPEG_RECOMPRESSION
        );
        let mut parsed = round_trip(&ds);
        for i in 0..2 {
            if matches!(color, Some(Color::YbrFull422)) {
                assert_eq!(parsed.ybr_frame(i).unwrap(), original.ybr_frame(i).unwrap());
            } else {
                assert!(parsed.ybr_frame(i).is_err());
            }
            assert_eq!(
                parsed.reconstruct_jpeg_frame(i).unwrap(),
                original
                    .pixel_data()
                    .unwrap()
                    .encapsulated_frame(i)
                    .unwrap()
            );
        }
        parsed.restore_jpeg_baseline().unwrap();
        assert_eq!(
            parsed.pixel_data().unwrap().encapsulated_frames(),
            original.pixel_data().unwrap().encapsulated_frames()
        );
        assert_eq!(
            parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
            Some("ISO_10918_1")
        );
    }
}

#[test]
fn preserves_declared_channels_and_depth_on_simple_images() {
    let mut ds = Dataset::new();
    for q in [1, 100] {
        ds.set_jpeg_xl_perceptual_rgb_frames(&[RgbImage::new(1, 1, [7; 3])], 8, q)
            .unwrap();
        assert_eq!(ds.rgb_frame(0).unwrap().num_pixels(), 1);
    }
    let mut ds = Dataset::new();
    let expanded = RgbImage::new(67, 41, [257, 65535, 0]);
    ds.set_jpeg_xl_perceptual_rgb_frames(std::slice::from_ref(&expanded), 16, 87)
        .unwrap();
    assert_eq!(ds.rgb_frame(0).unwrap(), expanded);
    assert!(!ds.contains(tag::LOSSY_IMAGE_COMPRESSION_METHOD));
    let (gray, rgb) = ramp(16);
    ds.set_jpeg_xl_perceptual_rgb_frames(&[expanded.clone(), rgb.clone()], 16, 95)
        .unwrap();
    assert_eq!(ds.get_string(tag::PHOTOMETRIC_INTERPRETATION), Some("RGB"));
    assert_eq!(ds.rgb_frame(0).unwrap(), expanded);
    let decoded = ds.rgb_frame(1).unwrap();
    assert!(decoded
        .data()
        .iter()
        .flatten()
        .zip(rgb.data().iter().flatten())
        .all(|(a, b)| a.abs_diff(*b) < 6500));
    let flat = GrayImage::new(67, 41, 257 * 54);
    ds.set_jpeg_xl_perceptual_gray_frames(&[gray, flat.clone()], 16, 95)
        .unwrap();
    assert_eq!(ds.gray_frame(1).unwrap(), flat);
}

#[cfg(all(feature = "icc", feature = "color-jpeg"))]
#[test]
fn recompression_checks_baseline_icc_in_both_directions() {
    use dicos::{PixelData, RgbColorSpace, Value};
    let mut ds = Dataset::new();
    let (_, rgb) = ramp(8);
    ds.set_jpeg_baseline_rgb_frames(&[rgb.clone(), rgb], 90)
        .unwrap();
    ds.set_rgb_color_space(RgbColorSpace::DisplayP3).unwrap();
    let profile = ds.icc_profile().unwrap().unwrap().to_vec();
    let mut marker = vec![0xff, 0xe2];
    marker.extend(((profile.len() + 16) as u16).to_be_bytes());
    marker.extend(b"ICC_PROFILE\0\x01\x01");
    marker.extend(&profile);
    if let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
        &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
    {
        frames[1].splice(2..2, marker);
    }
    let mut bad = ds.clone();
    bad.set_rgb_color_space(RgbColorSpace::Srgb).unwrap();
    let before = bad.clone();
    assert!(bad
        .recompress_jpeg_baseline()
        .unwrap_err()
        .to_string()
        .contains("ICC"));
    assert_eq!(bad, before);
    ds.recompress_jpeg_baseline().unwrap();
    assert!(ds.jpeg_xl_icc_profile(0).unwrap().is_none());
    assert!(ds.jpeg_xl_icc_profile(1).unwrap().as_deref() == Some(profile.as_slice()));
    let mut bad = ds.clone();
    bad.set_rgb_color_space(RgbColorSpace::Srgb).unwrap();
    let before = bad.clone();
    assert!(bad
        .restore_jpeg_baseline()
        .unwrap_err()
        .to_string()
        .contains("ICC"));
    assert_eq!(bad, before);
    ds.restore_jpeg_baseline().unwrap();
    assert_eq!(
        ds.jpeg_icc_profile(1).unwrap().as_deref(),
        Some(profile.as_slice())
    );
}

#[test]
#[ignore = "requires the libjxl cmyk_layers profile"]
fn standalone_cmyk() {
    use dicos::{encode_jpeg_xl_cmyk, img::Image, JpegXlDecoder, JpegXlExtraChannelType};
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let file = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let original = JpegXlDecoder::new(&file).unwrap();
    let profile = original.original_icc().unwrap();
    // jixel defaults to YCbCr for perceptual CMYK. Exercise an external
    // producer's layout as well as the direct CMY writer below.
    let config = jixel::EncodeConfig::default().with_quality(95.);
    let ycbcr = jixel::encode_image_cmyk(
        &[10, 60, 100, 150].repeat(45),
        9,
        5,
        profile,
        jixel::InkConvention::Amount,
        &config,
    )
    .unwrap();
    let indirect = JpegXlDecoder::new_checked(&ycbcr).unwrap();
    assert_eq!(indirect.rendered_icc(), profile);
    let planes = indirect.planar_frame(0).unwrap();
    assert_eq!(planes.len(), 4);
    for (plane, ink) in planes.iter().zip([10., 60., 100., 150.]) {
        assert!(plane
            .data()
            .iter()
            .all(|v| (v - (1. - ink / 255.)).abs() < 0.02));
    }
    #[cfg(feature = "icc")]
    indirect.rgba_frame(0).unwrap();
    for bits in [8, 10, 12, 16] {
        let max = u16::MAX >> (16 - bits);
        let image =
            Image::from_data(17, 5, (0..85).map(|i| [0, max, i, max - i]).collect()).unwrap();
        let perceptual = dicos::JpegXlPerceptual::new(95)
            .unwrap()
            .encode_cmyk(&image, bits, profile)
            .unwrap();
        let lossy = JpegXlDecoder::new_checked(&perceptual).unwrap();
        assert_eq!(lossy.original_icc(), Some(profile));
        let rendered = lossy.planar_frame(0).unwrap();
        assert_eq!(rendered.len(), 4);
        for (c, plane) in rendered.iter().enumerate() {
            for (v, pixel) in plane.data().iter().zip(image.data()) {
                let expected = 1. - f32::from(pixel[c]) / f32::from(max);
                assert!(
                    (v - expected).abs() < 0.08,
                    "{bits} bits channel {c} got {v} expected {expected}"
                );
            }
        }
        let bytes = encode_jpeg_xl_cmyk(&image, bits, profile).unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.original_icc(), Some(profile));
        assert_eq!(
            decoder.extra_channels()[0].ty,
            JpegXlExtraChannelType::Black
        );
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 4);
        for (c, plane) in planes.iter().enumerate() {
            for (v, pixel) in plane.data().iter().zip(image.data()) {
                assert_eq!(
                    (v * f32::from(max)).round() as u16,
                    max - pixel[c],
                    "{bits} bits channel {c}"
                );
            }
        }
    }
    #[cfg(feature = "icc")]
    {
        // LittleCMS 2.20 transicc -s -t1, relative colorimetric to sRGB.
        let inks = Image::from_data(
            5,
            1,
            vec![
                [0u16; 4],
                [255, 0, 0, 0],
                [0, 255, 0, 0],
                [0, 0, 255, 0],
                [0, 0, 0, 255],
            ],
        )
        .unwrap();
        let reference = [
            [255., 255., 255.],
            [0., 175.9701, 239.5779],
            [236.5882, 39.3810, 143.7429],
            [255., 242.2165, 21.1267],
            [55.0847, 52.8995, 53.3744],
        ];
        let bytes = encode_jpeg_xl_cmyk(&inks, 8, profile).unwrap();
        let pixels = JpegXlDecoder::new_checked(&bytes)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        for (pixel, expected) in pixels.data().iter().zip(reference) {
            assert_eq!(pixel[3], 1.0);
            for c in 0..3 {
                assert!((pixel[c] * 255. - expected[c]).abs() < 0.1);
            }
        }
    }
    let image = Image::new(1, 1, [256; 4]);
    assert!(encode_jpeg_xl_cmyk(&image, 8, profile).is_err());
    assert!(encode_jpeg_xl_cmyk(&image, 16, &profile[..100]).is_err());
}

#[test]
fn perceptual_alpha_and_float() {
    use dicos::{img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlPerceptual};
    let writer = JpegXlPerceptual::new(95).unwrap();
    for bits in [8, 10, 12, 16] {
        let (_, rgb) = ramp(bits);
        let max = u16::MAX >> (16 - bits);
        let rgba = Image::from_data(
            67,
            41,
            rgb.data().iter().map(|&[r, g, b]| [r, g, b, g]).collect(),
        )
        .unwrap();
        let ga =
            Image::from_data(67, 41, rgb.data().iter().map(|&[r, g, _]| [r, g]).collect()).unwrap();
        for bytes in [
            writer.encode(&rgba, bits).unwrap(),
            writer.encode(&ga, bits).unwrap(),
        ] {
            let decoder = JpegXlDecoder::new(&bytes).unwrap();
            assert_eq!(decoder.alpha_associated(), Some(false));
            let output = decoder.rgba_frame(0).unwrap();
            assert_eq!((output.width(), output.height()), (67, 41));
            for (p, q) in output.data().iter().zip(rgba.data()) {
                assert_eq!((p[3] * f32::from(max)).round() as u16, q[3], "bits={bits}");
            }
        }
    }
    let (_, rgb) = ramp(16);
    let rgb = Image::from_data(
        67,
        41,
        rgb.data()
            .iter()
            .map(|p| p.map(|v| f32::from(v) / 65535.))
            .collect(),
    )
    .unwrap();
    let gray = Image::from_data(67, 41, rgb.data().iter().map(|p| [p[0]]).collect()).unwrap();
    let rgba = Image::from_data(
        67,
        41,
        rgb.data().iter().map(|&[r, g, b]| [r, g, b, g]).collect(),
    )
    .unwrap();
    for bits in [16, 32] {
        for (channels, bytes) in [
            (1, writer.encode_float(&gray, bits).unwrap()),
            (3, writer.encode_float(&rgb, bits).unwrap()),
            (4, writer.encode_float(&rgba, bits).unwrap()),
        ] {
            let decoder = JpegXlDecoder::new(&bytes).unwrap();
            assert!(
                matches!(decoder.bit_depth(),JpegXlBitDepth::FloatSample{bits_per_sample,..} if bits_per_sample==u32::from(bits))
            );
            let output = decoder.rgba_frame(0).unwrap();
            for (p, q) in output.data().iter().zip(rgba.data()) {
                assert!((p[0] - q[0]).abs() < 0.12);
                let a = if channels == 4 { q[3] } else { 1. };
                assert!((p[3] - a).abs() < 0.00002);
            }
        }
    }
    assert!(writer
        .encode_float(&Image::new(1, 1, [f32::NAN]), 32)
        .is_err());
    assert!(writer
        .encode_float(&Image::new(1, 1, [0.5; 5]), 16)
        .is_err());
    assert!(writer.encode(&Image::new(1, 1, [1024; 4]), 10).is_err());
    assert!(JpegXlPerceptual::new(0).is_err());
    assert!(JpegXlPerceptual::new(101).is_err());
}

#[cfg(feature = "color-jpeg")]
#[test]
fn deferred_height_jpeg_recompression() {
    use dicos::{JpegBaselineColor as Color, PixelData, Value};
    let (gray, rgb) = ramp(8);
    for color in [None, Some(Color::Rgb), Some(Color::YbrFull422)] {
        let mut ds = Dataset::new();
        if let Some(color) = color {
            ds.set_jpeg_baseline_rgb_frames_with_color(std::slice::from_ref(&rgb), 91, color)
                .unwrap();
        } else {
            ds.set_jpeg_baseline_frames(std::slice::from_ref(&gray), 91)
                .unwrap();
        }
        let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
            &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
        else {
            panic!()
        };
        let jpeg = &mut frames[0];
        let sof = jpeg.windows(2).position(|w| w == [255, 192]).unwrap();
        jpeg[sof + 5..sof + 7].fill(0);
        let eoi = jpeg.windows(2).rposition(|w| w == [255, 217]).unwrap();
        jpeg.splice(eoi..eoi, [255, 220, 0, 4, 0, 41]);
        let expected = jpeg.clone();
        ds.recompress_jpeg_baseline().unwrap();
        let mut ds = round_trip(&ds);
        assert_eq!(ds.reconstruct_jpeg_frame(0).unwrap(), expected);
        ds.restore_jpeg_baseline().unwrap();
        assert_eq!(
            ds.pixel_data().unwrap().encapsulated_frame(0).unwrap(),
            expected
        );
    }
}

#[test]
fn hdr_float_keeps_straight_alpha_and_transfer() {
    use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual};
    use jxl_color::{ColourEncoding, TransferFunction};
    let pixels = Image::from_data(
        32,
        16,
        (0..512)
            .map(|i| {
                let v = (i % 32) as f32 / 64.;
                [0.25 + v, 0.3 + v, 0.35 + v, (i / 32) as f32 / 15.]
            })
            .collect(),
    )
    .unwrap();
    for bits in [16, 32] {
        for tf in [TransferFunction::Hlg, TransferFunction::Pq] {
            let encoder = JpegXlPerceptual::new(98).unwrap();
            let encoder = if tf == TransferFunction::Hlg {
                encoder.with_hlg(1000.)
            } else {
                encoder.with_pq(4000.)
            }
            .unwrap();
            let data = encoder.encode_float(&pixels, bits).unwrap();
            let parsed = jxl_oxide::JxlImage::builder()
                .read(data.as_slice())
                .unwrap();
            let metadata = &parsed.image_header().metadata;
            assert_eq!(
                metadata.tone_mapping.intensity_target,
                if tf == TransferFunction::Hlg {
                    1000.
                } else {
                    4000.
                }
            );
            assert!(
                matches!(&metadata.colour_encoding, ColourEncoding::Enum(color) if color.tf == tf)
            );
            let decoded = JpegXlDecoder::new_checked(&data)
                .unwrap()
                .rgba_frame(0)
                .unwrap();
            for (expected, actual) in pixels.data().iter().zip(decoded.data()) {
                assert!((expected[3] - actual[3]).abs() <= 1. / 65535.);
                for c in 0..3 {
                    assert!(
                        (expected[c] - actual[c]).abs() < 0.04,
                        "{bits} {tf:?} {expected:?} {actual:?}"
                    );
                }
            }
        }
    }
}
