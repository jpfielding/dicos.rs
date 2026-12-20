#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    encode_jpeg_xl_planar, GrayImage, JpegXlAlphaMode::*, JpegXlExtraChannelType::*,
    JpegXlProgressiveDecoder,
};

fn check(mut decoder: JpegXlProgressiveDecoder, bytes: &[u8], expected: &[[f32; 4]]) {
    let mut used = 0;
    for end in 1..=bytes.len() {
        used += decoder.feed(&bytes[used..end]).unwrap();
        decoder.flush().unwrap();
    }
    decoder.finish().unwrap();
    let pixels = decoder.image().unwrap().data();
    assert_eq!(pixels.len(), expected.len());
    for (pixel, target) in pixels.iter().zip(expected) {
        for (v, w) in pixel.iter().zip(target) {
            assert!((v - w).abs() < 1e-6, "{pixel:?} vs {target:?}");
        }
    }
}

#[test]
fn fragmented_alpha_converts_in_both_directions() {
    for alpha_associated in [true, false] {
        let data = encode_jpeg_xl_planar(
            &[
                GrayImage::new(2, 1, 64u16),
                GrayImage::from_data(2, 1, vec![128, 255]).unwrap(),
            ],
            8,
            &[Alpha { alpha_associated }],
        )
        .unwrap();
        let base = 64. / 255.;
        let a = 128. / 255.;
        for mode in [Straight, Premultiplied, AsEncoded] {
            let v = match (mode, alpha_associated) {
                (Straight, true) => 0.5,
                (Premultiplied, false) => base * a,
                _ => base,
            };
            check(
                JpegXlProgressiveDecoder::with_output(mode, false),
                &data,
                &[[v, v, v, a], [base, base, base, 1.]],
            );
        }
    }
}

#[test]
fn fragmented_spot_respects_solidity_and_coverage() {
    let p = |v| GrayImage::new(2, 1, v);
    let data = encode_jpeg_xl_planar(
        &[
            p(0u16),
            p(255),
            p(0),
            GrayImage::from_data(2, 1, vec![0, 255]).unwrap(),
        ],
        8,
        &[SpotColour {
            red: 1.,
            green: 0.,
            blue: 0.,
            solidity: 0.5,
        }],
    )
    .unwrap();
    let mut separate = JpegXlProgressiveDecoder::with_extra_channels();
    separate.feed(&data).unwrap();
    separate.finish().unwrap();
    assert_eq!(separate.extra_channels()[0].data(), &[0., 1.]);
    let green = [0., 1., 0., 1.];
    assert_eq!(separate.image().unwrap().data(), &[green, green]);
    let mixed = [0.5, 0.5, 0., 1.];
    check(JpegXlProgressiveDecoder::new(), &data, &[green, mixed]);
    check(
        JpegXlProgressiveDecoder::with_output(AsEncoded, true),
        &data,
        &[green, mixed],
    );
    check(
        JpegXlProgressiveDecoder::with_output(AsEncoded, false),
        &data,
        &[green, green],
    );
}
