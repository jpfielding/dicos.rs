#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{self, Add, Multiply, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlLayer, JpegXlReferences,
};

fn animation(dim_shift: u32, vertical: bool, short: u32, blends: [JpegXlBlend; 3]) -> Vec<u8> {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        Alpha {
            alpha_associated: false,
        },
        Depth,
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    let (w, h) = if vertical { (short, 7) } else { (7, short) };
    let k = 1 << dim_shift;
    let plane = |multiplier, offset| {
        GrayImage::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| {
                    let t = if vertical { i / w } else { i % w };
                    offset + (t * multiplier) % 63
                })
                .collect(),
        )
        .unwrap()
    };
    let planes = |v| [GrayImage::new(w * k, h * k, v), plane(29, v), plane(47, v)];
    let a = planes(4u32);
    let b = planes(12u32);
    let c = planes(21u32);
    let base = JpegXlLayer {
        planes: &a,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let first = JpegXlLayer {
        planes: &b,
        blend: blends[0],
        extra_blends: &blends[1..],
        references: JpegXlReferences {
            source: 1,
            save_as: 2,
            extra_sources: &[],
        },
        info: 1u32.into(),
        ..base
    };
    // Reuse the hidden base for depth but read the first visible alpha.
    let second = JpegXlLayer {
        planes: &c,
        references: JpegXlReferences {
            source: 2,
            save_as: 0,
            extra_sources: &[2, 1],
        },
        ..first
    };
    JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    }
    .encode_layers((w * k, h * k), &[base, first, second], depth, &extras)
    .unwrap()
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}");
}

#[test]
fn blended_singletons_use_each_extra_channels_reference() {
    let mul = Multiply { clamp: false };
    let clamped = Multiply { clamp: true };
    for blends in [[Add; 3], [mul; 3], [Add, mul, Add], [clamped, Add, clamped]] {
        check_blends(blends);
    }
}

fn check_blends(blends: [JpegXlBlend; 3]) {
    for shift in 1..=3 {
        for vertical in [false, true] {
            let bytes = animation(shift, vertical, 1, blends);
            // Duplicate the short axis to bypass singleton upsampling without
            // changing any mirrored tap on that axis.
            let expanded =
                JpegXlDecoder::new_checked(&animation(shift, vertical, 2, blends)).unwrap();
            let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
            assert_eq!(decoder.frame_count(), 2);
            // Start at the end so correctness cannot depend on display order.
            for index in [1, 0, 1] {
                let planes = decoder.planar_frame(index).unwrap();
                let rgba = decoder.rgba_frame(index).unwrap();
                let expected = expanded.planar_frame(index).unwrap();
                assert_eq!(planes.len(), 3);
                #[cfg(feature = "jpeg-xl-reference")]
                let reference = dicos::decode_jpeg_xl_frame(&bytes, index).unwrap();
                let width = rgba.width() as usize;
                for (i, pixel) in rgba.data().iter().enumerate() {
                    let j = i / width * expected[0].width() as usize + i % width;
                    for c in 0..3 {
                        close(planes[c].data()[i], expected[c].data()[j]);
                        close(pixel[c], planes[0].data()[i]);
                    }
                    close(pixel[3], planes[1].data()[i]);
                    #[cfg(feature = "jpeg-xl-reference")]
                    {
                        for c in 0..2 {
                            close(planes[c + 1].data()[i], reference.extras[c].data()[i]);
                        }
                        close(pixel[3], reference.rgba.data()[i][3]);
                    }
                }
            }
        }
    }
}

#[test]
fn multiplication_clamps_only_the_foreground() {
    let color = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Depth,
        bit_depth: JpegXlBitDepth::FloatSample {
            bits_per_sample: 32,
            exp_bits: 8,
        },
        dim_shift: 1,
        ..Default::default()
    }];
    let planes = |v: f32| {
        [
            GrayImage::new(2, 2, 32u32),
            GrayImage::new(1, 1, v.to_bits()),
        ]
    };
    let background = planes(2.);
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for clamp in [false, true] {
        for value in [-0.5f32, 0.25, 1.5] {
            let foreground = planes(value);
            let overlay = JpegXlLayer {
                planes: &foreground,
                blend: Add,
                extra_blends: &[Multiply { clamp }],
                info: 1u32.into(),
                ..base
            };
            let data = timing
                .encode_layers((2, 2), &[base, overlay], color, &extras)
                .unwrap();
            let decoder = JpegXlDecoder::new_checked(&data).unwrap();
            let output = decoder.planar_frame(0).unwrap();
            // libjxl alpha.cc PerformMulBlending clamps the foreground.
            // jxl-rs 0.8.0 clamps the background for this input, so use
            // the formula directly for out-of-range values.
            let expected = 2. * if clamp { value.clamp(0., 1.) } else { value };
            for &sample in output[1].data() {
                close(sample, expected);
            }
            #[cfg(feature = "jpeg-xl-reference")]
            {
                for &sample in dicos::decode_jpeg_xl_extra_channel(&data, 0, 0)
                    .unwrap()
                    .data()
                {
                    close(sample, expected);
                }
            }

            // Cropped layers take the canvas replay path; check both sides of the crop.
            let canvas = [
                GrayImage::new(6, 2, 32u32),
                GrayImage::new(3, 1, 2f32.to_bits()),
            ];
            let data = timing
                .encode_layers(
                    (6, 2),
                    &[
                        JpegXlLayer {
                            planes: &canvas,
                            ..base
                        },
                        JpegXlLayer {
                            origin: (2, 0),
                            ..overlay
                        },
                    ],
                    color,
                    &extras,
                )
                .unwrap();
            let output = JpegXlDecoder::new_checked(&data)
                .unwrap()
                .planar_frame(0)
                .unwrap();
            #[cfg(feature = "jpeg-xl-reference")]
            {
                let full = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
                let range = dicos::decode_jpeg_xl_frames(&data, 0..1).unwrap();
                let selected = dicos::decode_jpeg_xl_extra_channel(&data, 0, 0).unwrap();
                let mut padded = [-7.; 14];
                dicos::decode_jpeg_xl_extra_channel_into(&data, 0, 0, &mut padded, 7).unwrap();
                for plane in [&full.extras[0], &range[0].extras[0], &selected] {
                    for (&actual, &want) in plane.data().iter().zip(output[1].data()) {
                        close(actual, want);
                    }
                }
                for (row, want) in padded.chunks(7).zip(output[1].data().chunks(6)) {
                    assert_eq!(row[6], -7.);
                    for (&actual, &want) in row.iter().zip(want) {
                        close(actual, want);
                    }
                }
            }
            assert_eq!(output[1].data().len(), 12);
            for row in output[1].data().chunks_exact(6) {
                for (&actual, want) in row.iter().zip([2., 2., expected, expected, 2., 2.]) {
                    close(actual, want);
                }
            }
        }
    }
}
