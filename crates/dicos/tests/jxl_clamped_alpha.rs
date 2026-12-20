#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlLayer,
};

#[test]
fn straight_alpha_clamps_foreground_across_reference_outputs() {
    for dim_shift in [0, 1] {
        check(dim_shift);
    }
}

fn check(dim_shift: u32) {
    let color = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        Depth,
        Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: JpegXlBitDepth::FloatSample {
            bits_per_sample: 32,
            exp_bits: 8,
        },
        dim_shift,
        ..Default::default()
    });
    let planes = |w, v: f32| {
        [
            GrayImage::new(w, 2, 32u32),
            GrayImage::new(w >> dim_shift, 2 >> dim_shift, 0.125f32.to_bits()),
            GrayImage::new(w >> dim_shift, 2 >> dim_shift, v.to_bits()),
        ]
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for width in [2, 6] {
        let background = planes(width, 0.5);
        let front = planes(2, 1.5);
        let base = JpegXlLayer {
            planes: &background,
            origin: (0, 0),
            blend: Replace,
            extra_blends: &[],
            references: Default::default(),
            info: 0u32.into(),
        };
        let overlay = JpegXlLayer {
            planes: &front,
            origin: ((width as i32 - 2) / 2, 0),
            blend: Add,
            extra_blends: &[Add, Multiply { clamp: true }],
            info: 1u32.into(),
            ..base
        };
        let data = timing
            .encode_layers((width, 2), &[base, overlay, overlay], color, &extras)
            .unwrap();
        let primary = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        let full = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
        let range = dicos::decode_jpeg_xl_frames(&data, 0..1).unwrap();
        let channel = dicos::decode_jpeg_xl_extra_channel(&data, 0, 1).unwrap();
        let rgba = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
        let mut progressive = dicos::JpegXlProgressiveDecoder::with_modular_replay();
        let mut frames = 0;
        for (i, byte) in data.iter().enumerate() {
            assert_eq!(progressive.feed(std::slice::from_ref(byte)).unwrap(), 1);
            if progressive.frame_complete() {
                if frames == 0 {
                    assert!(i + 1 < data.len());
                    assert!(progressive.finish().is_err());
                    assert_eq!(progressive.image().unwrap(), &rgba);
                } else {
                    assert_eq!(
                        progressive.image().unwrap(),
                        &dicos::decode_jpeg_xl_rgba(&data, 1).unwrap()
                    );
                }
                frames += 1;
            }
        }
        progressive.finish().unwrap();
        assert_eq!(frames, 2);
        let stride = width as usize + 1;
        let mut padded = vec![[-1.; 4]; stride * 2];
        dicos::decode_jpeg_xl_rgba_into(&data, 0, &mut padded, stride).unwrap();
        let mut samples = vec![-1.; stride * 2];
        dicos::decode_jpeg_xl_extra_channel_into(&data, 0, 1, &mut samples, stride).unwrap();
        for row in samples.chunks_exact(stride) {
            assert_eq!(row[stride - 1], -1.);
            assert!(row[..stride - 1].iter().all(|v| *v == 0.5));
        }
        for plane in [&primary[2], &full.extras[1], &range[0].extras[1], &channel] {
            assert!(plane.data().iter().all(|v| *v == 0.5), "{:?}", plane.data());
        }
        for image in [&full.rgba, &range[0].rgba, &rgba] {
            assert!(image.data().iter().all(|p| p[3] == 0.5));
        }
        for row in padded.chunks_exact(stride) {
            assert_eq!(row[stride - 1], [-1.; 4]);
            assert!(row[..stride - 1].iter().all(|p| p[3] == 0.5));
        }
    }
}
