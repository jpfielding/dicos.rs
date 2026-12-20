#![cfg(feature = "encode")]
use jpeg2k::{DecodeOptions, Jpeg2kOptions};
use std::num::NonZeroUsize;

fn check<T: PartialEq + std::fmt::Debug>(
    pixels: &[T],
    precision: u8,
    signed: bool,
    encode: impl Fn(&[T], &Jpeg2kOptions, &mut Vec<u8>),
    decode: impl Fn(&[u8], DecodeOptions) -> Vec<T>,
) {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.precision = precision;
        opts.signed = signed;
        opts.multi_component_transform = !signed;
        opts.high_throughput = ht;
        opts.tile_width = 13;
        opts.tile_height = 11;
        opts.num_decomp_levels = 2;
        opts.image_origin = (3, 1);
        let mut serial = Vec::new();
        encode(pixels, &opts, &mut serial);
        let mut read = DecodeOptions::default();
        read.high_throughput = ht;
        let expected = decode(&serial, read);
        assert_eq!(expected, pixels);

        opts.threads = NonZeroUsize::new(3);
        let mut threaded = Vec::new();
        encode(pixels, &opts, &mut threaded);
        assert_eq!(serial, threaded);
        read.threads = NonZeroUsize::new(4);
        assert_eq!(decode(&threaded, read), expected);
    }
}

#[test]
fn signed_gray_thread_parity() {
    let samples = |bits| (0..31 * 25i64).map(move |i| (i * 193 % 511 - 255) << (bits - 9));
    check(
        &samples(16).map(|s| s as u16).collect::<Vec<_>>(),
        16,
        true,
        |p, o, w| jpeg2k::encode(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_with_options(b, 31, 25, o).unwrap().0,
    );
    check(
        &samples(32).map(|s| s as u32).collect::<Vec<_>>(),
        32,
        true,
        |p, o, w| jpeg2k::encode_gray32(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_gray32(b, 31, 25, o).unwrap().0,
    );
    check(
        &samples(36).map(|s| s as u64).collect::<Vec<_>>(),
        36,
        true,
        |p, o, w| jpeg2k::encode_gray64(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_gray64(b, 31, 25, o).unwrap().0,
    );
}

#[test]
fn transformed_rgb_thread_parity() {
    let samples = |bits| {
        (0..31 * 25u64).map(move |i| [i, 1023 - i, i * 173 % 1024].map(|v| v << (bits - 10)))
    };
    check(
        &samples(16).map(|p| p.map(|v| v as u16)).collect::<Vec<_>>(),
        16,
        false,
        |p, o, w| jpeg2k::encode_rgb(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_rgb(b, 31, 25, o).unwrap(),
    );
    check(
        &samples(32).map(|p| p.map(|v| v as u32)).collect::<Vec<_>>(),
        32,
        false,
        |p, o, w| jpeg2k::encode_rgb32(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_rgb32(b, 31, 25, o).unwrap(),
    );
    check(
        &samples(34).collect::<Vec<_>>(),
        34,
        false,
        |p, o, w| jpeg2k::encode_rgb64(p, 31, 25, o, w).unwrap(),
        |b, o| jpeg2k::decode_rgb64(b, 31, 25, o).unwrap(),
    );
}
