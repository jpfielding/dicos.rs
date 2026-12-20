#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Multiply, Replace},
    JpegXlDecoder, JpegXlLayer,
};

fn check(clamp: bool, mut verify: impl FnMut(&[u8], &[[f32; 3]], usize)) {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for colors in [1, 3] {
        for crop in [0, 1] {
            let width = 3 + 2 * crop;
            let bg = vec![GrayImage::new(width, 2, 2f32.to_bits()); colors];
            let base = JpegXlLayer {
                planes: &bg,
                origin: (0, 0),
                blend: Replace,
                extra_blends: &[],
                references: Default::default(),
                info: 0u32.into(),
            };
            let values = [-0.5f32, 0.25, 1.5];
            let fg: Vec<_> = (0..colors)
                .map(|c| {
                    let mut row = values;
                    row.rotate_left(c);
                    GrayImage::from_data(3, 2, row.map(f32::to_bits).repeat(2)).unwrap()
                })
                .collect();
            let layer = JpegXlLayer {
                planes: &fg,
                origin: (crop as i32, 0),
                blend: Multiply { clamp },
                info: 1u32.into(),
                ..base
            };
            let bytes = timing
                .encode_layers((width, 2), &[base, layer], depth, &[])
                .unwrap();
            // libjxl PerformMulBlending clamps only the foreground.
            let mut expected = vec![[2.; 3]; width as usize];
            for x in 0..3 {
                for c in 0..3 {
                    let v = values[(x + c % colors) % 3];
                    expected[x + crop as usize][c] *= if clamp { v.clamp(0., 1.) } else { v };
                }
            }
            verify(&bytes, &expected.repeat(2), colors);
        }
    }
}

#[test]
fn float_color_multiplication() {
    for clamp in [false, true] {
        check(clamp, |bytes, expected, colors| {
            let decoder = JpegXlDecoder::new_checked(bytes).unwrap();
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(planes.len(), colors);
            for (c, plane) in planes.iter().enumerate() {
                assert_eq!(
                    plane.data(),
                    expected.iter().map(|p| p[c]).collect::<Vec<_>>()
                );
            }
        });
    }
}

#[cfg(feature = "jpeg-xl-reference")]
fn reference(clamp: bool) {
    check(clamp, |bytes, expected, _| {
        let expected: Vec<_> = expected.iter().map(|&[r, g, b]| [r, g, b, 1.]).collect();
        assert_eq!(
            dicos::decode_jpeg_xl_rgba(bytes, 0).unwrap().data(),
            expected
        );
        assert_eq!(
            dicos::decode_jpeg_xl_frame(bytes, 0).unwrap().rgba.data(),
            expected
        );
        assert_eq!(
            dicos::decode_jpeg_xl_frames(bytes, 0..1).unwrap()[0]
                .rgba
                .data(),
            expected
        );
        let width = expected.len() / 2;
        let stride = width + 2;
        let mut out = vec![[-7.; 4]; stride * 2];
        assert_eq!(
            dicos::decode_jpeg_xl_rgba_into(bytes, 0, &mut out, stride).unwrap(),
            (width as u32, 2)
        );
        for (row, want) in out.chunks_exact(stride).zip(expected.chunks_exact(width)) {
            assert_eq!(&row[..width], want);
            assert_eq!(&row[width..], &[[-7.; 4]; 2]);
        }
    });
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn reference_float_multiplication() {
    reference(false);
    reference(true);
}
