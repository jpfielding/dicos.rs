use jpegrle::{decode_byte_planes_strict, decode_gray};

#[test]
fn literal_and_repeated_planes() {
    let mut frame = vec![0; 64];
    frame[0] = 2;
    frame[4] = 64;
    frame[8] = 66;
    frame.extend_from_slice(&[0xfe, 0x12]); // three copies of the high byte
    frame.extend_from_slice(&[2, 1, 2, 3]); // three literal low bytes

    assert_eq!(
        decode_byte_planes_strict(&frame, 3, 1).unwrap(),
        [vec![0x12; 3], vec![1, 2, 3]]
    );
    assert_eq!(
        decode_gray(&frame, 3, 1, 16).unwrap(),
        [0x1201, 0x1202, 0x1203]
    );
    assert!(decode_gray(&frame, 1, 3, 16).is_err());
}
