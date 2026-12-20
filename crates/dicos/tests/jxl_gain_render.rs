#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    decode_jpeg_xl_gain_map, img::Image, JpegXlDecoder, JpegXlGainMap, JpegXlGainMapFloats,
    JpegXlGainMapMetadata, JpegXlPerceptual,
};

fn sample(with_map: bool) -> Vec<u8> {
    let mut encoder = JpegXlPerceptual::new(95).unwrap();
    if with_map {
        let metadata = JpegXlGainMapMetadata::from_floats(&JpegXlGainMapFloats {
            max: [2., 4., 1.],
            alternate_hdr_headroom: 2.,
            base_offset: [0.; 3],
            alternate_offset: [0.; 3],
            ..Default::default()
        })
        .unwrap();
        let map = JpegXlGainMap::rgb16([4095, 0, 2048].repeat(7 * 5), 12, 7, 5, metadata)
            .with_lossless(true);
        encoder = encoder.with_gain_map(map).unwrap();
    }
    encoder
        .encode(&Image::new(17, 11, [200, 130, 80, 117]), 8)
        .unwrap()
}

#[test]
fn reconstructs_unclipped_linear_rgb_preserving_straight_alpha() {
    let bytes = sample(true);
    // Compare to the decoded base because the perceptual writer is lossy.
    let base = JpegXlDecoder::new(&bytes).unwrap().rgba_frame(0).unwrap();
    for (stops, weight) in [(0., 0.), (1., 0.5), (2., 1.), (4., 1.)] {
        let hdr = decode_jpeg_xl_gain_map(&bytes, stops).unwrap();
        assert_eq!((hdr.width(), hdr.height()), (17, 11));
        if stops >= 2. {
            assert!(hdr.data()[0][0] > 1.);
        }
        for (actual, source) in hdr.data().iter().zip(base.data()) {
            assert!((actual[3] - source[3]).abs() < 1e-6);
            for (c, gain) in [2., 0., 2048. / 4095.].into_iter().enumerate() {
                let linear = ((source[c] + 0.055) / 1.055).powf(2.4);
                let expected = linear * 2f32.powf(weight * gain);
                assert!(
                    (actual[c] - expected).abs() < 0.001,
                    "{actual:?} expected {expected} for channel {c} at {stops} stops"
                );
            }
        }
    }
}

#[test]
fn rejects_missing_map_and_invalid_display_headroom() {
    assert!(decode_jpeg_xl_gain_map(&sample(false), 1.).is_err());
    let bytes = sample(true);
    for stops in [-1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(decode_jpeg_xl_gain_map(&bytes, stops).is_err());
    }
}

#[test]
fn converts_base_to_linear_rec2020_before_grayscale_gain() {
    let metadata = JpegXlGainMapMetadata::from_floats(&JpegXlGainMapFloats {
        max: [1.; 3],
        alternate_hdr_headroom: 1.,
        use_base_color_space: false,
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
        ..Default::default()
    })
    .unwrap();
    let map = JpegXlGainMap::gray8(vec![255; 6], 3, 2, metadata)
        .with_lossless(true)
        .with_alternate_color_encoding(dicos::JpegXlColorEncoding::bt2020_pq());
    let bytes = JpegXlPerceptual::new(95)
        .unwrap()
        .with_gain_map(map)
        .unwrap()
        .encode(&Image::new(16, 16, [250, 5, 5]), 8)
        .unwrap();
    let output = decode_jpeg_xl_gain_map(&bytes, 1.).unwrap();
    let [r, g, b, a] = output.data()[0];
    assert!(
        (1.1..1.4).contains(&r) && (0.09..0.18).contains(&g) && (0.01..0.07).contains(&b),
        "{r} {g} {b}"
    );
    assert_eq!(a, 1.);
}

#[test]
fn reverse_gain_preserves_hdr_peak_before_reduction() {
    for pq in [true, false] {
        let metadata = JpegXlGainMapMetadata::from_floats(&JpegXlGainMapFloats {
            max: [2.; 3],
            base_hdr_headroom: 2.,
            alternate_hdr_headroom: 0.,
            backward_direction: true,
            base_offset: [0.; 3],
            alternate_offset: [0.; 3],
            ..Default::default()
        })
        .unwrap();
        let map = JpegXlGainMap::gray8(vec![255; 64], 8, 8, metadata).with_lossless(true);
        let encoder = JpegXlPerceptual::new(99)
            .unwrap()
            .with_gain_map(map)
            .unwrap();
        let encoder = if pq {
            encoder.with_pq(1000.)
        } else {
            encoder.with_hlg(1000.)
        }
        .unwrap();
        // ST 2084 signal for 1000 nits, or HLG at the declared display peak.
        let v = if pq { 0.7518271 } else { 1. };
        let bytes = encoder
            .encode_float(&Image::new(32, 16, [v, v, v, 0.5]), 16)
            .unwrap();
        for (stops, divisor) in [(2., 1.), (1., 2.), (0., 4.)] {
            let result = decode_jpeg_xl_gain_map(&bytes, stops).unwrap();
            let pixel = result.data()[0];
            for value in &pixel[..3] {
                assert!(
                    (value * divisor - 1000. / 203.).abs() < 0.08,
                    "pq={pq} stops={stops} {pixel:?}"
                );
            }
            assert!((pixel[3] - 0.5).abs() < 0.001);
        }
    }
}

