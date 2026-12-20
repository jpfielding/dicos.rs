#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

#[test]
fn over_uses_clamped_background_alpha() {
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: JpegXlBitDepth::FloatSample {
            bits_per_sample: 32,
            exp_bits: 8,
        },
        ..Default::default()
    }];
    let planes = |gray, alpha: f32| {
        [
            GrayImage::new(3, 2, gray),
            GrayImage::new(3, 2, alpha.to_bits()),
        ]
    };
    let black = planes(0, 0.5);
    let multiplier = planes(0, 1.5);
    let white = planes(255, 0.5);
    let base = JpegXlLayer {
        planes: &black,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let scale = JpegXlLayer {
        planes: &multiplier,
        blend: Add,
        extra_blends: &[Multiply { clamp: true }],
        ..base
    };
    let over = Over {
        alpha: 0,
        clamp: true,
    };
    let top = JpegXlLayer {
        planes: &white,
        blend: over,
        extra_blends: &[over],
        info: 1u32.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let data = timing
        .encode_layers(
            (3, 2),
            &[base, scale, top],
            JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
            &extras,
        )
        .unwrap();
    // Black's alpha is 0.5 * clamp(1.5) = 0.5. White contributes 0.5
    // over the remaining black weight of 0.25, so straight gray is 2/3.
    let check = |color: f32, alpha: f32| {
        assert!(
            (color - 2. / 3.).abs() < 1e-6 && (alpha - 0.75).abs() < 1e-6,
            "gray={color}, alpha={alpha}"
        );
    };
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    let planes = decoder.planar_frame(0).unwrap();
    for i in 0..6 {
        check(planes[0].data()[i], planes[1].data()[i]);
    }
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let frame = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
        for (i, pixel) in frame.rgba.data().iter().enumerate() {
            check(pixel[0], pixel[3]);
            check(pixel[0], frame.extras[0].data()[i]);
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn integer_add_can_exceed_unit_background() {
    let white = [GrayImage::new(3, 2, 255u32)];
    let half = [GrayImage::new(3, 2, 128u32)];
    let base = JpegXlLayer {
        planes: &white,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let plus = JpegXlLayer { blend: Add, ..base };
    let scale = JpegXlLayer {
        planes: &half,
        blend: Multiply { clamp: true },
        info: 1.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let data = timing
        .encode_layers(
            (3, 2),
            &[base, plus, scale],
            JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
            &[],
        )
        .unwrap();
    let image = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
    for pixel in image.data() {
        assert!((pixel[0] - 256. / 255.).abs() < 1e-6, "{pixel:?}");
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn clamped_spot_is_composited_only_for_rgba() {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let spot = JpegXlExtraChannel {
        ty: dicos::JpegXlExtraChannelType::SpotColour {
            red: 1.,
            green: 0.,
            blue: 0.,
            solidity: 0.5,
        },
        bit_depth: depth,
        ..Default::default()
    };
    let planes = |v: f32| [0., 0., 1., v].map(|p| GrayImage::new(2, 2, p.to_bits()));
    let bg = planes(0.5);
    let fg = planes(1.5);
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let layer = JpegXlLayer {
        planes: &fg,
        blend: Multiply { clamp: false },
        extra_blends: &[Multiply { clamp: true }],
        info: 1.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let data = timing
        .encode_layers((2, 2), &[base, layer], depth, &[spot])
        .unwrap();
    let frame = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
    assert_eq!(frame.rgba.data(), &[[0., 0., 1., 1.]; 4]);
    assert_eq!(frame.extras[0].data(), &[0.5; 4]);
    let rgba = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
    assert_eq!(rgba.data(), &[[0.25, 0., 0.75, 1.]; 4]);
}
