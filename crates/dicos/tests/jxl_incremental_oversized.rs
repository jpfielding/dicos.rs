#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlModularOptions, JpegXlProgressiveDecoder,
};

fn stream(with_depth: bool) -> Vec<u8> {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let mut saved = vec![GrayImage::from_data(13, 9, (0..117u32).collect()).unwrap()];
    let mut overlay = vec![GrayImage::new(9, 6, 20)];
    let mut extras = vec![];
    if with_depth {
        extras.push(JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Depth,
            bit_depth: depth,
            ..Default::default()
        });
        saved.push(GrayImage::from_data(13, 9, (0..117u32).rev().collect()).unwrap());
        overlay.push(GrayImage::new(9, 6, 7));
    }
    let hidden = JpegXlLayer {
        planes: &saved,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let mut add = JpegXlLayer {
        planes: &overlay,
        blend: JpegXlBlend::Add,
        info: 1u32.into(),
        ..hidden
    };
    add.info.name = "first";
    let mut last = add;
    last.info.name = "last";
    JpegXlModularOptions::default()
        .encode_layers_with_references(timing, (9, 6), &[hidden, add, last], depth, &extras)
        .unwrap()
}

fn feed(
    decoder: &mut JpegXlProgressiveDecoder,
    data: &[u8],
    step: usize,
    check_depth: bool,
) -> usize {
    let (mut start, mut end, mut visible) = (0, 0, 0);
    while !decoder.is_finished() {
        end = (end + step).min(data.len());
        let n = decoder.feed(&data[start..end]).unwrap();
        assert!(n <= end - start);
        start += n;
        if decoder.frame_complete() {
            assert_eq!(decoder.frame_name(), Some(["first", "last"][visible]));
            if check_depth {
                let reference = dicos::decode_jpeg_xl_frame(data, visible).unwrap();
                let planes = decoder.extra_channels();
                assert_eq!(planes.len(), 1);
                assert_eq!((planes[0].width(), planes[0].height()), (9, 6));
                assert_eq!(planes[0].data(), reference.extras[0].data());
                for (i, &v) in planes[0].data().iter().enumerate() {
                    let value = 116 - (i / 9 * 13 + i % 9) + 7 * (visible + 1);
                    assert!((v * 255. - value as f32).abs() < 1e-4);
                }
            } else {
                assert!(decoder.extra_channels().is_empty());
            }
            visible += 1;
            let image = decoder.image().unwrap();
            assert_eq!((image.width(), image.height()), (9, 6));
            for (i, pixel) in image.data().iter().enumerate() {
                let value = (i / 9 * 13 + i % 9 + 20 * visible) as f32 / 255.;
                assert!(pixel[..3].iter().all(|v| (v - value).abs() < 1e-5));
                assert_eq!(pixel[3], 1.);
            }
        } else if n == 0 && end == data.len() {
            break;
        }
    }
    visible
}

#[test]
fn hidden_oversized_background_across_chunks() {
    let data = stream(false);
    for step in [data.len(), 17, 1] {
        let mut decoder = JpegXlProgressiveDecoder::with_modular_replay();
        assert_eq!(feed(&mut decoder, &data, step, false), 2);
        decoder.finish().unwrap();
        assert_eq!(decoder.feed(&[]).unwrap(), 0);
    }
}

#[test]
fn truncated_last_layer_is_not_complete() {
    let data = stream(false);
    let mut decoder = JpegXlProgressiveDecoder::with_modular_replay();
    assert_eq!(feed(&mut decoder, &data[..data.len() - 1], 7, false), 1);
    assert!(!decoder.is_finished());
    assert!(decoder.finish().is_err());
    decoder.reset();
    assert_eq!(feed(&mut decoder, &data, 7, false), 2);
    decoder.finish().unwrap();
}

#[test]
fn oversized_depth_survives_recovery_and_reset() {
    let data = stream(true);
    let mut decoder = JpegXlProgressiveDecoder::with_extra_channels();
    for step in [data.len(), 1] {
        assert!(decoder.extra_channels().is_empty());
        assert_eq!(feed(&mut decoder, &data, step, true), 2);
        decoder.finish().unwrap();
        decoder.reset();
    }
}
