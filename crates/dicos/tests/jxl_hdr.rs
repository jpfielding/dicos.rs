#![cfg(feature = "jpeg-xl-encode")]
use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual};
use jxl_color::{ColourEncoding, Primaries, TransferFunction};

#[test]
fn reject_invalid_peak_luminance() {
    for peak in [
        0.,
        -1.,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN_POSITIVE,
        65505.,
    ] {
        assert!(JpegXlPerceptual::new(98).unwrap().with_hlg(peak).is_err());
        assert!(JpegXlPerceptual::new(98).unwrap().with_pq(peak).is_err());
    }
}

fn check<const N: usize>(writer: &JpegXlPerceptual, tf: TransferFunction, image: &Image<[u16; N]>) {
    let bytes = writer.encode(image, 10).unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let metadata = &parsed.image_header().metadata;
    assert_eq!(metadata.tone_mapping.intensity_target, 1000.);
    assert_eq!(metadata.grayscale(), N == 1);
    let ColourEncoding::Enum(color) = &metadata.colour_encoding else {
        panic!("expected enumerated HDR color")
    };
    assert_eq!(color.tf, tf);
    if N == 3 {
        assert_eq!(color.primaries, Primaries::Bt2100);
    }
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    let output = decoder.rgba_frame(0).unwrap();
    assert_eq!(
        (output.width(), output.height()),
        (image.width(), image.height())
    );
    if N == 3 && tf == TransferFunction::Pq {
        let mut ds = dicos::Dataset::new();
        ds.set_rgb_frames(
            &[dicos::RgbImage::new(33, 17, [0; 3])],
            10,
            dicos::transfer::JPEG_XL,
        )
        .unwrap();
        let dicos::Value::PixelData(dicos::PixelData::Encapsulated { frames, .. }) =
            &mut ds.get_mut(dicos::tag::PIXEL_DATA).unwrap().value
        else {
            panic!()
        };
        frames[0] = bytes.clone();
        let rgb = ds.rgb_frame(0).unwrap();
        for (pixel, sample) in rgb.data().iter().zip(output.data()) {
            for c in 0..3 {
                assert_eq!(pixel[c], (f64::from(sample[c]) * 1023.).round() as u16);
            }
        }
    }
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
    for (i, pixel) in output.data().iter().enumerate() {
        assert_eq!(pixel[3], 1.);
        for (c, &v) in pixel[..3].iter().enumerate() {
            let expected = f32::from(image.data()[i][c % N]) / 1023.;
            assert!(
                (v - expected).abs() < 0.05,
                "{tf:?} {N} channels, sample {i}/{c}: {v} vs source {expected}"
            );
            #[cfg(feature = "jpeg-xl-reference")]
            {
                let other = reference.data()[i][c];
                assert!(
                    (v - other).abs() < 1e-5,
                    "{tf:?} {N} channels, sample {i}/{c}: {v} vs jxl-rs {other}"
                );
            }
        }
    }
}

#[test]
fn perceptual_hdr_grayscale_and_rgb() {
    // Cross the 1000-nit PQ threshold (~769/1023). Gamut mapping in
    // linear sRGB before conversion used to suppress the brightest samples.
    let gray = Image::from_data(
        33,
        17,
        (0..33 * 17)
            .map(|i| [220 + 17 * (i % 33) + 3 * (i / 33)])
            .collect(),
    )
    .unwrap();
    let rgb = Image::from_data(
        33,
        17,
        gray.data().iter().map(|&[v]| [v, v + 16, v - 35]).collect(),
    )
    .unwrap();
    for (tf, writer) in [
        (
            TransferFunction::Hlg,
            JpegXlPerceptual::new(98).unwrap().with_hlg(1000.).unwrap(),
        ),
        (
            TransferFunction::Pq,
            JpegXlPerceptual::new(98).unwrap().with_pq(1000.).unwrap(),
        ),
    ] {
        check(&writer, tf, &gray);
        check(&writer, tf, &rgb);
    }
}

#[test]
fn float_hdr_preserves_linear_alpha_and_rounds_peak_to_binary16() {
    let rgba = Image::from_data(
        17,
        9,
        (0..17 * 9)
            .map(|i| [0.4f32, 0.5, 0.6, (i % 17) as f32 / 16.])
            .collect(),
    )
    .unwrap();
    let writer = JpegXlPerceptual::new(98)
        .unwrap()
        .with_hlg(255.)
        .unwrap()
        .with_pq(1000.2)
        .unwrap();
    let bytes = writer.encode_float(&rgba, 32).unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let metadata = &parsed.image_header().metadata;
    assert_eq!(metadata.tone_mapping.intensity_target, 1000.);
    assert!(
        matches!(&metadata.colour_encoding, ColourEncoding::Enum(color) if color.tf==TransferFunction::Pq)
    );
    let output = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(0)
        .unwrap();
    for (p, q) in output.data().iter().zip(rgba.data()) {
        assert!((p[3] - q[3]).abs() < 0.00002);
    }
}

