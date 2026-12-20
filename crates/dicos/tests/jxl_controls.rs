#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlDecoder, JpegXlOrientation, JpegXlPerceptual, JpegXlSpeed};

#[test]
fn all_orientations_preserve_stored_geometry_and_display_alpha() {
    let image = Image::from_data(
        17,
        11,
        (0..187u16).map(|i| [i, 255 - i, 90, i + 1]).collect(),
    )
    .unwrap();
    for code in 1..=8 {
        let writer = JpegXlPerceptual::new(90)
            .unwrap()
            .with_orientation(JpegXlOrientation::from_exif(code).unwrap())
            .with_alpha_distance(0.)
            .unwrap();
        let data = writer.encode(&image, 8).unwrap();
        let decoder = JpegXlDecoder::new(&data).unwrap();
        assert_eq!(decoder.orientation(), u32::from(code));
        assert_eq!(decoder.encoded_dimensions(), (17, 11));
        assert_eq!(
            decoder.dimensions(),
            if code < 5 { (17, 11) } else { (11, 17) }
        );
        let check = |output: Image<[f32; 4]>| {
            for y in 0..11 {
                for x in 0..17 {
                    let (u, v) = match code {
                        1 => (x, y),
                        2 => (16 - x, y),
                        3 => (16 - x, 10 - y),
                        4 => (x, 10 - y),
                        5 => (y, x),
                        6 => (10 - y, x),
                        7 => (10 - y, 16 - x),
                        _ => (y, 16 - x),
                    };
                    let alpha = output.data()[v * output.width() as usize + u][3];
                    assert_eq!((alpha * 255.).round() as usize, y * 17 + x + 1);
                }
            }
        };
        check(decoder.rgba_frame(0).unwrap());
        #[cfg(feature = "jpeg-xl-reference")]
        check(dicos::decode_jpeg_xl_rgba(&data, 0).unwrap());
    }
}

#[test]
fn speed_presets_produce_decodable_color() {
    let image = Image::from_data(
        37,
        25,
        (0..925u16)
            .map(|i| [i % 256, i * 19 % 256, i * 51 % 256])
            .collect(),
    )
    .unwrap();
    let mut streams = Vec::new();
    for speed in [
        JpegXlSpeed::UltraFast,
        JpegXlSpeed::Fastest,
        JpegXlSpeed::Fast,
        JpegXlSpeed::Medium,
        JpegXlSpeed::MediumSlow,
        JpegXlSpeed::Slow,
    ] {
        let data = JpegXlPerceptual::new(80)
            .unwrap()
            .with_speed(speed)
            .encode(&image, 8)
            .unwrap();
        let decoder = JpegXlDecoder::new(&data).unwrap();
        assert_eq!(decoder.rgba_frame(0).unwrap().data().len(), 925);
        streams.push(data);
    }
    assert_ne!(streams.first(), streams.last());
}

#[test]
fn replicated_words_keep_the_error_bound_in_source_units() {
    let image = Image::from_data(
        32,
        8,
        (0..=255u16)
            .map(|v| [v * 257, (255 - v) * 257, (v * 43 % 256) * 257, v * 257])
            .collect(),
    )
    .unwrap();
    for limit in [0, 1, 7, 128] {
        let encoded = dicos::encode_jpeg_xl_near_lossless(&image, 16, limit).unwrap();
        let decoded = JpegXlDecoder::new(&encoded).unwrap().rgba_frame(0).unwrap();
        for (src, dst) in image.data().iter().zip(decoded.data()) {
            for c in 0..4 {
                let sample = (dst[c] * 65535.).round() as u16;
                assert!(
                    sample.abs_diff(src[c]) <= if c == 3 { 0 } else { limit },
                    "limit {limit}, channel {c}: {sample} vs {}",
                    src[c]
                );
            }
        }
    }
}

#[test]
fn parallel_encoder_preserves_rendered_samples() {
    let image = Image::from_data(
        379,
        181,
        (0..379 * 181u32)
            .map(|i| {
                [
                    (i % 253) as u16,
                    (i * 7 % 251) as u16,
                    (i * 13 % 247) as u16,
                ]
            })
            .collect(),
    )
    .unwrap();
    let writer = JpegXlPerceptual::new(90).unwrap();
    let serial = writer.encode(&image, 8).unwrap();
    let parallel = writer
        .with_threads(std::num::NonZeroUsize::new(2).unwrap())
        .encode(&image, 8)
        .unwrap();
    let render = |data: &[u8]| JpegXlDecoder::new(data).unwrap().rgba_frame(0).unwrap();
    assert!(render(&serial) == render(&parallel));
}
