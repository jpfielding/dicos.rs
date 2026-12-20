#![cfg(feature = "encode")]
use jpegli::{
    decode_into_u8, decode_sv1_into_u8, encode_planes, encode_strided, encode_strided_u8,
    Component, EncodeOptions, ScanSpec,
};

#[test]
fn padded_byte_rows_match_wide_encoding_at_every_precision() {
    for ids in [&[1u8][..], b"RGB"] {
        let row = 5 * ids.len();
        let stride = row + 3;
        for precision in 2..=8 {
            let mut opts = EncodeOptions::default();
            opts.precision = precision;
            opts.restart_interval_rows = 1;
            opts.defer_height = true;
            let mut input = vec![255; stride * 2 + row];
            for (y, line) in input.chunks_mut(stride).enumerate() {
                for (x, value) in line[..row].iter_mut().enumerate() {
                    *value = (x * 29 + y * 37) as u8 >> (8 - precision);
                }
            }
            let mut data = Vec::new();
            for bad in [row - 1, usize::MAX] {
                assert!(encode_strided_u8(&input, 5, 3, ids, bad, &opts, &mut data).is_err());
            }
            assert!(encode_strided_u8(&input[1..], 5, 3, ids, stride, &opts, &mut data).is_err());
            assert!(data.is_empty());
            encode_strided_u8(&input, 5, 3, ids, stride, &opts, &mut data).unwrap();
            let wide: Vec<_> = input.iter().copied().map(u16::from).collect();
            let mut reference = Vec::new();
            encode_strided(&wide, 5, 3, ids, stride, &opts, &mut reference).unwrap();
            assert_eq!(data, reference);

            let mut output = vec![0xaa; input.len()];
            assert!(decode_into_u8(&data, 5, 3, ids.len(), &mut output[1..], stride).is_err());
            assert!(decode_into_u8(&data, 5, 3, ids.len(), &mut output, usize::MAX).is_err());
            assert!(output.iter().all(|&sample| sample == 0xaa));
            decode_sv1_into_u8(&data, 5, 3, ids.len(), &mut output, stride).unwrap();
            for (actual, expected) in output.chunks(stride).zip(input.chunks(stride)) {
                assert_eq!(actual[..row], expected[..row]);
                assert!(actual[row..].iter().all(|&sample| sample == 0xaa));
            }
        }
    }
}

#[test]
fn wide_precision_is_rejected_even_when_samples_fit_bytes() {
    for precision in 9..=16 {
        let mut opts = EncodeOptions::default();
        opts.precision = precision;
        let mut data = Vec::new();
        assert!(encode_strided_u8(&[0, 255], 2, 1, &[1], 2, &opts, &mut data).is_err());
        assert!(data.is_empty());
        encode_strided(&[0, 255], 2, 1, &[1], 2, &opts, &mut data).unwrap();
        let mut output = [42; 2];
        assert!(decode_into_u8(&data, 2, 1, 1, &mut output, 2).is_err());
        assert!(decode_sv1_into_u8(&data, 2, 1, 1, &mut output, 2).is_err());
        let sos = data.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
        assert!(matches!(
            decode_into_u8(&data[..sos], 2, 1, 1, &mut output, 2),
            Err(jpegli::error::CodecError::InvalidParameter {
                name: "precision",
                ..
            })
        ));
        assert_eq!(output, [42; 2]);
    }
}

#[test]
fn strict_rejection_of_later_scan_leaves_sampled_output_available_for_retry() {
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.scans = (0..2)
        .map(|c| ScanSpec {
            components: vec![c],
            predictor: 1 + c as u8,
            point_transform: 0,
            restart_interval_rows: 0,
        })
        .collect();
    let planes = [
        Component {
            id: 1,
            sampling: (2, 1),
            samples: vec![1, 2, 3, 4, 5, 6],
        },
        Component {
            id: 2,
            sampling: (1, 1),
            samples: vec![10, 20, 30, 40],
        },
    ];
    let mut data = Vec::new();
    encode_planes(&planes, 3, 2, &opts, &mut data).unwrap();
    let mut output = [99; 13];
    assert!(decode_sv1_into_u8(&data, 3, 2, 2, &mut output, 7).is_err());
    assert_eq!(output, [99; 13]);
    decode_into_u8(&data, 3, 2, 2, &mut output, 7).unwrap();
    assert_eq!(output, [1, 10, 2, 10, 3, 20, 99, 4, 30, 5, 30, 6, 40]);
}
