#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{MulAdd, Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlLayer,
};

#[test]
fn singleton_alpha_drives_color_and_depth() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    for associated in [false, true] {
        for dim_shift in 1..=3 {
            let extras = [
                Alpha {
                    alpha_associated: associated,
                },
                Depth,
            ]
            .map(|ty| JpegXlExtraChannel {
                ty,
                bit_depth: depth,
                dim_shift,
                ..Default::default()
            });
            let k = 1 << dim_shift;
            for (w, h) in [(1, 5), (5, 1)] {
                let size = (w * k, h * k);
                let base_planes = [
                    GrayImage::new(size.0, size.1, 48u32),
                    GrayImage::new(w, h, 128),
                    GrayImage::new(w, h, 80),
                ];
                let top_planes = [
                    GrayImage::new(size.0, size.1, 24u32),
                    GrayImage::from_data(w, h, vec![64, 227, 111, 96, 196]).unwrap(),
                    GrayImage::new(w, h, 32),
                ];
                let base = JpegXlLayer {
                    planes: &base_planes,
                    origin: (0, 0),
                    blend: Replace,
                    extra_blends: &[],
                    references: Default::default(),
                    info: 0u32.into(),
                };
                let top = JpegXlLayer {
                    planes: &top_planes,
                    info: 1u32.into(),
                    ..base
                };
                let raw = timing.encode_layers(size, &[top], depth, &extras).unwrap();
                let foreground = JpegXlDecoder::new_checked(&raw)
                    .unwrap()
                    .planar_frame(0)
                    .unwrap();
                for blend in [
                    Over {
                        alpha: 0,
                        clamp: true,
                    },
                    MulAdd {
                        alpha: 0,
                        clamp: false,
                    },
                ] {
                    let overlay = JpegXlLayer {
                        blend,
                        extra_blends: &[blend, blend],
                        ..top
                    };
                    let data = timing
                        .encode_layers(size, &[base, overlay], depth, &extras)
                        .unwrap();
                    let case = format!("{associated} {size:?} {blend:?}");
                    let check = |actual: f32, expected: f32| {
                        assert!(
                            (actual - expected).abs() < 1e-5,
                            "{case} {actual} != {expected}"
                        )
                    };
                    #[cfg(feature = "jpeg-xl-reference")]
                    let reference = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
                    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
                    let planes = decoder.planar_frame(0).unwrap();
                    let rgba = decoder.rgba_frame(0).unwrap();
                    for (i, &alpha) in foreground[1].data().iter().enumerate() {
                        let bg = 128. / 255.;
                        let over = matches!(blend, Over { .. });
                        let opacity = if over { alpha + bg * (1. - alpha) } else { bg };
                        let compose = |base: f32, top: f32| {
                            let (base, top) = (base / 255., top / 255.);
                            if !over {
                                base + top * alpha
                            } else if associated {
                                top + base * (1. - alpha)
                            } else {
                                (top * alpha + base * bg * (1. - alpha)) / opacity
                            }
                        };
                        let color = compose(48., 24.);
                        let z = compose(80., 32.);
                        check(planes[0].data()[i], color);
                        check(planes[1].data()[i], opacity);
                        check(planes[2].data()[i], z);
                        for c in 0..3 {
                            check(rgba.data()[i][c], color);
                        }
                        check(rgba.data()[i][3], opacity);
                        #[cfg(feature = "jpeg-xl-reference")]
                        {
                            check(reference.extras[0].data()[i], opacity);
                            check(reference.extras[1].data()[i], z);
                            check(reference.rgba.data()[i][0], color);
                            check(reference.rgba.data()[i][3], opacity);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn color_over_uses_separate_alpha_slot_and_overrides_add() {
    use dicos::{JpegXlBlend::Add, JpegXlReferences};
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    }];
    let planes = |gray, alpha| [GrayImage::new(2, 6, gray), GrayImage::new(1, 3, alpha)];
    let a = planes(64, 192);
    let b = planes(12, 85);
    let c = planes(144, 102);
    let base = JpegXlLayer {
        planes: &a,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let other = JpegXlLayer {
        planes: &b,
        references: JpegXlReferences {
            save_as: 2,
            ..Default::default()
        },
        ..base
    };
    let overlay = JpegXlLayer {
        planes: &c,
        blend: Over {
            alpha: 0,
            clamp: true,
        },
        extra_blends: &[Add],
        references: JpegXlReferences {
            source: 1,
            extra_sources: &[2],
            save_as: 0,
        },
        info: 1u32.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((2, 6), &[base, other, overlay], depth, &extras)
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    let output = decoder.rgba_frame(0).unwrap();
    let planes = decoder.planar_frame(0).unwrap();
    // Slot 1 supplies gray 64, slot 2 supplies alpha 1/3. With top alpha
    // 2/5, the background weight is 1/5 and the combined alpha is 3/5.
    let gray = (64. + 2. * 144.) / (3. * 255.);
    let alpha = 3. / 5.;
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
    for (i, p) in output.data().iter().enumerate() {
        let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} != {b}");
        close(p[0], gray);
        close(p[3], alpha);
        close(planes[0].data()[i], gray);
        close(planes[1].data()[i], alpha);
        #[cfg(feature = "jpeg-xl-reference")]
        {
            close(reference.rgba.data()[i][0], gray);
            close(reference.rgba.data()[i][3], alpha);
            close(reference.extras[0].data()[i], alpha);
        }
    }
}

#[test]
fn singleton_color_without_alpha_uses_color_fallbacks() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let a = [GrayImage::new(1, 4, 48u32)];
    let b = [GrayImage::new(1, 4, 24u32)];
    let base = JpegXlLayer {
        planes: &a,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let top = JpegXlLayer {
        planes: &b,
        info: 1u32.into(),
        blend: dicos::JpegXlBlend::Add,
        ..base
    };
    let data = timing
        .encode_layers((1, 4), &[base, top], depth, &[])
        .unwrap();
    let offset = data.windows(2).position(|p| p == [255, 10]).unwrap();
    let mut data = data[offset..].to_vec();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    let first = parsed.frame_offset(0).unwrap();
    let second = parsed.frame_offset(1).unwrap();
    // Double both 9-bit canvas dimensions and set both frame upsampling
    // selectors to 2x. The stored 1x4 planes remain unchanged.
    data[2] |= 7 << 3;
    data[4] |= 1 << 1;
    data[first] |= 128;
    data[second] |= 128;
    // Replace the two-bit Add field at bit 14 with Over or four-bit
    // MulAdd. Without extras neither writes alpha or clamp bits. The
    // longer mode needs another byte before the table of contents.
    for (mode, expected) in [(2, 24.), (3, 72.)] {
        let mut stream = data.clone();
        stream[second + 1] = (stream[second + 1] & 63) | (mode << 6);
        if mode == 3 {
            stream.insert(second + 4, 0);
            let rest = u16::from_le_bytes(stream[second + 2..second + 4].try_into().unwrap());
            stream[second + 2..second + 4].copy_from_slice(&(rest << 2).to_le_bytes());
        }
        let planes = JpegXlDecoder::new_checked(&stream)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        assert_eq!((planes[0].width(), planes[0].height()), (2, 8));
        assert!(planes[0]
            .data()
            .iter()
            .all(|v| (v * 255. - expected).abs() < 1e-4));
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let rgba = dicos::decode_jpeg_xl_rgba(&stream, 0).unwrap();
            assert!(rgba
                .data()
                .iter()
                .all(|v| (v[0] * 255. - expected).abs() < 1e-4));
        }
    }
}
