#![cfg(feature = "encode")]

use jpegrle::{encode_gray, encode_gray32, encode_rgb, encode_rgb32, SegmentOrder::*};

#[test]
fn gray_precisions_and_padding() {
    for bits in [1, 8, 16] {
        let values = [0, 1, 1, 0, 1, 0, 1, 0, 0].map(|v| v * (u16::MAX >> (16 - bits)));
        let mut frame = vec![];
        encode_gray(&values, 3, 3, bits, &mut frame).unwrap();
        let mut out = [117; 5];
        MsbFirst
            .decode_gray_region_into(&frame, (3, 3), 1..3, 1..3, bits, 3, &mut out)
            .unwrap();
        assert_eq!(out, [values[4], values[5], 117, values[7], values[8]]);
    }
    let mut frame = vec![];
    encode_gray32(&[0x12345678; 9], 3, 3, &mut frame).unwrap();
    let mut out = [77; 5];
    LsbFirst
        .decode_gray32_region_into(&frame, (3, 3), 0..2, 1..3, 3, &mut out)
        .unwrap();
    assert_eq!(out, [0x78563412, 0x78563412, 77, 0x78563412, 0x78563412]);
}

#[test]
fn channel_order_and_reversed_bytes() {
    let pixels = (0..24u32)
        .map(|v| [v, v * 47191, 0xabcdef01])
        .collect::<Vec<_>>();
    let mut data = vec![];
    encode_rgb32(&pixels, 6, 4, &mut data).unwrap();
    for order in [MsbFirst, LsbFirst] {
        let mut out = [[99; 3]; 9];
        order
            .decode_rgb32_region_into(&data, (6, 4), 1..5, 1..3, 5, &mut out)
            .unwrap();
        for (i, pixel) in out.iter().enumerate() {
            let expected = pixels[7 + i + i / 5];
            assert_eq!(
                *pixel,
                if i == 4 {
                    [99; 3]
                } else if order == LsbFirst {
                    expected.map(u32::swap_bytes)
                } else {
                    expected
                }
            );
        }
    }
    for bits in [8, 16] {
        data.clear();
        let px = [0x1234u16, 0xabcd, 0x1357].map(|v| v >> (16 - bits));
        encode_rgb(&[px; 24], 6, 4, bits, &mut data).unwrap();
        let mut out = [[0; 3]; 3];
        LsbFirst
            .decode_rgb_region_into(&data, (6, 4), 1..4, 0..1, bits, 3, &mut out)
            .unwrap();
        assert_eq!(
            out,
            [if bits == 16 {
                px.map(u16::swap_bytes)
            } else {
                px
            }; 3]
        );
    }
}

#[test]
fn validate_whole_frame_and_layout() {
    let mut frame = vec![];
    encode_gray(&[2, 0, 0, 1], 2, 2, 8, &mut frame).unwrap();
    let mut out = [42; 2];
    assert!(MsbFirst
        .decode_gray_region_into(&frame, (2, 2), 1..2, 0..2, 1, 1, &mut out)
        .is_err());
    for stride in [0, 2, usize::MAX] {
        assert!(MsbFirst
            .decode_gray_region_into(&frame, (2, 2), 1..2, 0..2, 8, stride, &mut out)
            .is_err());
    }
    assert!(MsbFirst
        .decode_gray_region_into(&frame, (2, 2), 1..2, 0..2, 16, 1, &mut out)
        .is_err());
}
