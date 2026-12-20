#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jpx, encode_planar64, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, PlanarImage,
};

fn stream(channels: &[(u8, bool, &[u64])]) -> Vec<u8> {
    let width = channels[0].2.len() as u32;
    let image = PlanarImage {
        origin: (0, 0),
        width,
        height: 1,
        components: channels
            .iter()
            .map(|&(precision, signed, values)| ComponentPlane {
                width,
                height: 1,
                signed,
                precision,
                sampling: (1, 1),
                samples: values.to_vec(),
            })
            .collect(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let mut out = vec![];
    encode_planar64(&image, &opts, &mut out).unwrap();
    out
}

fn body(bytes: &[u8], name: &[u8; 4]) -> usize {
    bytes.windows(4).position(|v| v == name).unwrap() + 4
}

fn encode(data: &[u8], width: u32, fraction: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut layer = JpxLayer::new(data);
    layer.binary_fraction_bits = Some(fraction);
    encode_jpx(&[layer], width, 1, None, &mut out).unwrap();
    out
}

#[test]
fn bfloat16_preserves_special_values_and_negative_zero() {
    let words = [
        0, 0x8000, 0x3fc0, 0xc000, 1, 0x807f, 0x0080, 0x7f7f, 0x7f80, 0xff80, 0x7fc1,
    ];
    let data = stream(&[(16, false, &words)]);
    let bytes = encode(&data, words.len() as u32, &[7]);
    let file = JpxFile::parse(&bytes).unwrap();
    let image = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    let pixels = file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    for ((sample, pixel), word) in image.components[0].samples.iter().zip(pixels).zip(words) {
        let expected = f32::from_bits((word as u32) << 16);
        if expected.is_nan() {
            assert!(sample.is_nan() && pixel[0].is_nan());
        } else {
            assert_eq!(sample.to_bits(), expected.to_bits());
            assert_eq!(pixel[0].to_bits(), expected.to_bits());
        }
        assert_eq!(pixel[3], 1.);
    }
}

#[test]
fn mixed_binary_widths_render_and_signal_float() {
    // 1.5, -2, 0.75, 0.5 in bfloat16, binary16, E4M3 and binary32.
    let data = stream(&[
        (16, false, &[0x3fc0]),
        (16, false, &[0xc000]),
        (8, false, &[0x34]),
        (32, false, &[0x3f000000]),
    ]);
    let bytes = encode(&data, 1, &[7, 10, 3, 23]);
    let at = body(&bytes, b"pxfm");
    assert_eq!(
        &bytes[at..at + 18],
        &[0, 4, 0, 0, 64, 7, 0, 1, 64, 10, 0, 2, 64, 3, 0, 3, 64, 23]
    );
    let start = body(&bytes, b"rreq");
    let width = usize::from(bytes[start]);
    let at = start + 1 + 2 * width;
    let count = u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    assert!(bytes[at + 2..]
        .chunks_exact(2 + width)
        .take(count.into())
        .any(|v| v[..2] == 81u16.to_be_bytes()));
    let file = JpxFile::parse(&bytes).unwrap();
    let expected = [[1.5, -2., 0.75, 0.5]];
    assert_eq!(
        file.decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .unwrap(),
        expected
    );
    let mut pass = file
        .animation_f32(bytes.len(), 1, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(pass.next().unwrap().unwrap().pixels, expected);
}

#[test]
fn wide_binary_rounds_once_at_f32_precision() {
    // E2M35 has bias 1. Halfway cases round to an even significand.
    let one = 1u64 << 35;
    let data = stream(&[(
        38,
        false,
        &[1, one, one + 2048, one + 2049, one + 6144, (1 << 37) | one],
    )]);
    let bytes = encode(&data, 6, &[35]);
    let file = JpxFile::parse(&bytes).unwrap();
    let expected = [
        1. / (one as f32),
        1.,
        1.,
        1. + f32::EPSILON,
        1. + 2. * f32::EPSILON,
        -1.,
    ];
    let pixels = file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(pixels.iter().map(|p| p[0]).collect::<Vec<_>>(), expected);
}

#[test]
fn extreme_exponents_saturate_without_shift_overflow() {
    let bias = (1u64 << 35) - 1;
    let data = stream(&[(
        38,
        false,
        &[
            2,
            bias << 1,
            (bias << 1) | 1,
            (bias * 2) << 1,
            (1 << 37) | 2,
        ],
    )]);
    let bytes = encode(&data, 5, &[1]);
    let file = JpxFile::parse(&bytes).unwrap();
    let p = file
        .decode_layer_float32(0, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(p.components[0].samples, [0., 1., 1.5, f32::INFINITY, -0.]);
    assert!(p.components[0].samples[4].is_sign_negative());
}

#[test]
fn reject_invalid_formats() {
    let data = stream(&[(16, false, &[0])]);
    let mut layer = JpxLayer::new(&data);
    let mut out = vec![];
    for bad in [&[][..], &[1, 2], &[0], &[14], &[255]] {
        layer.binary_fraction_bits = Some(bad);
        assert!(encode_jpx(&[layer], 1, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }
    let mut bytes = encode(&data, 1, &[7]);
    let at = body(&bytes, b"pxfm") + 4;
    for code in [0x4000u16, 0x400e, 0x4fff] {
        bytes[at..at + 2].copy_from_slice(&code.to_be_bytes());
        let file = JpxFile::parse(&bytes).unwrap();
        assert!(file
            .decode_layer_float32(0, bytes.len(), Default::default())
            .is_err());
        assert!(file
            .decode_layer_rgba_f32(0, bytes.len(), Default::default())
            .is_err());
    }
}

#[test]
fn reject_wide_alpha_before_rounding() {
    let data = stream(&[(16, false, &[0x3c00]), (38, false, &[(1 << 35) + 1])]);
    let bytes = encode(&data, 1, &[10, 35]);
    let file = JpxFile::parse(&bytes).unwrap();
    assert!(file
        .decode_layer_rgba_f32(0, bytes.len(), Default::default())
        .is_err());
}
