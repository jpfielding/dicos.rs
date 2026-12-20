#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlLayer,
};
use jxl_oxide::frame::BlendMode;

#[test]
fn color_blends_without_extra_channels() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    for channels in [1, 3] {
        let background = [32u32, 49, 67].map(|v| GrayImage::new(9, 7, v));
        for (origin, w, h) in [((0, 0), 9, 7), ((2, 3), 5, 2)] {
            let foreground = [73u32, 27, 18].map(|v| GrayImage::new(w, h, v));
            for (blend, mode) in [
                (
                    Over {
                        alpha: 0,
                        clamp: false,
                    },
                    BlendMode::Blend,
                ),
                (
                    MulAdd {
                        alpha: 0,
                        clamp: false,
                    },
                    BlendMode::MulAdd,
                ),
            ] {
                let base = JpegXlLayer {
                    planes: &background[..channels],
                    origin: (0, 0),
                    blend: Replace,
                    extra_blends: &[],
                    references: Default::default(),
                    info: 0u32.into(),
                };
                let top = JpegXlLayer {
                    planes: &foreground[..channels],
                    origin,
                    blend,
                    info: 1u32.into(),
                    ..base
                };
                let bytes = timing
                    .encode_layers((9, 7), &[base, top], depth, &[])
                    .unwrap();
                let parsed = jxl_oxide::JxlImage::builder()
                    .read(bytes.as_slice())
                    .unwrap();
                let header = parsed.frame(1).unwrap().header();
                assert_eq!(header.blending_info.mode, mode);
                assert!(header.ec_blending_info.is_empty());
                let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
                let check = |out: &GrayImage<[f32; 4]>| {
                    assert_eq!((out.width(), out.height()), (9, 7));
                    for (i, pixel) in out.data().iter().enumerate() {
                        let x = (i % 9) as i32 - origin.0;
                        let y = (i / 9) as i32 - origin.1;
                        let inside = (0..w as i32).contains(&x) && (0..h as i32).contains(&y);
                        for c in 0..3 {
                            let bg = background[c % channels].data()[0];
                            let fg = foreground[c % channels].data()[0];
                            let expected = if !inside {
                                bg
                            } else if mode == BlendMode::Blend {
                                fg
                            } else {
                                bg + fg
                            };
                            assert!(
                                (pixel[c] * 255. - expected as f32).abs() < 1e-4,
                                "{channels} {origin:?} {mode:?} at {i} channel {c}: {pixel:?}"
                            );
                        }
                        assert_eq!(pixel[3], 1.);
                    }
                };
                check(&decoder.rgba_frame(0).unwrap());
                #[cfg(feature = "jpeg-xl-reference")]
                check(&dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap());
            }
        }
    }
}
