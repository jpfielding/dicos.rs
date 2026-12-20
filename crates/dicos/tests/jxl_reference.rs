#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

fn check_frame_range(data: &[u8], range: std::ops::Range<usize>) {
    let frames = dicos::decode_jpeg_xl_frames(data, range.clone()).unwrap();
    assert_eq!(frames.len(), range.len());
    for (i, frame) in range.zip(frames) {
        let expected = dicos::decode_jpeg_xl_frame(data, i).unwrap();
        assert_eq!(frame.rgba, expected.rgba);
        assert_eq!(frame.extras, expected.extras);
    }
}

#[test]
fn mixed_reference_frames() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let planes = [GrayImage::new(3, 2, 10u32), GrayImage::new(3, 2, 25u32)];
    let layer = |source, save_as, ticks: u32| JpegXlLayer {
        planes: &planes,
        origin: (0, 0),
        blend: Add,
        extra_blends: &[],
        references: JpegXlReferences {
            source,
            save_as,
            extra_sources: &[],
        },
        info: ticks.into(),
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for (blend, extra, gray, alpha) in [(Replace, Add, 10., 50.), (Add, Replace, 20., 25.)] {
        let modes = [extra];
        let layers = [
            layer(0, 0, 0),
            layer(1, 1, 1),
            layer(2, 2, 1),
            layer(3, 3, 1),
            JpegXlLayer {
                blend,
                extra_blends: &modes,
                ..layer(0, 0, 1)
            },
            layer(1, 0, 1),
            layer(2, 0, 1),
            layer(3, 0, 1),
        ];
        let bytes = timing
            .encode_layers((3, 2), &layers, depth, &extras)
            .unwrap();
        let checked = JpegXlDecoder::new_checked(&bytes).unwrap();
        assert_eq!(checked.frame_count(), 7);
        check_frame_range(&bytes, 0..7);
        check_frame_range(&bytes, 2..5);
        check_frame_range(&bytes, 6..7);
        let end = checked.frame_count();
        for invalid in [0..0, end..1, end..end + 1, 5..end + 1, 0..usize::MAX] {
            assert!(dicos::decode_jpeg_xl_frames(&bytes, invalid).is_err());
        }
        for index in 3..7 {
            let expected = if index == 3 {
                [gray, alpha]
            } else {
                [20., 50.]
            };
            let planes = checked.planar_frame(index).unwrap();
            assert_eq!(planes.len(), 2);
            for (plane, value) in planes.iter().zip(expected) {
                assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
            }
        }
        let image = dicos::decode_jpeg_xl_rgba(&bytes, 3).unwrap();
        let plane = dicos::decode_jpeg_xl_extra_channel(&bytes, 3, 0).unwrap();
        let frame = dicos::decode_jpeg_xl_frame(&bytes, 3).unwrap();
        assert_eq!(frame.rgba.data(), image.data());
        assert_eq!(frame.extras[0].data(), plane.data());
        assert!(plane.data().iter().all(|v| (v * 255.).round() == alpha));
        assert!(dicos::decode_jpeg_xl_extra_channel(&bytes, 3, 1).is_err());
        assert_eq!((image.width(), image.height()), (3, 2));
        for pixel in image.data() {
            assert_eq!(pixel.map(|v| (v * 255.).round()), [gray, gray, gray, alpha]);
        }
        assert!(dicos::decode_jpeg_xl_rgba(&bytes, 7).is_err());
        assert!(dicos::decode_jpeg_xl_rgba(&bytes[..bytes.len() / 4], 3).is_err());

        // Each saved layer now reads an already populated version of itself.
        // Replaying it against a cleared slot would change the result.
        let mut occupied = vec![layer(1, 1, 0), layer(2, 2, 0), layer(3, 3, 0)];
        occupied.extend(layers);
        let bytes = timing
            .encode_layers((3, 2), &occupied, depth, &extras)
            .unwrap();
        let checked = JpegXlDecoder::new_checked(&bytes).unwrap();
        for index in 3..7 {
            let expected = if index == 3 {
                [gray, gray, gray, alpha]
            } else {
                [30., 30., 30., 75.]
            };
            let image = dicos::decode_jpeg_xl_rgba(&bytes, index).unwrap();
            for pixel in image.data() {
                assert_eq!(pixel.map(|v| (v * 255.).round()), expected);
            }
            let planes = checked.planar_frame(index).unwrap();
            for (plane, value) in planes.iter().zip([expected[0], expected[3]]) {
                assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
            }
        }
    }
}

