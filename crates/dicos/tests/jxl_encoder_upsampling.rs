#![cfg(feature = "jpeg-xl-encode")]

use dicos::{encode_jpeg_xl_with_upsampling, img::Image, JpegXlDecoder};

fn check<const N: usize>(factor: u32, bits: u16, neutral: bool) {
    let (w, h) = (57, 43);
    let max = (1u32 << bits) - 1;
    let pixels = (0..w * h)
        .map(|i| {
            let cell = (i % w) / factor + 71 * ((i / w) / factor);
            std::array::from_fn(|c| {
                let alpha = N % 2 == 0 && c == N - 1;
                let c = if neutral && !alpha { 0 } else { c };
                if alpha && cell % 3 == 0 {
                    0
                } else {
                    ((cell * (41 + c as u32 * 33) + 17) & max) as u16
                }
            })
        })
        .collect();
    let image = Image::<[u16; N]>::from_data(w, h, pixels).unwrap();
    let encoded = encode_jpeg_xl_with_upsampling(&image, bits).unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(encoded.as_slice())
        .unwrap();
    assert_eq!(
        parsed.frame(0).unwrap().header().upsampling,
        factor,
        "N={N} bits={bits}"
    );
    if N % 2 == 0 {
        assert_eq!(parsed.frame(0).unwrap().header().ec_upsampling, [factor]);
    }
    let planes = JpegXlDecoder::new(&encoded)
        .unwrap()
        .planar_frame(0)
        .unwrap();
    assert_eq!(planes.len(), N);
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&encoded, 0).unwrap();
    for (c, plane) in planes.iter().enumerate() {
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let channel = if N == 2 && c == 1 { 3 } else { c };
            for (pixel, decoded) in image.data().iter().zip(reference.data()) {
                assert_eq!(
                    (decoded[channel] * max as f32).round() as u16,
                    pixel[c],
                    "reference N={N} bits={bits} factor={factor} c={c}"
                );
            }
        }
        assert_eq!(plane.data().len(), image.data().len());
        for (pixel, &value) in image.data().iter().zip(plane.data()) {
            assert_eq!(
                (value * max as f32).round() as u16,
                pixel[c],
                "N={N} bits={bits} factor={factor} c={c}"
            );
        }
    }
}

#[test]
fn rgb() {
    for bits in [8, 10, 12, 16] {
        for factor in [1, 2, 4, 8] {
            check::<3>(factor, bits, false);
        }
    }
}

#[test]
fn rgba() {
    for bits in [8, 10, 12, 16] {
        for factor in [2, 4, 8] {
            check::<4>(factor, bits, false);
        }
    }
}

#[test]
fn constant_rgb() {
    for &(w, h) in &[(1, 1), (1, 32), (32, 1), (8, 8), (32, 16)] {
        let image = Image::new(w, h, [127, 19, 87]);
        let encoded = encode_jpeg_xl_with_upsampling(&image, 8).unwrap();
        let planes = JpegXlDecoder::new(&encoded)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        assert_eq!(planes.len(), 3);
        for (plane, expected) in planes.iter().zip([127., 19., 87.]) {
            assert!(plane
                .data()
                .iter()
                .all(|&value| (value * 255.).round() == expected));
        }
    }
}

#[test]
fn gray_and_gray_alpha() {
    for bits in [8, 10, 12, 16] {
        for factor in [1, 2, 4, 8] {
            check::<1>(factor, bits, true);
            check::<2>(factor, bits, true);
        }
    }
}

#[test]
fn neutral_rgb_and_rgba_keep_all_channels() {
    for bits in [8, 10, 12, 16] {
        for factor in [1, 2, 4, 8] {
            check::<3>(factor, bits, true);
            check::<4>(factor, bits, true);
        }
    }
}

#[test]
fn alpha_alone_limits_upsampling_on_singleton_axes() {
    for (w, h) in [(1, 17), (17, 1)] {
        let pixels = (0..17).map(|i| [119, (i / 2) * 25]).collect();
        let image = Image::from_data(w, h, pixels).unwrap();
        let bytes = encode_jpeg_xl_with_upsampling(&image, 8).unwrap();
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let header = parsed.frame(0).unwrap().header();
        assert_eq!(header.upsampling, 2);
        assert_eq!(header.ec_upsampling, [2]);
        let planes = JpegXlDecoder::new(&bytes).unwrap().planar_frame(0).unwrap();
        for (&value, pixel) in planes[1].data().iter().zip(image.data()) {
            assert_eq!((value * 255.).round() as u16, pixel[1]);
        }
    }
}
