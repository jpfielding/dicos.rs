use jpegrle::decode_segment_into;
use std::io::Cursor;

#[test]
#[cfg(feature = "encode")]
fn fragmented_segments_preserve_next_control_byte() {
    use jpegrle::encode_byte_planes;
    use std::io::Read;

    let planes = [vec![9; 256], (0..=255).collect()];
    let mut frame = Vec::new();
    encode_byte_planes(&planes, 128, 2, &mut frame).unwrap();
    let second = u32::from_le_bytes(frame[8..12].try_into().unwrap()) as usize;
    for start in 64..frame.len() {
        let mut input = frame[64..start].chain(&frame[start..]);
        let mut out = [0; 256];
        decode_segment_into(&mut input, (second - 64) as u64, 128, &mut out).unwrap();
        assert_eq!(planes[0], out);
        decode_segment_into(&mut input, (frame.len() - second) as u64, 128, &mut out).unwrap();
        assert_eq!(planes[1], out);
    }
}

#[test]
fn segment_boundaries_are_hard_limits() {
    let mut out = [0; 4];
    let mut input = Cursor::new([3, 1, 2, 3, 4]);
    assert!(decode_segment_into(&mut input, 4, 4, &mut out).is_err());
    assert_eq!(input.position(), 4);
    for bytes in [
        &[253, 1][..],
        &[255],
        &[255, 1, 255, 2, 7],
        &[255, 1, 255, 2, 0, 0],
    ] {
        assert!(decode_segment_into(bytes, bytes.len() as u64, 2, &mut out).is_err());
    }
    for width in [0, 3, 5] {
        assert!(decode_segment_into(&[][..], 0, width, &mut out).is_err());
    }
    decode_segment_into(&[128, 255, 1, 255, 2, 0][..], 6, 2, &mut out).unwrap();
    assert_eq!(out, [1, 1, 2, 2]);
}