#[test]
fn singleton_alpha_matches_mirrored_axis() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    for dim_shift in 1..=3 {
        let extras = [JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            bit_depth: depth,
            dim_shift,
            ..Default::default()
        }];
        let k = 1u32 << dim_shift;
        for (w, h) in [(k, 2048), (2048, k), (1, 1)] {
            let decode = |width: u32, height: u32| {
                let (sw, sh) = (width.div_ceil(k), height.div_ceil(k));
                let alpha = (0..sw * sh)
                    .map(|i| {
                        let x = if w > k {
                            i % sw
                        } else if h > k {
                            i / sw
                        } else {
                            0
                        };
                        if x % 2 == 0 {
                            192
                        } else {
                            17
                        }
                    })
                    .collect();
                let planes = [
                    GrayImage::new(width, height, 42u32),
                    GrayImage::from_data(sw, sh, alpha).unwrap(),
                ];
                let data =
                    dicos::encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
                dicos::decode_jpeg_xl_rgba(&data, 0).unwrap()
            };
            let actual = decode(w, h);
            let expected = decode(w.max(k * 2), h.max(k * 2));
            for i in 0..w * h {
                let a = actual.data()[i as usize][3];
                let b = expected.data()[((i / w) * expected.width() + i % w) as usize][3];
                assert!((a - b).abs() < 1e-5, "{w} {h} {i} {a} {b}");
            }
        }
    }
}

#[test]
fn multigroup_depth_matches_independent_decoder() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    for dim_shift in 1..=3 {
        let k = 1u32 << dim_shift;
        let extras = [
            JpegXlExtraChannel {
                ty: JpegXlExtraChannelType::Alpha {
                    alpha_associated: false,
                },
                bit_depth: depth,
                ..Default::default()
            },
            JpegXlExtraChannel {
                ty: JpegXlExtraChannelType::Depth,
                bit_depth: depth,
                dim_shift,
                ..Default::default()
            },
        ];
        for (w, h) in [(k - 1, 2051), (2051, k - 1)] {
            let (sw, sh) = (w.div_ceil(k), h.div_ceil(k));
            let planes = [
                GrayImage::new(w, h, 42u32),
                GrayImage::new(w, h, 211u32),
                GrayImage::from_data(sw, sh, (0..sw * sh).map(|i| i * 73 % 251).collect()).unwrap(),
            ];
            let data = dicos::encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
            let actual = JpegXlDecoder::new_checked(&data)
                .unwrap()
                .planar_frame(0)
                .unwrap();
            let expected = dicos::decode_jpeg_xl_extra_channel(&data, 0, 1).unwrap();
            assert_eq!(expected.data().len(), (w * h) as usize);
            for (a, b) in actual[2].data().iter().zip(expected.data()) {
                assert!((a - b).abs() < 1e-5, "{w}x{h} {a} vs {b}");
            }
        }
    }
}

