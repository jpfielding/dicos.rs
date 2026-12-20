#![cfg(feature = "encode")]

use jpegrle::*;

#[test]
fn padding_and_trailing_samples_are_ignored() {
    for bits in [1, 8, 16] {
        let max = u16::MAX >> (16 - bits);
        let gray = [0, max, u16::MAX, max, 0, u16::MAX];
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        encode_gray(&[0, max, max, 0], 2, 2, bits, &mut expected).unwrap();
        encode_gray_strided(&gray, 2, 2, bits, 3, &mut actual).unwrap();
        assert_eq!(actual, expected);
        if bits != 1 {
            let rgb = gray.map(|v| [v, v / 3, v / 7]);
            expected.clear();
            actual.clear();
            encode_rgb(&[rgb[0], rgb[1], rgb[3], rgb[4]], 2, 2, bits, &mut expected).unwrap();
            encode_rgb_strided(&rgb[..5], 2, 2, bits, 3, &mut actual).unwrap();
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn wide_samples_preserve_all_bytes() {
    let gray = [0x1234_5678, 7, 0xdead_beef, 0, u32::MAX];
    let rgb = gray.map(|v| [v, v.rotate_left(7), !v]);
    let mut buf = Vec::new();
    encode_gray32_strided(&gray, 2, 2, 3, &mut buf).unwrap();
    assert_eq!(
        decode_gray32(&buf, 2, 2).unwrap(),
        [gray[0], gray[1], gray[3], gray[4]]
    );
    buf.clear();
    encode_rgb32_strided(&rgb, 2, 2, 3, &mut buf).unwrap();
    assert_eq!(
        decode_rgb32(&buf, 2, 2).unwrap(),
        [rgb[0], rgb[1], rgb[3], rgb[4]]
    );
}

#[test]
fn invalid_layout_or_sample_fails_before_output() {
    let mut out = Vec::new();
    for (w, h, stride) in [
        (0, 1, 1),
        (1, 0, 1),
        (2, 2, 1),
        (2, 2, 3),
        (2, 2, usize::MAX),
    ] {
        assert!(encode_gray32_strided(&[0; 4], w, h, stride, &mut out).is_err());
    }
    assert!(encode_gray_strided(&[0, 0, 2], 1, 2, 1, 2, &mut out).is_err());
    assert!(encode_rgb_strided(&[[0, 0, 256]], 1, 1, 8, 1, &mut out).is_err());
    assert!(encode_rgb_strided(&[[0; 3]], 1, 1, 1, 1, &mut out).is_err());
    assert!(encode_gray_strided(&[1], 1, 1, 32, 1, &mut out).is_err());
    assert!(out.is_empty());
}
