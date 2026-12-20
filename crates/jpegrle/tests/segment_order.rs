#![cfg(feature = "encode")]

use jpegrle::{decode_gray, encode_byte_planes, SegmentOrder};

fn frame(bytes: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    encode_byte_planes(
        &bytes.iter().map(|&b| [b]).collect::<Vec<_>>(),
        1,
        1,
        &mut data,
    )
    .unwrap();
    data
}

#[test]
fn reverse_is_opt_in_and_per_channel() {
    let order = SegmentOrder::LsbFirst;
    let gray = frame(&[1, 2]);
    assert_eq!(decode_gray(&gray, 1, 1, 16).unwrap(), [0x0102]);
    assert_eq!(order.decode_gray(&gray, 1, 1, 16).unwrap(), [0x0201]);
    let rgb = frame(&[1, 2, 3, 4, 5, 6]);
    assert_eq!(
        order.decode_rgb(&rgb, 1, 1, 16).unwrap(),
        [[0x0201, 0x0403, 0x0605]]
    );
    assert_eq!(
        order.decode_rgb(&frame(&[1, 2, 3]), 1, 1, 8).unwrap(),
        [[1, 2, 3]]
    );
    assert_eq!(
        order.decode_gray32(&frame(&[1, 2, 3, 4]), 1, 1).unwrap(),
        [0x04030201]
    );
    let rgb32 = frame(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    assert_eq!(
        order.decode_rgb32(&rgb32, 1, 1).unwrap(),
        [[0x04030201, 0x08070605, 0x0c0b0a09]]
    );
}
