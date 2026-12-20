#![cfg(feature = "jpeg-xl-encode")]
use dicos::JpegXlDecoder;
use jxl_color::{ColourEncoding, ColourSpace, TransferFunction};

#[test]
fn gray_hlg_vardct() {
    check_gray(jixel::ColorEncoding::bt2020_hlg(), TransferFunction::Hlg);
}

#[test]
fn gray_pq_vardct() {
    check_gray(jixel::ColorEncoding::bt2020_pq(), TransferFunction::Pq);
}

fn check_gray(color: jixel::ColorEncoding, transfer: TransferFunction) {
    let config = jixel::EncodeConfig::default()
        .with_quality(98.)
        .with_color_encoding(color)
        .with_intensity_target(1000.);
    let values: Vec<u8> = (0..32 * 16).map(|i| 48 + 6 * (i % 32) as u8).collect();
    let data = jixel::encode_image_gray(&values, 32, 16, &config).unwrap();
    let image = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    let metadata = &image.image_header().metadata;
    assert!(metadata.xyb_encoded);
    assert_eq!(
        image.frame_header(0).unwrap().encoding,
        jxl_oxide::frame::Encoding::VarDct
    );
    assert_eq!(metadata.tone_mapping.intensity_target, 1000.);
    let ColourEncoding::Enum(target) = &metadata.colour_encoding else {
        panic!()
    };
    assert_eq!(target.colour_space, ColourSpace::Grey);
    assert_eq!(target.tf, transfer);
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.rendered_icc(), image.rendered_icc());
    assert_eq!(decoder.dimensions(), (32, 16));
    let planes = decoder.planar_frame(0).unwrap();
    assert_eq!(planes.len(), 1);
    // PQ code 0.752 represents approximately 1000 nits. Above-peak samples
    // must survive conversion even when the declared display target is lower.
    if transfer == TransferFunction::Pq {
        assert!(planes[0].data().iter().any(|&v| v > 0.9));
    }
    let samples =
        dicos::codec_registry::decode_frame(&data, 32, 16, dicos::transfer::JPEG_XL).unwrap();
    let rgba = decoder.rgba_frame(0).unwrap();
    for (i, &gray) in planes[0].data().iter().enumerate() {
        assert_eq!(
            samples[i],
            (f64::from(gray.clamp(0., 1.)) * 255.).round() as u16
        );
        assert_eq!(rgba.data()[i], [gray, gray, gray, 1.]);
        assert!(
            (gray - f32::from(values[i]) / 255.).abs() < 0.03,
            "{i} {gray}"
        );
        #[cfg(feature = "jpeg-xl-reference")]
        assert!(
            (gray - reference.data()[i][0]).abs() < 0.001,
            "{i} {gray} {:?}",
            reference.data()[i]
        );
    }
}
