//! Mutation / robustness tests.
//!
//! Property under test: no matter how the encoded stream is corrupted, the
//! decoder must **never panic** and must **never return a wrong-sized `Ok`**.
//! Every decode of a mutated stream is therefore either an `Err` (a well-typed
//! rejection) or an `Ok` holding exactly `W * H` samples with matching
//! dimensions. A panic fails the test naturally (no `catch_unwind`).
//!
//! DICOM RLE has no trailing end-of-stream marker, so the "chop the trailing
//! marker" case (c) does not apply and is intentionally omitted.

use jpegrle::error::CodecError;
use jpegrle::{decode, encode};

const W: u32 = 16;
const H: u32 = 16;

fn sample_image() -> Vec<u16> {
    (0..H)
        .flat_map(|y| (0..W).map(move |x| ((x * 7 + y * 13) & 0xFF) as u16))
        .collect()
}

fn base_stream() -> Vec<u8> {
    let mut buf = Vec::new();
    encode(&sample_image(), W, H, &mut buf).expect("encode base image");
    buf
}

fn assert_wellformed(res: Result<(Vec<u16>, u32, u32), CodecError>) {
    if let Ok((px, dw, dh)) = res {
        assert_eq!((dw, dh), (W, H), "Ok returned wrong dimensions");
        assert_eq!(px.len(), (W * H) as usize, "Ok returned wrong sample count");
    }
}

/// (a) Every truncation prefix decodes to `Err` or a correctly-sized `Ok`.
#[test]
fn truncation_prefixes_never_panic() {
    let base = base_stream();
    for len in 0..base.len() {
        assert_wellformed(decode(&base[..len], W, H));
    }
}

/// (b) Every single-bit flip in the first 64 and last 16 bytes is safe.
#[test]
fn bit_flips_never_panic() {
    let base = base_stream();
    let len = base.len();

    let head = 64.min(len);
    for byte in 0..head {
        for bit in 0..8u8 {
            let mut m = base.clone();
            m[byte] ^= 1 << bit;
            assert_wellformed(decode(&m, W, H));
        }
    }

    let tail_start = len.saturating_sub(16);
    for byte in tail_start..len {
        for bit in 0..8u8 {
            let mut m = base.clone();
            m[byte] ^= 1 << bit;
            assert_wellformed(decode(&m, W, H));
        }
    }
}

#[test]
fn invalid_header_runs_and_padding() {
    let mut data = Vec::new();
    jpegrle::encode_gray(&[1, 0, 1, 0], 2, 2, 1, &mut data).unwrap();
    assert_eq!(jpegrle::decode_gray(&data, 2, 2, 1).unwrap(), [1, 0, 1, 0]);
    assert!(jpegrle::decode_gray(&data, 2, 2, 16).is_err());
    for i in [4, 8, 63] {
        let mut bad = data.clone();
        bad[i] ^= 1;
        assert!(decode(&bad, 2, 2).is_err());
    }
    data.truncate(64);
    for body in [
        &[0xfd, 1][..],
        &[3, 1, 0, 1, 0, 0],
        &[0xff, 1, 0xff, 1, 0, 0],
        &[0xff, 1, 0xff, 1, 0],
    ] {
        data.truncate(64);
        data.extend_from_slice(body);
        assert!(decode(&data, 2, 2).is_err());
    }
    data.truncate(64);
    data.extend_from_slice(&[0xff, 2, 0xff, 0]);
    assert!(jpegrle::decode_gray(&data, 2, 2, 1).is_err());
    assert_eq!(jpegrle::decode_gray(&data, 2, 2, 8).unwrap(), [2, 2, 0, 0]);
}