#[cfg(feature = "jpeg-xl-compression")]
#[test]
fn compressed_gain_matches_plain_and_duplicates_are_rejected() {
    use dicos::{jpeg_xl_gain_map, with_jpeg_xl_compressed_boxes, JpegXlBox};
    let plain = sample(true);
    let payload = jpeg_xl_gain_map(&plain)
        .unwrap()
        .unwrap()
        .to_bytes()
        .unwrap();
    let attach = |base: &[u8]| {
        with_jpeg_xl_compressed_boxes(
            base,
            &[JpegXlBox {
                kind: *b"jhgm",
                payload: &payload,
            }],
        )
        .unwrap()
    };
    let compressed = attach(&sample(false));
    assert_eq!(
        decode_jpeg_xl_gain_map(&plain, 2.).unwrap().data(),
        decode_jpeg_xl_gain_map(&compressed, 2.).unwrap().data()
    );
    assert!(decode_jpeg_xl_gain_map(&attach(&plain), 2.).is_err());
}

#[test]
fn grayscale_sampled_icc_preserves_absolute_hdr_light() {
    use jxl_color::{
        icc::colour_encoding_to_icc, ColourSpace, EnumColourEncoding, RenderingIntent,
        TransferFunction,
    };
    let source = sample(true);
    let bundle = dicos::jpeg_xl_gain_map(&source).unwrap().unwrap();
    for tf in [TransferFunction::Pq, TransferFunction::Hlg] {
        let color = EnumColourEncoding {
            colour_space: ColourSpace::Grey,
            tf,
            ..EnumColourEncoding::srgb(RenderingIntent::Relative)
        };
        let config = jixel::EncodeConfig::default()
            .with_lossless(true)
            .with_intensity_target(1000.)
            .with_icc_profile(colour_encoding_to_icc(&color));
        let base = jixel::encode_image_gray(&[255; 256], 16, 16, &config).unwrap();
        let native = dicos::encode_jpeg_xl_planar_with_icc(
            &[Image::new(16, 16, 4095)],
            dicos::JpegXlBitDepth::IntegerSample {
                bits_per_sample: 12,
            },
            &[],
            &colour_encoding_to_icc(&color),
        )
        .unwrap();
        for base in [base, native] {
            let declared_peak = JpegXlDecoder::new(&base)
                .unwrap()
                .tone_mapping()
                .intensity_target;
            let data = dicos::with_jpeg_xl_gain_map(&base, &bundle).unwrap();
            let rendered = decode_jpeg_xl_gain_map(&data, 0.).unwrap();
            let peak = if tf == TransferFunction::Pq {
                10000.
            } else {
                declared_peak
            };
            for pixel in rendered.data() {
                for c in &pixel[..3] {
                    assert!((c * 203. - peak).abs() < 0.01, "{tf:?}: {pixel:?}");
                }
                assert_eq!(pixel[3], 1.);
            }
        }
    }
}

#[test]
fn native_gain_fields_and_icc_match_perceptual_writer() {
    use dicos::{
        jpeg_xl_color::{EnumColourEncoding, RenderingIntent},
        jpeg_xl_gain_map, with_jpeg_xl_gain_map, JpegXlBitDepth, JpegXlGainMapBundle,
        JpegXlModularOptions,
    };
    let metadata = JpegXlGainMapMetadata::from_floats(&JpegXlGainMapFloats {
        max: [1.; 3],
        alternate_hdr_headroom: 1.,
        use_base_color_space: false,
        base_offset: [0.; 3],
        alternate_offset: [0.; 3],
        ..Default::default()
    })
    .unwrap();
    let map = JpegXlGainMap::gray8(vec![255; 6], 3, 2, metadata)
        .with_lossless(true)
        .with_alternate_color_encoding(dicos::JpegXlColorEncoding::bt2020_pq());
    let source = JpegXlPerceptual::new(95)
        .unwrap()
        .with_gain_map(map)
        .unwrap()
        .encode(&Image::new(16, 16, [250, 5, 5]), 8)
        .unwrap();
    let mut bundle = jpeg_xl_gain_map(&source).unwrap().unwrap();
    let intent = RenderingIntent::Relative;
    let linear = EnumColourEncoding::srgb_linear(intent);
    let base = JpegXlModularOptions {
        color_encoding: Some(&linear),
        ..Default::default()
    }
    .encode(
        &[255, 0, 0].map(|v| Image::new(13, 7, v)),
        JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
        &[],
    )
    .unwrap();
    let render = |bundle: &JpegXlGainMapBundle<'_>| {
        decode_jpeg_xl_gain_map(&with_jpeg_xl_gain_map(&base, bundle).unwrap(), 1.).unwrap()
    };
    let expected = render(&bundle);
    let alternate = EnumColourEncoding::bt2100_pq(intent);
    let fields = JpegXlGainMapBundle::encode_alternate_color(&alternate).unwrap();
    bundle.color_encoding = &fields;
    assert_eq!(render(&bundle), expected);
    let profile = jxl_color::icc::colour_encoding_to_icc(&alternate);
    let compressed = JpegXlGainMapBundle::encode_alternate_icc(&profile).unwrap();
    bundle.color_encoding = &[];
    bundle.compressed_icc = &compressed;
    assert_eq!(render(&bundle), expected);
    let [r, g, b, a] = expected.data()[0];
    assert!(
        (r - 1.2548).abs() < 0.001 && (g - 0.1382).abs() < 0.001 && (b - 0.0328).abs() < 0.001,
        "{r} {g} {b}"
    );
    assert_eq!(a, 1.);
}
