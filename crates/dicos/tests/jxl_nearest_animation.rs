#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlFrameInfo, JpegXlModularOptions,
};

const TIMING: JpegXlAnimation = JpegXlAnimation {
    ticks_per_second_numerator: 25,
    ticks_per_second_denominator: 1,
    loop_count: 2,
};
const DEPTH: JpegXlBitDepth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };

#[test]
fn each_frame_repeats_color_alpha_and_depth_on_their_native_grids() {
    let extras = [
        JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            bit_depth: DEPTH,
            dim_shift: 1,
            ..Default::default()
        },
        JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Depth,
            bit_depth: DEPTH,
            dim_shift: 2,
            ..Default::default()
        },
    ];
    // The first frame uses none of the later frames' 8x weights.
    let factors = [1u32, 8, 2, 4];
    let (w, h) = (39u32, 25u32);
    let samples = factors.map(|factor| {
        let plane = |step, offset: u32| {
            let (cols, rows) = (w.div_ceil(step), h.div_ceil(step));
            let pixels = (0..cols * rows)
                .map(|i| 1 + (i * 53 + offset + factor * 17) % 255)
                .collect();
            GrayImage::from_data(cols, rows, pixels).unwrap()
        };
        [
            plane(factor, 0),
            plane(factor.max(2), 63),
            plane(factor.max(4), 145),
        ]
    });
    let frames = std::array::from_fn::<_, 4, _>(|i| {
        (
            &samples[i][..],
            JpegXlFrameInfo::from(i as u32 + 1),
            factors[i],
        )
    });
    // In the short prefix only the extra channels request 2x and 4x weights.
    for frames in [&frames[..2], &frames[..]] {
        let data = JpegXlModularOptions::default()
            .encode_animation_nearest(TIMING, (w, h), frames, DEPTH, &extras)
            .unwrap();
        let decoder = JpegXlDecoder::new_checked(&data).unwrap();
        assert_eq!(decoder.animation(), Some(TIMING));
        assert_eq!(decoder.frame_count(), frames.len());
        for (index, &(planes, info, factor)) in frames.iter().enumerate() {
            assert_eq!(decoder.frame_info(index), Some(info));
            let decoded = decoder.planar_frame(index).unwrap();
            assert_eq!(decoded.len(), 3);
            #[cfg(feature = "jpeg-xl-reference")]
            let peer = dicos::decode_jpeg_xl_frame(&data, index).unwrap();
            for (channel, step) in [factor, factor.max(2), factor.max(4)]
                .into_iter()
                .enumerate()
            {
                let src = &planes[channel];
                let dest = &decoded[channel];
                assert_eq!((dest.width(), dest.height()), (w, h));
                for (i, &value) in dest.data().iter().enumerate() {
                    let (x, y) = (i as u32 % w, i as u32 / w);
                    let expected = src.data()[(y / step * src.width() + x / step) as usize];
                    let check = |v: f32| {
                        assert_eq!(
                            (v * 255.).round(),
                            expected as f32,
                            "frame {index} plane {channel} at ({x}, {y})"
                        )
                    };
                    check(value);
                    #[cfg(feature = "jpeg-xl-reference")]
                    check(match channel {
                        0 => peer.rgba.data()[i][0],
                        1 => peer.rgba.data()[i][3],
                        _ => peer.extras.last().unwrap().data()[i],
                    });
                }
            }
        }
    }
}

#[test]
fn invalid_factors_and_wrong_grids_fail_even_in_later_frames() {
    let plane = [GrayImage::new(17, 11, 7u32)];
    let first = (&plane[..], JpegXlFrameInfo::from(1), 1);
    for factor in [0, 3, 8, 16, u32::MAX] {
        let second = (&plane[..], JpegXlFrameInfo::from(2), factor);
        assert!(JpegXlModularOptions::default()
            .encode_animation_nearest(TIMING, (17, 11), &[first, second], DEPTH, &[])
            .is_err());
    }
}
