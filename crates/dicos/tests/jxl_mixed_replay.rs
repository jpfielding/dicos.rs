#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn replay_mixed_layer_when_all_slots_are_live() {
    check_replay(false);
}

#[test]
fn replay_self_reading_layer_from_initial_blank_canvas() {
    check_replay(true);
}

fn check_replay(self_read: bool) {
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
    // In the second case every slot reads its own initial blank canvas.
    // Slot 1 must be restored with both the correct gray and alpha.
    let layers = [
        layer(0, 0, 0),
        JpegXlLayer {
            extra_blends: &[Replace],
            ..layer(u8::from(self_read), 1, 1)
        },
        layer(2, 2, 1),
        layer(3, 3, 1),
        JpegXlLayer {
            extra_blends: &[Replace],
            ..layer(0, 0, 1)
        },
        layer(2, 0, 1),
        layer(3, 0, 1),
        layer(1, 0, 1),
    ];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((3, 2), &layers, depth, &extras)
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 7);
    let first = if self_read { 10. } else { 20. };
    for (index, gray, alpha) in [
        (6, first + 10., 50.),
        (3, 20., 25.),
        (0, first, 25.),
        (4, 20., 50.),
        (5, 20., 50.),
    ] {
        let pixels = decoder.planar_frame(index).unwrap();
        for (plane, value) in pixels.iter().zip([gray, alpha]) {
            assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
        }
    }
}

#[test]
fn replay_self_updates_to_populated_slots() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let planes = [GrayImage::new(3, 2, 2u32), GrayImage::new(3, 2, 3u32)];
    let add = |source, save_as, ticks: u32| JpegXlLayer {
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
    // Every slot needs the same number of hidden layers for restoration.
    // The longer chain exceeds the old 32-layer per-slot limit.
    for count in [2, 33] {
        let mut layers = Vec::new();
        for slot in 0..4 {
            layers.extend(std::iter::repeat_n(add(slot, slot, 0), count));
        }
        layers.push(JpegXlLayer {
            extra_blends: &[Replace],
            ..add(0, 0, 1)
        });
        for slot in 1..4 {
            layers.push(add(slot, 0, 1));
        }
        let timing = JpegXlAnimation {
            ticks_per_second_numerator: 24,
            ticks_per_second_denominator: 1,
            loop_count: 0,
        };
        let bytes = timing
            .encode_layers((3, 2), &layers, depth, &extras)
            .unwrap();
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        assert_eq!(decoder.frame_count(), 4);
        for index in [3, 1, 0, 2] {
            let pixels = decoder.planar_frame(index).unwrap();
            let total = (count + 1) as f32;
            for (plane, value) in pixels
                .iter()
                .zip([total * 2., if index == 0 { 3. } else { total * 3. }])
            {
                assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
            }
        }
    }
}

#[test]
fn all_four_sources_share_a_neutral_alpha_plane() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        JpegXlExtraChannelType::Depth,
        JpegXlExtraChannelType::SelectionMask,
        JpegXlExtraChannelType::Thermal,
        JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    for alpha in [0, 255] {
        let base = [10, 20, 30, 40, alpha].map(|v| GrayImage::new(3, 2, v));
        let front = [1, 2, 3, 4, 75].map(|v| GrayImage::new(3, 2, v));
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
            save(2),
            save(3),
            JpegXlLayer {
                planes: &front,
                blend: Add,
                extra_blends: &[Add, Add, Add, Replace],
                references: JpegXlReferences {
                    source: 0,
                    save_as: 0,
                    extra_sources: &[1, 2, 3, 0],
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
        for (plane, value) in pixels.iter().zip([11., 22., 33., 44., 75.]) {
            assert!(plane.data().iter().all(|v| (v * 255.).round() == value));
        }
    }
}

#[test]
fn partial_clear_preserves_background_alpha_used_by_over() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        JpegXlExtraChannelType::Depth,
        JpegXlExtraChannelType::SelectionMask,
        JpegXlExtraChannelType::Thermal,
        JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let base = [20, 20, 30, 40, 128].map(|v| GrayImage::new(3, 2, v));
    let front = [200, 2, 3, 4, 128].map(|v| GrayImage::new(3, 2, v));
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
        save(2),
        save(3),
        JpegXlLayer {
            planes: &front,
            blend: Over {
                alpha: 3,
                clamp: false,
            },
            extra_blends: &[Add, Add, Add, Replace],
            references: JpegXlReferences {
                source: 0,
                save_as: 0,
                extra_sources: &[1, 2, 3, 0],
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
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    let pixels = decoder.planar_frame(0).unwrap();
    assert_eq!(pixels.len(), 5);
    // Color Over writes the combined opacity, overriding the alpha plane's
    // Replace mode. Both foreground and background opacity are 128/255.
    let opacity = 1.0 - (1.0 - 128.0 / 255.0_f32).powi(2);
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let reference = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
        assert!((reference.extras[3].data()[0] - opacity).abs() < 1e-6);
    }
    for (plane, value) in pixels
        .iter()
        .zip([140., 22., 33., 44., (opacity * 255.).round()])
    {
        assert!(
            plane.data().iter().all(|v| (v * 255.).round() == value),
            "{value}: {:?}",
            plane.data()
        );
    }

    // Read every slot again. Replaying an Add frame without first
    // clearing the retained planes would double the previous samples.
    let mut all_live = layers.to_vec();
    for (slot, layer) in all_live[..4].iter_mut().enumerate() {
        layer.blend = Add;
        layer.references.source = slot as u8;
    }
    let zeros = [0; 5].map(|v| GrayImage::new(3, 2, v));
    all_live.extend((0..4).map(|source| JpegXlLayer {
        planes: &zeros,
        blend: Add,
        references: JpegXlReferences {
            source,
            save_as: 0,
            extra_sources: &[],
        },
        info: 1.into(),
        ..save(0)
    }));
    let bytes = timing
        .encode_layers((3, 2), &all_live, depth, &extras)
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 5);
    for index in [4, 2, 1, 3] {
        let restored = decoder.planar_frame(index).unwrap();
        assert_eq!(restored.len(), 5);
        for (plane, expected) in restored.iter().zip(&base) {
            assert!(plane
                .data()
                .iter()
                .zip(expected.data())
                .all(|(v, &word)| (v * 255.).round() == word as f32));
        }
    }
    let mixed = decoder.planar_frame(0).unwrap();
    for (actual, expected) in mixed.iter().zip(&pixels) {
        assert_eq!(actual.data(), expected.data());
    }
}
