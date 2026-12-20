#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType,
    JpegXlModularOptions,
};

#[test]
fn alpha_and_depth_use_the_coarser_of_frame_and_channel_grids() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let (w, h) = (37u32, 23u32);
    for factor in [2u32, 4, 8] {
        for shift in 0..=3 {
            let extras = [
                JpegXlExtraChannel {
                    ty: JpegXlExtraChannelType::Alpha {
                        alpha_associated: false,
                    },
                    bit_depth: depth,
                    dim_shift: shift,
                    ..Default::default()
                },
                JpegXlExtraChannel {
                    ty: JpegXlExtraChannelType::Depth,
                    bit_depth: depth,
                    dim_shift: 3 - shift,
                    ..Default::default()
                },
            ];
            let plane = |step, offset| {
                let (x, y) = (w.div_ceil(step), h.div_ceil(step));
                GrayImage::from_data(
                    x,
                    y,
                    (0..x * y).map(|i| offset + i % x + 2 * (i / x)).collect(),
                )
                .unwrap()
            };
            let mut planes = [
                plane(factor, 12u32),
                plane(factor.max(1 << shift), 80),
                plane(factor.max(1 << (3 - shift)), 150),
            ];
            let options = JpegXlModularOptions::default();
            let data = options
                .encode_resampled((w, h), factor, &planes, depth, &extras)
                .unwrap();
            let decoded = JpegXlDecoder::new_checked(&data)
                .unwrap()
                .planar_frame(0)
                .unwrap();
            assert_eq!(decoded.len(), 3);
            #[cfg(feature = "jpeg-xl-reference")]
            let reference = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
            for (i, p) in decoded.iter().enumerate() {
                assert_eq!((p.width(), p.height()), (w, h), "plane {i}");
                assert!(p.data().first().unwrap() < p.data().last().unwrap());
                #[cfg(feature = "jpeg-xl-reference")]
                {
                    for (j, &sample) in p.data().iter().enumerate() {
                        let expected = match i {
                            0 => reference.rgba.data()[j][0],
                            1 => reference.rgba.data()[j][3],
                            _ => reference.extras.last().unwrap().data()[j],
                        };
                        assert!((sample-expected).abs()<1e-5,"factor={factor} shift={shift} plane={i} pixel={j} {sample} vs {expected}");
                    }
                }
            }
            planes[1] = plane(1, 80);
            assert!(options
                .encode_resampled((w, h), factor, &planes, depth, &extras)
                .is_err());
        }
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn animation_changes_sampling_without_changing_preview_or_channel_shifts() {
    let timing = dicos::JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 1,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            bit_depth: depth,
            dim_shift: 1,
            ..Default::default()
        },
        JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Depth,
            bit_depth: depth,
            dim_shift: 2,
            ..Default::default()
        },
    ];
    let preview = [
        GrayImage::new(13, 9, 33),
        GrayImage::new(7, 5, 123),
        GrayImage::new(4, 3, 88),
    ];
    let options = JpegXlModularOptions {
        preview: Some(&preview),
        ..Default::default()
    };
    let (w, h) = (37u32, 23u32);
    let factors = [8u32, 1, 4, 2];
    let images = factors.map(|factor| {
        let plane = |step, offset: u32| {
            let (x, y) = (w.div_ceil(step), h.div_ceil(step));
            GrayImage::from_data(
                x,
                y,
                (0..x * y)
                    .map(|i| offset + factor * 4 + i % x + i / x)
                    .collect(),
            )
            .unwrap()
        };
        [
            plane(factor, 20),
            plane(factor.max(2), 80),
            plane(factor.max(4), 140),
        ]
    });
    let frames = std::array::from_fn::<_, 4, _>(|i| {
        (&images[i][..], dicos::JpegXlFrameInfo::from(1), factors[i])
    });
    let data = options
        .encode_animation_resampled(timing, (w, h), &frames, depth, &extras)
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.preview_dimensions(), Some((13, 9)));
    let small = dicos::decode_jpeg_xl_preview(&data).unwrap().unwrap();
    for pixel in small.data() {
        assert_eq!((pixel[0] * 255.).round(), 33.);
        assert_eq!((pixel[3] * 255.).round(), 123.);
    }
    for (i, factor) in factors.into_iter().enumerate() {
        let planes = decoder.planar_frame(i).unwrap();
        let peer = dicos::decode_jpeg_xl_frame(&data, i).unwrap();
        let depth_plane = peer.extras.last().unwrap();
        for j in 0..(w * h) as usize {
            let rgba = peer.rgba.data()[j];
            for (c, expected) in [rgba[0], rgba[3], depth_plane.data()[j]]
                .into_iter()
                .enumerate()
            {
                assert!(
                    (planes[c].data()[j] - expected).abs() < 1e-5,
                    "factor={factor} plane={c} pixel={j}"
                );
            }
        }
    }
}

#[test]
fn nearest_repeats_each_channel_on_its_own_grid() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [2, 3].map(|dim_shift| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    for factor in [1u32, 2, 4, 8] {
        let steps = [factor, factor.max(4), 8];
        let planes = steps.map(|step| {
            let w = 39u32.div_ceil(step);
            let h = 25u32.div_ceil(step);
            GrayImage::from_data(w, h, (0..w * h).map(|i| i * 53 % 256).collect()).unwrap()
        });
        let data = JpegXlModularOptions::default()
            .encode_nearest((39, 25), factor, &planes, depth, &extras)
            .unwrap();
        let decoded = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        assert_eq!(decoded.len(), 3);
        for ((plane, step), actual) in planes.iter().zip(steps).zip(decoded) {
            for (i, &v) in actual.data().iter().enumerate() {
                let index = i as u32 / 39 / step * plane.width() + i as u32 % 39 / step;
                assert_eq!(
                    (v * 255.).round() as u32,
                    plane.data()[index as usize],
                    "{factor}x {step}x at {i}"
                );
            }
        }
    }
}
