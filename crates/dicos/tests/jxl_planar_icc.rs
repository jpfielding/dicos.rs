#![cfg(feature = "jpeg-xl")]
use dicos::{
    encode_jpeg_xl_planar_with_icc, img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType,
};

#[test]
fn rgb_icc() {
    let color = jxl_color::EnumColourEncoding::srgb(jxl_color::RenderingIntent::Relative);
    let profile = jxl_color::icc::colour_encoding_to_icc(&color);
    let planes = vec![Image::new(13, 5, 133); 3];
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let data = encode_jpeg_xl_planar_with_icc(&planes, depth, &[], &profile).unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.original_icc(), Some(profile.as_slice()));
    assert!(encode_jpeg_xl_planar_with_icc(&planes[..1], depth, &[], &profile).is_err());
    assert!(encode_jpeg_xl_planar_with_icc(&planes, depth, &[], &profile[..100]).is_err());
}

#[test]
#[ignore = "requires libjxl cmyk_layers profile"]
fn cmyk_icc() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let file = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let original = JpegXlDecoder::new(&file).unwrap();
    let profile = original.original_icc().unwrap();
    let depth = JpegXlBitDepth::IntegerSample {
        bits_per_sample: 12,
    };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Black,
        bit_depth: depth,
        ..Default::default()
    }];
    let planes = [0, 500, 4095, 2280].map(|v| Image::new(13, 5, v));
    let data = encode_jpeg_xl_planar_with_icc(&planes, depth, &extras, profile).unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.original_icc(), Some(profile));
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let frame = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
        assert_eq!((frame.extras[0].data()[0] * 4095.).round() as u32, 2280);
    }
    let decoded = decoder.planar_frame(0).unwrap();
    assert_eq!(decoded.len(), 4);
    for (p, d) in planes.iter().zip(decoded) {
        assert_eq!((d.data()[0] * 4095.).round() as u32, p.data()[0]);
    }
}

#[test]
fn gray_icc() {
    let color = jxl_color::EnumColourEncoding::gray_srgb(jxl_color::RenderingIntent::Relative);
    let profile = jxl_color::icc::colour_encoding_to_icc(&color);
    let planes = [Image::new(13, 5, 133)];
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let data = encode_jpeg_xl_planar_with_icc(&planes, depth, &[], &profile).unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.original_icc(), Some(profile.as_slice()));
}
