use jpegrle::{decode_byte_planes, encode_byte_planes};

#[test]
fn every_header_slot_and_segment_padding() {
    // Two different bytes per row produce a three-byte literal. Padding
    // belongs at the end of each segment, never between the three rows.
    let planes: Vec<_> = (0..15u8)
        .map(|v| [v, v + 1, v + 2, v + 3, v + 4, v + 5])
        .collect();
    for count in 1..=15 {
        let mut expected = vec![0; 64];
        expected[0] = count as u8;
        for i in 0..count {
            expected[4 * (i + 1)] = (64 + 10 * i) as u8;
            let v = i as u8;
            expected.extend([1, v, v + 1, 1, v + 2, v + 3, 1, v + 4, v + 5, 0]);
        }
        let mut data = Vec::new();
        encode_byte_planes(&planes[..count], 2, 3, &mut data).unwrap();
        assert_eq!(data, expected);
        assert_eq!(
            decode_byte_planes(&expected, 2, 3).unwrap(),
            planes[..count]
        );
        if count > 2 {
            assert!(jpegrle::decode(&data, 2, 3).is_err());
        }
    }
}

#[test]
fn raw_planes_match_the_typed_sample_order() {
    let pixels = [[0x0102, 0x0304, 0x0506], [0x0708, 0x090a, 0x0b0c]];
    let mut data = Vec::new();
    jpegrle::encode_rgb(&pixels, 2, 1, 16, &mut data).unwrap();
    let planes = decode_byte_planes(&data, 2, 1).unwrap();
    assert_eq!(planes, [[1, 7], [2, 8], [3, 9], [4, 10], [5, 11], [6, 12]]);
    let mut encoded = Vec::new();
    encode_byte_planes(&planes, 2, 1, &mut encoded).unwrap();
    assert_eq!(encoded, data);
}

#[test]
fn invalid_plane_shapes_fail_before_output() {
    let mut output = Vec::new();
    let plane = &[0u8; 2][..];
    for planes in [&[][..], &[plane; 16], &[plane, &[1]], &[plane, &[1, 2, 3]]] {
        assert!(encode_byte_planes(planes, 2, 1, &mut output).is_err());
        assert!(output.is_empty());
    }
    assert!(encode_byte_planes(&[plane], u32::MAX, u32::MAX, &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn raw_decode_checks_the_final_slot_and_combined_output_size() {
    let mut data = Vec::new();
    encode_byte_planes(&[[42]; 15], 1, 1, &mut data).unwrap();
    assert!(matches!(
        decode_byte_planes(&data, 1 << 13, 1 << 13),
        Err(jpegrle::error::CodecError::InvalidParameter { .. })
    ));
    data[60] = data[56];
    assert!(decode_byte_planes(&data, 1, 1).is_err());
    for count in [0, 16, 255] {
        data[0] = count;
        assert!(decode_byte_planes(&data, 1, 1).is_err());
    }
}
