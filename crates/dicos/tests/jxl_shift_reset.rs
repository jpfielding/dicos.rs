#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn replace_subsampled_plane_with_four_live_sources() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [1, 2, 0, 1].map(|dim_shift| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    let planes = |[a, b, c, d, e]: [u32; 5]| {
        [
            GrayImage::new(9, 7, a),
            GrayImage::new(5, 4, b),
            GrayImage::new(3, 2, c),
            GrayImage::new(9, 7, d),
            GrayImage::new(5, 4, e),
        ]
    };
    let values = [10, 20, 30, 40, 50];
    let base = planes(values);
    let front = planes([1, 2, 3, 4, 75]);
    let zeros = planes([0; 5]);
    let save = |slot| JpegXlLayer {
        planes: &base,
        origin: (0, 0),
        blend: Add,
        extra_blends: &[],
        references: JpegXlReferences {
            source: slot,
            save_as: slot,
            extra_sources: &[],
        },
        info: 0.into(),
    };
    let mut layers = vec![
        save(0),
        save(1),
        save(2),
        save(3),
        JpegXlLayer {
            planes: &front,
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
    // Each slot must still provide the original planes after the mixed layer.
    layers.extend((0..4).map(|source| JpegXlLayer {
        planes: &zeros,
        references: JpegXlReferences {
            source,
            save_as: 0,
            extra_sources: &[],
        },
        info: 1.into(),
        ..save(0)
    }));
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((9, 7), &layers, depth, &extras)
        .unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    // The mixed frame needs a selective clear, a full reset and replay.
    assert_eq!(parsed.num_loaded_frames(), layers.len() + 3);
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 5);
    for index in [0, 4, 2, 1, 3] {
        let pixels = decoder.planar_frame(index).unwrap();
        let expected = if index == 0 {
            [11, 22, 33, 44, 75]
        } else {
            values
        };
        assert_eq!(pixels.len(), 5);
        for (plane, value) in pixels.iter().zip(expected) {
            assert_eq!(plane.data().len(), 63);
            assert!(
                plane
                    .data()
                    .iter()
                    .all(|v| (v * 255.).round() == value as f32),
                "{index} expected {value}, got {:?}",
                plane.data()
            );
        }
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let frame = dicos::decode_jpeg_xl_frame(&bytes, index).unwrap();
            assert_eq!(frame.extras.len(), 4);
            for (plane, reference) in pixels[1..].iter().zip(&frame.extras) {
                assert_eq!(plane.data().len(), reference.data().len());
                for (a, b) in plane.data().iter().zip(reference.data()) {
                    assert!((a - b).abs() < 1e-6);
                }
            }
        }
    }
}
