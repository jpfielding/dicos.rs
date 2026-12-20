#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Replace},
    JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn partial_float_clear_restores_live_slots() {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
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
    let planes = |values: [f32; 5]| values.map(|v| GrayImage::new(3, 2, v.to_bits()));
    let base = [-0.25, 0.5, 0.25, -0.5, 0.75];
    let background = planes(base);
    let foreground = planes([0.125, -0.25, 0.5, 0.25, 0.125]);
    let zeros = planes([0.; 5]);
    let mut layers: Vec<_> = (0..4)
        .map(|slot| JpegXlLayer {
            planes: &background,
            origin: (0, 0),
            blend: Add,
            extra_blends: &[],
            references: JpegXlReferences {
                source: slot,
                save_as: slot,
                extra_sources: &[],
            },
            info: 0.into(),
        })
        .collect();
    // All four slots supply live planes. No saved alpha is neutral for Replace.
    let mixed = JpegXlLayer {
        planes: &foreground,
        extra_blends: &[Add, Add, Add, Replace],
        references: JpegXlReferences {
            source: 0,
            save_as: 0,
            extra_sources: &[1, 2, 3, 0],
        },
        info: 1.into(),
        ..layers[0]
    };
    layers.push(mixed);
    for source in 0..4 {
        layers.push(JpegXlLayer {
            planes: &zeros,
            references: JpegXlReferences {
                source,
                save_as: 0,
                extra_sources: &[],
            },
            info: 1.into(),
            ..layers[0]
        });
    }
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((3, 2), &layers, depth, &extras)
        .unwrap();
    // Read directly to ensure the wire header works without decoder repair.
    let raw = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let modes = &raw.frame_header(0).unwrap().ec_blending_info;
    assert_eq!(modes[3].mode, jxl_oxide::frame::BlendMode::Add);
    assert!(raw.num_loaded_frames() > layers.len());
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 5);
    for index in [4, 2, 0, 3, 1] {
        let pixels = decoder.planar_frame(index).unwrap();
        let expected = if index == 0 {
            [-0.125, 0.25, 0.75, -0.25, 0.125]
        } else {
            base
        };
        assert_eq!(pixels.len(), 5);
        for (plane, value) in pixels.iter().zip(expected) {
            assert_eq!(plane.data(), &[value; 6], "frame {index}");
        }
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let reference = dicos::decode_jpeg_xl_frame(&bytes, index).unwrap();
            assert_eq!(reference.extras.len(), 4);
            for (plane, peer) in pixels[1..].iter().zip(&reference.extras) {
                assert_eq!(plane.data(), peer.data(), "reference frame {index}");
            }
        }
    }

    // Each slot's accumulated alpha overflows despite finite inputs.
    // Multiplying infinity by zero would turn the replaced alpha into NaN.
    let huge = planes([0., 0., 0., 0., f32::MAX]);
    let additions: Vec<_> = layers[..4]
        .iter()
        .map(|layer| JpegXlLayer {
            planes: &huge,
            ..*layer
        })
        .collect();
    layers.splice(4..4, additions.iter().chain(&additions).copied());
    let bytes = timing
        .encode_layers((3, 2), &layers, depth, &extras)
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.planar_frame(0).unwrap()[4].data(), &[0.125; 6]);
}
