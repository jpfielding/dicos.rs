#![cfg(all(feature = "jpeg-xl", feature = "icc"))]
use dicos::{
    encode_jpeg_xl_planar_with_icc, img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType,
};
use jxl_color::{
    icc::colour_encoding_to_icc, EnumColourEncoding, RenderingIntent, TransferFunction,
};

fn linear() -> Vec<u8> {
    let mut color = EnumColourEncoding::srgb(RenderingIntent::Relative);
    color.tf = TransferFunction::Linear;
    colour_encoding_to_icc(&color)
}

#[test]
fn linear_rgb_preserves_alpha() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let intent = RenderingIntent::Relative;
    let gray = colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(intent));
    let rgb = colour_encoding_to_icc(&EnumColourEncoding::srgb(intent));
    for (n, source) in [(1, &gray), (3, &rgb)] {
        for associated in [false, true] {
            let extras = [JpegXlExtraChannel {
                ty: JpegXlExtraChannelType::Alpha {
                    alpha_associated: associated,
                },
                bit_depth: depth,
                ..Default::default()
            }];
            let mut planes = vec![Image::new(257, 1, if associated { 64 } else { 128 }); n];
            planes.push(Image::new(257, 1, 128));
            let bytes = encode_jpeg_xl_planar_with_icc(&planes, depth, &extras, source).unwrap();
            let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
            let frame = decoder.rgba_frame_with_icc(0, &linear()).unwrap();
            for px in frame.data() {
                assert!((px[3] - 128. / 255.).abs() < 1e-6);
                let expected = if associated {
                    0.21404114 * px[3]
                } else {
                    0.2158605
                };
                for c in &px[..3] {
                    assert!((c - expected).abs() < 0.001, "{px:?}");
                }
            }
            let region = dicos::JpegXlRegion {
                x: 255,
                y: 0,
                width: 2,
                height: 1,
            };
            let cropped = decoder.rgba_region_with_icc(0, region, &linear()).unwrap();
            assert_eq!(cropped.data(), &frame.data()[255..]);
            let mono = decoder.rgba_frame_with_icc(0, &gray).unwrap();
            for &[r, g, b, a] in mono.data() {
                assert_eq!([r, r], [g, b]);
                assert_eq!(a, 128. / 255.);
                assert!((r - if associated { 64. / 255. } else { 128. / 255. }).abs() < 0.001);
            }
            assert!(decoder.rgba_frame_with_icc(0, &[]).is_err());
        }
    }
}

#[test]
#[ignore = "requires cmyk_layers.jxl"]
fn cmyk_to_linear_rgb() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let bytes = std::fs::read(root.join("jxl/cmyk_layers.jxl")).unwrap();
    let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
    let gray = colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    let mono = decoder
        .rgba_region_with_icc(
            0,
            dicos::JpegXlRegion {
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            &gray,
        )
        .unwrap();
    let srgb = decoder.rgba_frame(0).unwrap();
    for (&[r, g, b, a], src) in mono.data().iter().zip(srgb.data()) {
        assert_eq!([r, r, a], [g, b, src[3]]);
    }
    let converted = decoder.rgba_frame_with_icc(0, &linear()).unwrap();
    for (src, dst) in srgb.data().iter().zip(converted.data()) {
        assert_eq!(src[3], dst[3]);
        for (&v, &out) in src[..3].iter().zip(dst) {
            let expected = if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            };
            assert!((expected - out).abs() < 0.002, "{src:?} {dst:?}");
        }
    }
}

#[test]
fn linear_gray_uses_pcs_luminance_for_rgb_primaries() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let planes = [[255, 0, 0], [0, 255, 0], [0, 0, 255]]
        .map(|samples| Image::from_data(3, 1, samples.to_vec()).unwrap());
    let bytes = encode_jpeg_xl_planar_with_icc(&planes, depth, &[], &linear()).unwrap();
    let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
    let mut gray = EnumColourEncoding::gray_srgb(RenderingIntent::Relative);
    gray.tf = TransferFunction::Linear;
    let profile = colour_encoding_to_icc(&gray);
    let region = dicos::JpegXlRegion {
        x: 1,
        y: 0,
        width: 2,
        height: 1,
    };
    let crop = decoder.rgba_region_with_icc(0, region, &profile).unwrap();
    let full = decoder.rgba_frame_with_icc(0, &profile).unwrap();
    assert_eq!(crop.data(), &full.data()[1..]);
    // D50-adapted sRGB matrix, Y row.
    for (&[r, g, b, a], y) in full.data().iter().zip([0.2225, 0.7169, 0.0606]) {
        assert_eq!([r, r, 1.], [g, b, a]);
        assert!((r - y).abs() < 0.001, "{r} vs {y}");
    }
}
