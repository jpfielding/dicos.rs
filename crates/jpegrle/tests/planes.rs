#![cfg(feature = "encode")]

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

#[test]
fn strict_requires_each_segment_to_be_even() {
    let planes = [[1, 2], [3, 4]];
    let mut frame = Vec::new();
    encode_byte_planes(&planes, 2, 1, &mut frame).unwrap();
    assert_eq!(
        jpegrle::decode_byte_planes_strict(&frame, 2, 1).unwrap(),
        planes
    );
    frame[67] = 1;
    assert!(jpegrle::decode_byte_planes_strict(&frame, 2, 1).is_err());
    // Remove both pads, leaving an even frame with an odd second offset.
    frame.pop();
    frame.remove(67);
    frame[8] = 67;
    assert_eq!(decode_byte_planes(&frame, 2, 1).unwrap(), planes);
    assert_eq!(jpegrle::decode(&frame, 2, 1).unwrap().0, [0x0103, 0x0204]);
    assert!(jpegrle::decode_byte_planes_strict(&frame, 2, 1).is_err());
}

#[test]
fn empty_dimensions_round_trip_only_in_compatibility_mode() {
    for (w, h) in [(0, 0), (0, 3), (3, 0)] {
        let mut frame = Vec::new();
        for bits in [8, 16] {
            frame.clear();
            jpegrle::encode_rgb(&[], w, h, bits, &mut frame).unwrap();
            assert!(jpegrle::decode_rgb(&frame, w, h, bits).unwrap().is_empty());
            assert!(jpegrle::decode_byte_planes_strict(&frame, w, h).is_err());
        }
        frame.clear();
        jpegrle::encode_rgb32(&[], w, h, &mut frame).unwrap();
        assert!(jpegrle::decode_rgb32(&frame, w, h).unwrap().is_empty());
        assert_eq!(
            decode_byte_planes(&frame, w, h).unwrap(),
            vec![Vec::<u8>::new(); 12]
        );
        frame.extend([0, 1]);
        assert!(decode_byte_planes(&frame, w, h).is_err());
    }
}

#[test]
fn tight_and_typed_writers_emit_one_row_at_a_time() {
    #[derive(Default)]
    struct Rows(Vec<u8>);
    impl std::io::Write for Rows {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert!(bytes.len() <= 6);
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let pixels = [[0x01020304, 0x05060708, 0x090a0b0cu32]; 5 * 101];
    let planes: Vec<_> = (1..=12u8).map(|b| vec![b; pixels.len()]).collect();
    let mut expected = vec![0; 64];
    expected[0] = 12;
    for i in 0..12 {
        let start = 4 + 4 * i;
        let offset = expected.len() as u32;
        expected[start..start + 4].copy_from_slice(&offset.to_le_bytes());
        expected.extend([252, i as u8 + 1].repeat(101));
    }
    let mut rows = Rows::default();
    jpegrle::encode_rgb32(&pixels, 5, 101, &mut rows).unwrap();
    assert_eq!(rows.0, expected);
    rows.0.clear();
    jpegrle::encode_byte_planes(&planes, 5, 101, &mut rows).unwrap();
    assert_eq!(rows.0, expected);
}
