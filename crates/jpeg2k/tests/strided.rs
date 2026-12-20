#![cfg(feature = "encode")]
use jpeg2k::{strided, DecodeOptions, Jpeg2kOptions};

fn options(precision: u8) -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = precision;
    opts.num_decomp_levels = 0;
    opts
}

#[test]
fn signed_words_ignore_padding_and_sign_extend() {
    macro_rules! check {
        ($word:ty, $bits:expr, $encode:ident, $decode:ident) => {{
            let mut opts = options($bits);
            opts.signed = true;
            let min = -(1i64 << ($bits - 1));
            let pixels = [min, -1, 0, -min - 1].map(|v| v as $word);
            let [a, b, c, d] = pixels;
            let padded = [a, b, 99, c, d];
            let mut bytes = Vec::new();
            strided::$encode(&padded, 2, 2, 3, &opts, &mut bytes).unwrap();
            let mut packed = Vec::new();
            jpeg2k::$encode(&pixels, 2, 2, &opts, &mut packed).unwrap();
            assert_eq!(bytes, packed);
            let mut out = [99; 5];
            assert_eq!(
                strided::$decode(&bytes, 0, 0, Default::default(), &mut out, 3).unwrap(),
                (2, 2)
            );
            assert_eq!(out, padded);
        }};
    }
    check!(u16, 12, encode, decode);
    check!(u32, 24, encode_gray32, decode_gray32);
    check!(u64, 34, encode_gray64, decode_gray64);
}

#[test]
fn color_strides_count_pixels_and_preserve_padding() {
    macro_rules! check {
        ($word:ty,$bits:expr,$enc:ident,$dec:ident,$jp2:ident,$rgba:ident) => {{
            let opts = options($bits);
            let hi: $word = (1 << ($bits - 1)) + 3;
            let pad = [<$word>::MAX; 3];
            let [a, b, c, d] = [[hi, 2, 3], [4, hi, 6], [7, 8, hi], [10, 11, 12]];
            let mut bytes = vec![];
            strided::$enc(&[a, b, pad, c, d], 2, 2, 3, &opts, &mut bytes).unwrap();
            let mut packed = vec![];
            jpeg2k::$enc(&[a, b, c, d], 2, 2, &opts, &mut packed).unwrap();
            assert_eq!(bytes, packed);
            let mut out = [pad; 8];
            assert_eq!(
                strided::$dec(&bytes, 2, 2, Default::default(), &mut out, 4).unwrap(),
                (2, 2)
            );
            assert_eq!(out, [a, b, pad, pad, c, d, pad, pad]);
            let pixels = [a, b, c, d].map(|[r, g, b]| [r, g, b, r]);
            let mut file = vec![];
            jpeg2k::$jp2(&pixels, 2, 2, &opts, &mut file).unwrap();
            let mut strided_file = vec![];
            let padded = [
                pixels[0],
                pixels[1],
                [<$word>::MAX; 4],
                pixels[2],
                pixels[3],
            ];
            strided::$jp2(&padded, 2, 2, 3, &opts, &mut strided_file).unwrap();
            assert_eq!(strided_file, file);
            let mut out = [[0; 4]; 5];
            assert_eq!(
                strided::$rgba(&file, 0, 0, Default::default(), &mut out, 3).unwrap(),
                (2, 2)
            );
            assert_eq!(out, [pixels[0], pixels[1], [0; 4], pixels[2], pixels[3]]);
        }};
    }
    check!(
        u16,
        12,
        encode_rgb,
        decode_rgb,
        encode_jp2_rgba,
        decode_rgba
    );
    check!(
        u32,
        24,
        encode_rgb32,
        decode_rgb32,
        encode_jp2_rgba32,
        decode_rgba32
    );
    check!(
        u64,
        34,
        encode_rgb64,
        decode_rgb64,
        encode_jp2_rgba64,
        decode_rgba64
    );
}

#[test]
fn reduced_odd_grid_uses_actual_extent() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = options(8);
        opts.high_throughput = ht;
        opts.num_decomp_levels = 1;
        opts.image_origin = (1, 3);
        opts.tile_origin = opts.image_origin;
        opts.multi_component_transform = true;
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        decode.reduce = 1;
        let pixels: Vec<_> = (0..53).map(|i| [i, 2 * i, 255 - i]).collect();
        let mut bytes = vec![];
        strided::encode_rgb(&pixels, 9, 5, 11, &opts, &mut bytes).unwrap();
        let expected = jpeg2k::decode_rgb(&bytes, 9, 5, decode).unwrap();
        assert_eq!(expected.len(), 8);
        let mut out = [[999; 3]; 10];
        assert_eq!(
            strided::decode_rgb(&bytes, 9, 5, decode, &mut out, 6).unwrap(),
            (4, 2)
        );
        assert_eq!(out[..4], expected[..4]);
        assert_eq!(out[4..6], [[999; 3]; 2]);
        assert_eq!(out[6..], expected[4..]);
    }
}

#[test]
fn invalid_layout_or_stream_does_not_modify_output() {
    let opts = options(8);
    let mut bytes = vec![];
    jpeg2k::encode(&[10, 20, 30, 40], 2, 2, &opts, &mut bytes).unwrap();
    for stride in [0, 1, 3, usize::MAX] {
        let mut sink = vec![];
        assert!(strided::encode(&[1; 4], 2, 2, stride, &opts, &mut sink).is_err());
        assert!(sink.is_empty());
        let mut out = [42; 4];
        assert!(strided::decode(&bytes, 2, 2, Default::default(), &mut out, stride).is_err());
        assert_eq!(out, [42; 4]);
    }
    for end in [0, bytes.len() / 2] {
        let mut out = [42; 5];
        assert!(strided::decode(&bytes[..end], 2, 2, Default::default(), &mut out, 3).is_err());
        assert_eq!(out, [42; 5]);
    }
}

#[test]
fn reduced_container_preserves_alpha_and_padding() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = options(8);
        opts.high_throughput = ht;
        opts.num_decomp_levels = 1;
        opts.image_origin = (1, 3);
        opts.tile_origin = opts.image_origin;
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        decode.reduce = 1;
        let pixels: Vec<_> = (0..53).map(|i| [i, 2 * i, 255 - i, 3 * i]).collect();
        let mut file = vec![];
        strided::encode_jp2_rgba(&pixels, 9, 5, 11, &opts, &mut file).unwrap();
        let expected = jpeg2k::decode_rgba(&file, 9, 5, decode).unwrap();
        let mut out = [[999; 4]; 10];
        assert_eq!(
            strided::decode_rgba(&file, 0, 0, decode, &mut out, 6).unwrap(),
            (4, 2)
        );
        assert_eq!(out[..4], expected[..4]);
        assert_eq!(out[4..6], [[999; 4]; 2]);
        assert_eq!(out[6..], expected[4..]);
    }
}
