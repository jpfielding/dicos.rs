#![cfg(feature = "encode")]

use jpegrle::{decode_region_into, encode_byte_planes};

#[test]
fn region_spans_literal_and_replicate_packets() {
    let ramp: Vec<_> = (0..780).map(|v| v as u8).collect();
    let runs: Vec<_> = (0..780).map(|v| (v / 260) as u8).collect();
    let mut data = vec![];
    encode_byte_planes(&[&ramp, &runs], 260, 3, &mut data).unwrap();
    let mut a = [99; 15];
    let mut b = a;
    decode_region_into(&data, 260, 3, 125..131, 1..3, 9, &mut [&mut a, &mut b]).unwrap();
    assert_eq!(&a[..6], &ramp[385..391]);
    assert_eq!(&a[9..], &ramp[645..651]);
    assert_eq!(&a[6..9], &[99; 3]);
    assert_eq!(b, [1, 1, 1, 1, 1, 1, 99, 99, 99, 2, 2, 2, 2, 2, 2]);
}

#[test]
fn validates_layout_and_skipped_rows() {
    let mut data = vec![];
    encode_byte_planes(&[[7; 12]], 4, 3, &mut data).unwrap();
    let mut dst = [42; 6];
    for (x, y, stride) in [
        (0..2, 1..1, 2),
        (1..5, 0..1, 4),
        (0..2, 0..3, 1),
        (0..3, 0..3, 3),
        (0..2, 0..2, usize::MAX),
    ] {
        assert!(decode_region_into(&data, 4, 3, x, y, stride, &mut [&mut dst]).is_err());
    }
    assert_eq!(dst, [42; 6]);
    assert!(decode_region_into(&data, 4, 3, 0..1, 0..1, 1, &mut []).is_err());
    decode_region_into(&data, 4, 3, 0..4, 1..2, 4, &mut [&mut dst]).unwrap();
    assert_eq!(dst, [7, 7, 7, 7, 42, 42]);
    for index in [64, 68] {
        let mut bad = data.clone();
        bad[index] = 252;
        assert!(decode_region_into(&bad, 4, 3, 0..4, 1..2, 4, &mut [&mut dst]).is_err());
    }
}

#[test]
fn strided_input_matches_packed_segments() {
    use jpegrle::encode_byte_planes_strided;
    for width in [1, 2, 3, 127, 128, 129, 257] {
        let stride = width + 7;
        let packed: Vec<Vec<_>> = (0..15)
            .map(|c| {
                (0..width * 3)
                    .map(|i| if c % 2 == 0 { i as u8 } else { c })
                    .collect()
            })
            .collect();
        let padded: Vec<Vec<_>> = packed
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut rows = vec![99; stride * 2 + width + i];
                for (src, dst) in p.chunks(width).zip(rows.chunks_mut(stride)) {
                    dst[..width].copy_from_slice(src);
                }
                rows
            })
            .collect();
        let mut expected = vec![];
        let mut actual = vec![];
        encode_byte_planes(&packed, width as u32, 3, &mut expected).unwrap();
        encode_byte_planes_strided(&padded, width as u32, 3, stride, &mut actual).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn strided_input_fails_before_write() {
    use jpegrle::encode_byte_planes_strided;
    let mut out = vec![];
    for (w, h, stride) in [
        (0, 2, 2),
        (2, 0, 2),
        (2, 2, 1),
        (2, 2, 4),
        (2, 2, usize::MAX),
    ] {
        assert!(
            encode_byte_planes_strided(&[&[0; 6][..], &[1; 5]], w, h, stride, &mut out).is_err()
        );
        assert!(out.is_empty());
    }
}
