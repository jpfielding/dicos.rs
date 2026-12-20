#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

#[test]
fn clipped_singleton_layers_keep_local_sampling_phase() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 2,
        ..Default::default()
    }];
    let canvas = (13, 12);
    let background = [GrayImage::new(13, 12, 20u32), GrayImage::new(4, 3, 255u32)];
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    for vertical in [false, true] {
        let dims = |short| if vertical { (short, 11) } else { (11, short) };
        let patch = |short: u32| {
            let (w, h) = dims(short);
            let (aw, ah) = (w.div_ceil(4), h.div_ceil(4));
            let samples = (0..w * h).map(|i| 80 + 3 * (i % w) + 5 * (i / w)).collect();
            let alpha = (0..aw * ah)
                .map(|i| [36, 221, 91][(if vertical { i / aw } else { i % aw }) as usize])
                .collect();
            [
                GrayImage::from_data(w, h, samples).unwrap(),
                GrayImage::from_data(aw, ah, alpha).unwrap(),
            ]
        };
        let actual = patch(3);
        // Repeat the short axis for a separate, non-singleton alpha oracle.
        // Mirroring a constant row or column leaves the filter taps unchanged.
        let expanded = patch(8);
        let full = JpegXlLayer {
            planes: &expanded,
            info: 1u32.into(),
            ..base
        };
        let raw = timing
            .encode_layers(dims(8), &[full], depth, &extras)
            .unwrap();
        let source = JpegXlDecoder::new_checked(&raw)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        let (w, h) = dims(3);
        for origin in [(-1, -2), (1, 1), (9, 6)] {
            for blend in [
                Replace,
                Over {
                    alpha: 0,
                    clamp: true,
                },
            ] {
                let layer = JpegXlLayer {
                    planes: &actual,
                    origin,
                    blend,
                    ..full
                };
                let bytes = timing
                    .encode_layers(canvas, &[base, layer], depth, &extras)
                    .unwrap();
                let case = format!("{w}x{h} {origin:?} {blend:?}");
                let mut expected = vec![];
                for y in 0..12 {
                    for x in 0..13 {
                        let (u, v) = (x - origin.0, y - origin.1);
                        let bg = 20. / 255.;
                        let pair = if (0..w as i32).contains(&u) && (0..h as i32).contains(&v) {
                            let color = (80 + 3 * u + 5 * v) as f32 / 255.;
                            let a = source.data()[(v * source.width() as i32 + u) as usize][3];
                            if blend == Replace {
                                (color, a)
                            } else {
                                (color * a + bg * (1. - a), 1.)
                            }
                        } else {
                            (bg, 1.)
                        };
                        expected.push(pair);
                    }
                }
                let check = |i: usize, a: f32, b: f32| {
                    assert!((a - b).abs() < 1e-5, "{case} pixel {i}: {a} != {b}")
                };
                #[cfg(feature = "jpeg-xl-reference")]
                {
                    let reference = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
                    for (i, &(color, alpha)) in expected.iter().enumerate() {
                        check(i, reference.rgba.data()[i][0], color);
                        check(i, reference.rgba.data()[i][3], alpha);
                        check(i, reference.extras[0].data()[i], alpha);
                    }
                }
                let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
                let planes = decoder.planar_frame(0).unwrap();
                let rgba = decoder.rgba_frame(0).unwrap();
                assert_eq!((rgba.width(), rgba.height()), canvas);
                for (i, &(color, alpha)) in expected.iter().enumerate() {
                    check(i, planes[0].data()[i], color);
                    check(i, planes[1].data()[i], alpha);
                    check(i, rgba.data()[i][0], color);
                    check(i, rgba.data()[i][3], alpha);
                }
            }
        }
    }
}
