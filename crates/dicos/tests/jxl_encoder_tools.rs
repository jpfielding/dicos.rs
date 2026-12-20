#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlDecoder, JpegXlDecodingSpeed, JpegXlPerceptual};

fn image(transparent: bool) -> Image<[u16; 4]> {
    let pixels = (0..1024u16)
        .map(|i| {
            let alpha = if transparent && i % 32 < 16 {
                0
            } else {
                i % 255 + 1
            };
            [i * 37 % 256, i * 19 % 256, i * 51 % 256, alpha]
        })
        .collect();
    Image::from_data(32, 32, pixels).unwrap()
}

fn writer() -> JpegXlPerceptual {
    JpegXlPerceptual::new(90)
        .unwrap()
        .with_alpha_distance(0.)
        .unwrap()
}

fn check_alpha(stream: &[u8], source: &Image<[u16; 4]>) {
    let decoded = JpegXlDecoder::new(stream).unwrap().rgba_frame(0).unwrap();
    assert_eq!(decoded.data().len(), source.data().len());
    for (pixel, original) in decoded.data().iter().zip(source.data()) {
        assert_eq!((pixel[3] * 255.).round() as u16, original[3]);
    }
}

#[test]
fn invisible_fill_only_affects_fully_transparent_inputs() {
    for transparent in [false, true] {
        let source = image(transparent);
        let default = writer().encode(&source, 8).unwrap();
        let on = writer()
            .with_fill_invisible(true)
            .encode(&source, 8)
            .unwrap();
        let off = writer()
            .with_fill_invisible(false)
            .encode(&source, 8)
            .unwrap();
        assert_eq!(default, on);
        assert_eq!(on != off, transparent);
        check_alpha(&on, &source);
        check_alpha(&off, &source);
    }
}

#[test]
fn decoder_speed_presets_preserve_exact_alpha() {
    use JpegXlDecodingSpeed::*;
    let source = Image::from_data(
        128,
        128,
        (0..16384u32)
            .map(|i| [0u16, 93, 74, ((i % 128 + (i / 128).pow(2)) % 256) as u16])
            .collect(),
    )
    .unwrap();
    let writer = || writer().with_speed(dicos::JpegXlSpeed::Medium);
    let default = writer().encode(&source, 8).unwrap();
    for speed in [Slow, Fast, Fastest] {
        let stream = writer()
            .with_decoding_speed(speed)
            .encode(&source, 8)
            .unwrap();
        check_alpha(&stream, &source);
        if speed == Slow {
            assert_eq!(default, stream);
        }
        if speed == Fastest {
            assert!(default != stream);
        }
    }
}

#[test]
fn perceptual_preferences_preserve_alpha_and_defaults() {
    use dicos::{
        JpegXlQualityMetric::{Cvvdp, Ssimulacra2},
        JpegXlSpeed,
    };
    let source = Image::from_data(
        96,
        96,
        (0..9216u16)
            .map(|i| {
                let x = i % 96;
                let y = i / 96;
                [x * 2, y * 2, (x * y) % 256, 255 - x]
            })
            .collect(),
    )
    .unwrap();
    let encode = |writer: JpegXlPerceptual| writer.encode(&source, 8).unwrap();
    let configured = || writer().with_speed(JpegXlSpeed::Slow);
    let default = encode(configured());
    assert!(
        default
            == encode(
                configured()
                    .with_quality_metric(Ssimulacra2)
                    .with_learned_rate(true)
            )
    );
    let cvvdp = encode(configured().with_quality_metric(Cvvdp));
    let fixed = encode(configured().with_learned_rate(false));
    for stream in [&default, &cvvdp, &fixed] {
        check_alpha(stream, &source);
    }
    assert!(cvvdp != default);
    assert!(fixed != default);
}