#[test]
fn mixed_layer_reads_all_four_populated_slots() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = std::array::from_fn::<_, 4, _>(|_| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        ..Default::default()
    });
    let planes = std::array::from_fn::<_, 5, _>(|i| {
        let samples = (1..=6).map(|k| k * (i + 1) as u32).collect();
        GrayImage::from_data(3, 2, samples).unwrap()
    });
    let layer = |slot: u8| JpegXlLayer {
        planes: &planes,
        origin: (0, 0),
        blend: Add,
        extra_blends: &[],
        references: JpegXlReferences {
            source: slot.saturating_sub(1),
            save_as: slot,
            extra_sources: &[],
        },
        info: 0u32.into(),
    };
    let final_layer = JpegXlLayer {
        blend: Replace,
        extra_blends: &[Add; 4],
        references: JpegXlReferences {
            extra_sources: &[0, 1, 2, 3],
            save_as: 0,
            ..Default::default()
        },
        info: 1u32.into(),
        ..layer(0)
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    // Include long self-dependent histories on every slot. Each later
    // read checks the restored colors and all four independent extras.
    for (retain, updates) in [(false, 0), (true, 0), (true, 2), (true, 32), (true, 64)] {
        let mut layers = vec![layer(0), layer(1), layer(2), layer(3)];
        for slot in 0..4 {
            for _ in 0..updates {
                layers.push(JpegXlLayer {
                    references: JpegXlReferences {
                        source: slot,
                        save_as: slot,
                        extra_sources: &[],
                    },
                    ..layer(slot)
                });
            }
        }
        layers.push(final_layer);
        if retain {
            // Every slot's color plane is read again after the mixed operation.
            layers.extend((0..4).map(|source| JpegXlLayer {
                references: JpegXlReferences {
                    source,
                    save_as: 0,
                    ..Default::default()
                },
                info: 1u32.into(),
                ..layer(0)
            }));
        }
        // Repeated borrows of a long chain must not expand quadratically.
        // Once the budget runs out, the original operation remains valid.
        if updates == 32 {
            let mut repeated = layers.clone();
            let mixed = repeated.len() - 5;
            repeated.splice(mixed..mixed, std::iter::repeat_n(final_layer, 7));
            let bytes = timing
                .encode_layers((3, 2), &repeated, depth, &extras)
                .unwrap();
            let decoded = JpegXlDecoder::new_checked(&bytes).unwrap();
            assert_eq!(decoded.frame_count(), 12);
            let restored = decoded.planar_frame(11).unwrap();
            let last = dicos::decode_jpeg_xl_frame(&bytes, 11).unwrap();
            for (i, plane) in last.extras.iter().enumerate() {
                assert_eq!(restored[i + 1].data(), plane.data());
                for (j, value) in plane.data().iter().enumerate() {
                    assert_eq!(
                        (value * 255.).round(),
                        ((j + 1) * (i + 2) * (updates + 5)) as f32
                    );
                }
            }
        }
        let bytes = timing
            .encode_layers((3, 2), &layers, depth, &extras)
            .unwrap();
        let frame = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
        assert_eq!(frame.extras.len(), 4);
        assert_eq!(
            frame.rgba.data(),
            dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap().data()
        );
        let check = |plane: &[f32], scale: usize| {
            assert_eq!(plane.len(), 6);
            for (i, sample) in plane.iter().enumerate() {
                assert_eq!((sample * 255.).round(), ((i + 1) * scale) as f32);
            }
        };
        let check_gray = |pixels: &[[f32; 4]], scale: usize| {
            assert_eq!(pixels.len(), 6);
            for (i, pixel) in pixels.iter().enumerate() {
                let gray = ((i + 1) * scale) as f32;
                assert_eq!(pixel.map(|x| (x * 255.).round()), [gray, gray, gray, 255.]);
            }
        };
        check_gray(frame.rgba.data(), 1);
        let checked = JpegXlDecoder::new_checked(&bytes).unwrap();
        let planes = checked.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 5);
        check(planes[0].data(), 1);
        if retain {
            for index in 1..=4 {
                let restored = checked.planar_frame(index).unwrap();
                for (channel, plane) in restored.iter().enumerate() {
                    check(plane.data(), (channel + 1) * (index + 1 + updates));
                }
            }
        }
        for (i, plane) in planes[1..].iter().enumerate() {
            check(plane.data(), (i + 2) * (i + 2 + updates));
        }
        for (i, extra) in frame.extras.iter().enumerate() {
            let plane = dicos::decode_jpeg_xl_extra_channel(&bytes, 0, i).unwrap();
            assert_eq!(extra.data(), plane.data());
            check(plane.data(), (i + 2) * (i + 2 + updates));
            if retain {
                let later = dicos::decode_jpeg_xl_frame(&bytes, i + 1).unwrap();
                let scale = i + 2 + updates;
                check_gray(later.rgba.data(), scale);
                for (channel, plane) in later.extras.iter().enumerate() {
                    check(plane.data(), (channel + 2) * scale);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires libjxl spot and cmyk_layers conformance images"]
fn reference_frame_preserves_extra_planes() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap()).join("jxl");
    for (name, tolerance) in [("spot", 3.815e-6), ("cmyk_layers", 0.000976562)] {
        let bytes = std::fs::read(root.join(format!("{name}.jxl"))).unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        let selected = decoder.extra_channels().len() - 1;
        let mut seek = dicos::JpegXlFrameIndex::new(&bytes).unwrap();
        let descriptor = seek.extra_channel_info(selected).unwrap();
        assert_eq!(descriptor.name, decoder.extra_channels()[selected].name);
        let mut stream =
            dicos::JpegXlProgressiveDecoder::with_selected_extra_channels(&[selected]).unwrap();
        let mut remaining = bytes.as_slice();
        let range = dicos::decode_jpeg_xl_frames_with_selected_extra_channels(
            &bytes,
            0..decoder.frame_count(),
            &[selected],
        )
        .unwrap();
        assert_eq!(range.len(), decoder.frame_count());
        for (index, ranged) in range.into_iter().enumerate() {
            let frame = dicos::decode_jpeg_xl_frame(&bytes, index).unwrap();
            let indexed = seek
                .frame_with_selected_extra_channels(index, &[selected])
                .unwrap();
            assert!(
                ranged.rgba == indexed.rgba,
                "{name} frame {index} range RGBA"
            );
            assert!(
                ranged.extras == indexed.extras,
                "{name} frame {index} range extras"
            );
            assert!(indexed.rgba == frame.rgba, "{name} frame {index} RGBA");
            assert!(
                indexed.extras.as_slice() == &frame.extras[selected..],
                "{name} frame {index} extras"
            );
            let used = stream.feed(remaining).unwrap();
            remaining = &remaining[used..];
            assert!(stream.frame_complete());
            assert_eq!(stream.extra_channels().len(), 1);
            assert!(
                stream.extra_channels()[0] == frame.extras[selected],
                "{name} frame {index}"
            );
            let descriptor = stream.extra_channel_info(selected).unwrap();
            assert_eq!(descriptor.name, decoder.extra_channels()[selected].name);
            let planes = decoder.planar_frame(index).unwrap();
            assert_eq!(frame.extras.len(), planes.len() - 3);
            for (extra, plane) in frame.extras.iter().zip(&planes[3..]) {
                assert_eq!(extra.data().len(), plane.data().len());
                assert!(
                    extra
                        .data()
                        .iter()
                        .zip(plane.data())
                        .all(|(a, b)| (a - b).abs() <= tolerance),
                    "{name} frame {index}"
                );
            }
        }
        stream.finish().unwrap();
    }
}

#[test]
fn strided_output_preserves_padding_and_checks_capacity() {
    use dicos::{
        decode_jpeg_xl_extra_channel_into, decode_jpeg_xl_rgba_into, encode_jpeg_xl_gray_alpha,
        img::Image,
    };
    let input = Image::from_data(3, 2, (0..6u8).map(|i| [30 * i, 255 - i * 17]).collect()).unwrap();
    let bytes = encode_jpeg_xl_gray_alpha(&input, 8).unwrap();
    let expected = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
    let mut rgba = [[-1.; 4]; 10];
    let mut alpha = [-1.; 10];
    for stride in [0, 2, usize::MAX] {
        assert!(decode_jpeg_xl_rgba_into(&bytes, 0, &mut rgba, stride).is_err());
        assert!(decode_jpeg_xl_extra_channel_into(&bytes, 0, 0, &mut alpha, stride).is_err());
    }
    assert!(decode_jpeg_xl_rgba_into(&bytes, 0, &mut rgba[..7], 5).is_err());
    assert!(decode_jpeg_xl_extra_channel_into(&bytes, 0, 1, &mut alpha, 5).is_err());
    assert_eq!(rgba, [[-1.; 4]; 10]);
    assert_eq!(alpha, [-1.; 10]);
    assert_eq!(
        decode_jpeg_xl_rgba_into(&bytes, 0, &mut rgba[..8], 5).unwrap(),
        (3, 2)
    );
    assert_eq!(
        decode_jpeg_xl_extra_channel_into(&bytes, 0, 0, &mut alpha, 5).unwrap(),
        (3, 2)
    );
    for y in 0..2 {
        let start = 5 * y;
        assert_eq!(
            &rgba[start..start + 3],
            &expected.rgba.data()[3 * y..3 * y + 3]
        );
        assert_eq!(
            &alpha[start..start + 3],
            &expected.extras[0].data()[3 * y..3 * y + 3]
        );
        assert_eq!(rgba[start + 3..start + 5], [[-1.; 4]; 2]);
        assert_eq!(alpha[start + 3..start + 5], [-1.; 2]);
    }
}

#[test]
fn dependent_singleton_alpha_matches_expanded_animation() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for dim_shift in 1..=3 {
        let extras = [JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            bit_depth: depth,
            dim_shift,
            ..Default::default()
        }];
        let k = 1u32 << dim_shift;
        for vertical in [false, true] {
            let encode = |short| {
                let (w, h) = if vertical { (short, 7) } else { (7, short) };
                let planes = |offset| {
                    [
                        GrayImage::new(w * k, h * k, 31u32),
                        GrayImage::from_data(
                            w,
                            h,
                            (0..w * h)
                                .map(|i| {
                                    let pos = if vertical { i / w } else { i % w };
                                    offset + (pos * 57) % 121
                                })
                                .collect(),
                        )
                        .unwrap(),
                    ]
                };
                let background = planes(8);
                let foreground = planes(32);
                let base = JpegXlLayer {
                    planes: &background,
                    origin: (0, 0),
                    blend: Replace,
                    extra_blends: &[],
                    references: Default::default(),
                    info: 0u32.into(),
                };
                let overlay = JpegXlLayer {
                    planes: &foreground,
                    blend: Add,
                    extra_blends: &[Add],
                    info: 1u32.into(),
                    ..base
                };
                timing
                    .encode_layers(
                        (w * k, h * k),
                        &[
                            base,
                            overlay,
                            JpegXlLayer {
                                info: 1u32.into(),
                                ..base
                            },
                        ],
                        depth,
                        &extras,
                    )
                    .unwrap()
            };
            let data = encode(1);
            let checked = JpegXlDecoder::new_checked(&data).unwrap();
            let repaired = checked.rgba_frame(0).unwrap();
            check_frame_range(&data, 0..2);
            check_frame_range(&data, 1..2);
            let actual = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
            // Duplicating the short axis supplies the same mirrored boundary
            // without invoking the singleton path of either decoder.
            let expected = JpegXlDecoder::new_checked(&encode(2))
                .unwrap()
                .rgba_frame(0)
                .unwrap();
            let width = actual.rgba.width() as usize;
            for (i, pixel) in actual.rgba.data().iter().enumerate() {
                let reference = expected.data()[i / width * expected.width() as usize + i % width];
                assert_eq!(pixel[3], actual.extras[0].data()[i]);
                assert!((repaired.data()[i][3] - reference[3]).abs() < 1e-5);
                assert!(
                    (pixel[3] - reference[3]).abs() < 1e-5,
                    "{dim_shift} {vertical} {i} {pixel:?} {reference:?}"
                );
            }
        }
    }
}
