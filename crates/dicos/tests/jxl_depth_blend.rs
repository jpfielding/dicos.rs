#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Depth,
    JpegXlLayer,
};

#[test]
fn depth_does_not_supply_color_opacity() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Depth,
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let bg = [GrayImage::new(7, 19, 48u32), GrayImage::new(1, 3, 80)];
    let fg = [GrayImage::new(7, 19, 24u32), GrayImage::new(1, 3, 32)];
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let top = JpegXlLayer {
        planes: &fg,
        blend: Add,
        info: 1u32.into(),
        ..base
    };
    let container = timing
        .encode_layers((7, 19), &[base, top], depth, &extras)
        .unwrap();
    let offset = container.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let data = &container[offset..];
    let parsed = jxl_oxide::JxlImage::builder().read(data).unwrap();
    let start = parsed.frame_offset(1).unwrap();
    // Two Add operations, duration 1, last, unnamed. Replace the first
    // four-bit Add with Over or MulAdd, selector 0, clamp off, source 1.
    assert_eq!(&data[start + 2..start + 5], &[0x55, 5, 0]);
    for (mode, bits, expected) in [(2u32, 7, 24.), (3, 9, 72.)] {
        let mut stream = data.to_vec();
        stream.splice(
            start + 2..start + 5,
            (mode | (1 << (bits - 2)) | (0x55 << bits)).to_le_bytes(),
        );
        let check = |values: &[f32], target: f32| {
            assert!(
                values.iter().all(|v| (255. * v - target).abs() < 0.001),
                "{mode} {} {target}",
                values[0] * 255.
            )
        };
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let frame = dicos::decode_jpeg_xl_frame(&stream, 0).unwrap();
            check(
                &frame.rgba.data().iter().map(|v| v[0]).collect::<Vec<_>>(),
                expected,
            );
            check(frame.extras[0].data(), 112.);
        }
        let planes = JpegXlDecoder::new_checked(&stream)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        check(planes[0].data(), expected);
        check(planes[1].data(), 112.);
    }
}