#[test]
fn perceptual_tone_fields_survive_transfer_selection() {
    let mut tone = dicos::JpegXlModularOptions::default_tone_mapping();
    tone.intensity_target = 800.;
    tone.min_nits = 0.125;
    tone.relative_to_max_display = true;
    tone.linear_below = 0.25;
    let image = Image::from_data(16, 16, vec![[29, 39, 99]; 256]).unwrap();
    let writer = || JpegXlPerceptual::new(93).unwrap();
    for (encoder, expected) in [
        (writer().with_tone_mapping(&tone).unwrap(), 800.),
        (
            writer()
                .with_pq(1200.)
                .unwrap()
                .with_tone_mapping(&tone)
                .unwrap(),
            800.,
        ),
        (
            writer()
                .with_tone_mapping(&tone)
                .unwrap()
                .with_hlg(1000.)
                .unwrap(),
            1000.,
        ),
    ] {
        let data = encoder.encode(&image, 8).unwrap();
        let decoder = JpegXlDecoder::new(&data).unwrap();
        let actual = decoder.tone_mapping();
        assert_eq!(actual.intensity_target, expected);
        assert_eq!(actual.min_nits, 0.125);
        assert!(actual.relative_to_max_display);
        assert_eq!(actual.linear_below, 0.25);
    }
    assert!(writer()
        .with_tone_mapping(&tone)
        .unwrap()
        .with_hlg(0.0625)
        .is_err());
    tone.linear_below = 1.01;
    assert!(writer().with_tone_mapping(&tone).is_err());
    tone.relative_to_max_display = false;
    tone.min_nits = f32::NAN;
    assert!(writer().with_tone_mapping(&tone).is_err());
}

#[test]
fn tone_fields_in_container_with_alpha() {
    let mut tone = dicos::JpegXlModularOptions::default_tone_mapping();
    tone.min_nits = 0.25;
    tone.linear_below = 10.;
    let image = Image::from_data(16, 16, vec![[0.6, 0.4, 0.3, 0.5]; 256]).unwrap();
    let data = JpegXlPerceptual::new(85)
        .unwrap()
        .with_xmp(b"<test/>")
        .unwrap()
        .with_tone_mapping(&tone)
        .unwrap()
        .encode_linear_float(&image, 16)
        .unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    let actual = decoder.tone_mapping();
    assert_eq!(actual.intensity_target, tone.intensity_target);
    assert_eq!(actual.min_nits, 0.25);
    assert_eq!(actual.linear_below, 10.);
    assert!(!actual.relative_to_max_display);
    assert_eq!(decoder.rgba_frame(0).unwrap().data().len(), 256);
}

#[test]
fn gray_alpha_float_hdr_in_container() {
    let image = Image::new(23, 19, [0.53, 0.7]);
    let xmp = b"<xmp/>";
    for tf in [TransferFunction::Hlg, TransferFunction::Pq] {
        let encoder = JpegXlPerceptual::new(98).unwrap().with_xmp(xmp).unwrap();
        let encoder = if tf == TransferFunction::Hlg {
            encoder.with_hlg(1000.).unwrap()
        } else {
            encoder.with_pq(1000.).unwrap()
        };
        for bits in [16, 32] {
            let data = encoder.encode_float(&image, bits).unwrap();
            let parsed = jxl_oxide::JxlImage::builder()
                .read(data.as_slice())
                .unwrap();
            let metadata = &parsed.image_header().metadata;
            assert!(metadata.grayscale());
            assert_eq!(metadata.tone_mapping.intensity_target, 1000.);
            assert!(
                matches!(&metadata.colour_encoding, ColourEncoding::Enum(color) if color.tf == tf)
            );
            let decoder = JpegXlDecoder::new_checked(&data).unwrap();
            assert_eq!(decoder.xml(), Some(xmp.as_slice()));
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(planes.len(), 2);
            for (plane, target) in planes.iter().zip([0.53, 0.7]) {
                for sample in plane.data() {
                    assert!(
                        (sample - target).abs() < 0.025,
                        "{tf:?}: {sample} vs {target}"
                    );
                }
            }
        }
    }
}
