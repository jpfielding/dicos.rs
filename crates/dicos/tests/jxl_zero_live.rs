#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Replace},
    JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn signed_zero_survives_replacement_with_four_live_slots() {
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
    let mut foreground = planes([0.125, -0.25, 0.5, 0.25, -0.0]);
    for v in foreground[4].data_mut().iter_mut().skip(1).step_by(2) {
        *v = 0.0_f32.to_bits();
    }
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
    let expected = foreground[4].data();
    let bits = |plane: &[f32]| plane.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let peer = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
        assert_eq!(bits(peer.extras[3].data()), expected, "reference");
    }
    let rendered = raw.render_frame(0).unwrap().image_all_channels();
    let alpha: Vec<_> = rendered
        .buf_grouped::<5>()
        .iter()
        .map(|p| p[4].to_bits())
        .collect();
    assert_eq!(alpha, expected, "jxl-oxide");

    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(bits(decoder.planar_frame(0).unwrap()[4].data()), expected);
    for index in 1..=4 {
        assert_eq!(
            decoder.planar_frame(index).unwrap()[4].data(),
            &[base[4]; 6]
        );
    }
}
