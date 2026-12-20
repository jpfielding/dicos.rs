#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn occupied_slots_supply_float_unit_alpha() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        JpegXlExtraChannelType::Depth,
        JpegXlExtraChannelType::SelectionMask,
        JpegXlExtraChannelType::Thermal,
        JpegXlExtraChannelType::Depth,
        JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    for (bits_per_sample, exp_bits, alpha, half) in [
        (16, 5, 0x3c00, 0x3800),
        (32, 8, 1f32.to_bits(), 0.5f32.to_bits()),
    ] {
        let mut extras = extras.clone();
        extras[4].bit_depth = JpegXlBitDepth::FloatSample {
            bits_per_sample,
            exp_bits,
        };
        let base = [10, 20, 30, 40, 0, half].map(|v| GrayImage::new(3, 2, v));
        let other = [10, 20, 30, 40, 90, alpha].map(|v| GrayImage::new(3, 2, v));
        let front = [1, 2, 3, 4, 85, half].map(|v| GrayImage::new(3, 2, v));
        let save = |save_as| JpegXlLayer {
            planes: &base,
            origin: (0, 0),
            blend: Replace,
            extra_blends: &[],
            references: JpegXlReferences {
                save_as,
                ..Default::default()
            },
            info: 0.into(),
        };
        let layers = [
            save(0),
            save(1),
            JpegXlLayer {
                planes: &other,
                ..save(2)
            },
            save(3),
            JpegXlLayer {
                planes: &front,
                blend: Add,
                extra_blends: &[Add, Add, Add, Replace, Replace],
                references: JpegXlReferences {
                    source: 0,
                    save_as: 0,
                    extra_sources: &[1, 2, 3, 0, 0],
                },
                info: 1.into(),
                ..save(0)
            },
        ];
        let timing = JpegXlAnimation {
            ticks_per_second_numerator: 24,
            ticks_per_second_denominator: 1,
            loop_count: 0,
        };
        let bytes = timing
            .encode_layers((3, 2), &layers, depth, &extras)
            .unwrap();
        let image = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let modes = &image.frame_header(0).unwrap().ec_blending_info;
        assert_eq!(modes[3].mode, jxl_oxide::frame::BlendMode::Add);
        assert_eq!(modes[4].mode, jxl_oxide::frame::BlendMode::Mul);
        assert_eq!(modes[3].source, 0);
        assert_eq!(modes[4].source, 2);
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        let pixels = decoder.planar_frame(0).unwrap();
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let frame = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
            for (plane, reference) in pixels[1..].iter().zip(&frame.extras) {
                for (a, b) in plane.data().iter().zip(reference.data()) {
                    assert!((a - b).abs() < 1e-6);
                }
            }
        }
        assert!(pixels[5].data().iter().all(|v| *v == 0.5));
        for (plane, value) in pixels.iter().zip([11., 22., 33., 44., 85.]) {
            assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
        }
    }
}
