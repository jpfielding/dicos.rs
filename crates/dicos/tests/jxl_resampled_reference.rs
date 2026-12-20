#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlLayer,
    JpegXlModularOptions,
};
use jxl_frame::header::FrameType;

#[test]
fn resampled_hidden_background_survives_a_displayed_crop() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let canvas = (33u32, 25u32);
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let opts = JpegXlModularOptions::default();
    for factor in [2, 4, 8] {
        let (w, h) = (canvas.0.div_ceil(factor), canvas.1.div_ceil(factor));
        let samples = (0..w * h).map(|i| 24 + (i * 17) % 150).collect();
        let base = JpegXlLayer {
            planes: &[GrayImage::from_data(w, h, samples).unwrap()],
            origin: (0, 0),
            blend: JpegXlBlend::Replace,
            extra_blends: &[],
            references: Default::default(),
            info: 0u32.into(),
        };
        let patch = JpegXlLayer {
            planes: &[GrayImage::new(5, 3, 240)],
            origin: (3, 5),
            info: 1u32.into(),
            ..base
        };
        let layers = [(base, canvas, factor), (patch, (5, 3), 1)];
        for nearest in [false, true] {
            let data = if nearest {
                opts.encode_layers_nearest_with_references(timing, canvas, &layers, depth, &[])
            } else {
                opts.encode_layers_resampled_with_references(timing, canvas, &layers, depth, &[])
            }
            .unwrap();
            let parsed = jxl_oxide::JxlImage::builder()
                .read(data.as_slice())
                .unwrap();
            let header = parsed.frame(0).unwrap().header();
            assert_eq!(header.frame_type, FrameType::ReferenceOnly);
            assert_eq!(header.upsampling, factor);
            assert!(!header.save_before_ct);
            let decoder = JpegXlDecoder::new_checked(&data).unwrap();
            assert_eq!(decoder.frame_count(), 1);
            let actual = decoder.rgba_frame(0).unwrap();
            #[cfg(feature = "jpeg-xl-reference")]
            let peer = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
            for (i, &pixel) in actual.data().iter().enumerate() {
                let (x, y) = (i as u32 % canvas.0, i as u32 / canvas.0);
                if (3..8).contains(&x) && (5..8).contains(&y) {
                    assert_eq!((pixel[0] * 255.).round(), 240.);
                } else if nearest {
                    let sample = base.planes[0].data()[((y / factor) * w + x / factor) as usize];
                    assert_eq!((pixel[0] * 255.).round() as u32, sample);
                } else {
                    assert!((0.05..0.75).contains(&pixel[0]));
                }
                #[cfg(feature = "jpeg-xl-reference")]
                for (a, b) in pixel.into_iter().zip(peer.data()[i]) {
                    assert!(
                        (a - b).abs() < 1e-5,
                        "{factor}x nearest={nearest} at ({x},{y}) {a} vs {b}"
                    );
                }
            }
        }
    }
}
