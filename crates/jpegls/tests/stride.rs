#![cfg(feature = "encode")]
use jpegls::{decode_into, encode_sampled_image, InterleaveMode::*};

fn frame() -> Vec<u8> {
    let mut data = vec![];
    encode_sampled_image(
        &[1, 2, 3, 4, 5, 6, 7, 8],
        3,
        2,
        &[(2, 2), (1, 1)],
        &Default::default(),
        &mut data,
    )
    .unwrap();
    data
}

#[test]
fn odd_subsampling_and_padding() {
    for (layout, stride, expected) in [
        (
            Planar,
            4,
            vec![1, 2, 3, 99, 4, 5, 6, 99, 7, 7, 8, 99, 7, 7, 8],
        ),
        (Line, 7, vec![1, 2, 3, 7, 7, 8, 99, 4, 5, 6, 7, 7, 8]),
        (Sample, 7, vec![1, 7, 2, 7, 3, 8, 99, 4, 7, 5, 7, 6, 8]),
    ] {
        let mut dest = vec![99; expected.len()];
        decode_into(&frame(), &mut dest, stride, layout).unwrap();
        assert_eq!(dest, expected);
        dest.pop();
        dest.fill(99);
        assert!(decode_into(&frame(), &mut dest, stride, layout).is_err());
        assert!(dest.iter().all(|v| *v == 99));
    }
}

#[test]
fn invalid_stride_or_stream_preserves_output() {
    let mut dest = [99; 30];
    let mut data = frame();
    for stride in [0, 5, usize::MAX] {
        assert!(decode_into(&data, &mut dest, stride, Sample).is_err());
    }
    data.pop();
    assert!(decode_into(&data, &mut dest, 6, Sample).is_err());
    assert_eq!(dest, [99; 30]);
}

#[test]
fn strided_inputs_match_packed_bytes() {
    use jpegls::{encode_from, encode_image, EncodeOptions};
    let packed = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let pad = u16::MAX;
    for interleave_mode in [Planar, Line, Sample] {
        let mut opts = EncodeOptions::default();
        opts.interleave_mode = interleave_mode;
        let mut expected = vec![];
        encode_image(&packed, 3, 2, 2, &opts, &mut expected).unwrap();
        for (layout, stride, data) in [
            (Planar, 3, packed.to_vec()),
            (
                Planar,
                4,
                vec![1, 2, 3, pad, 4, 5, 6, pad, 7, 8, 9, pad, 10, 11, 12],
            ),
            (Line, 7, vec![1, 2, 3, 7, 8, 9, pad, 4, 5, 6, 10, 11, 12]),
            (Sample, 7, vec![1, 7, 2, 8, 3, 9, pad, 4, 10, 5, 11, 6, 12]),
        ] {
            let mut result = vec![];
            assert!(encode_from(
                &data[..data.len() - 1],
                3,
                2,
                2,
                stride,
                layout,
                &opts,
                &mut result
            )
            .is_err());
            assert!(encode_from(&data, 3, 2, 2, usize::MAX, layout, &opts, &mut result).is_err());
            assert!(encode_from(&data, 3, 2, 2, 1, layout, &opts, &mut result).is_err());
            assert!(result.is_empty());
            encode_from(&data, 3, 2, 2, stride, layout, &opts, &mut result).unwrap();
            assert_eq!(result, expected);
        }
    }
}

#[test]
fn header_predicts_expanded_destination_span() {
    let bytes = frame();
    let header = jpegls::read_header(&bytes).unwrap();
    for (layout, stride, len) in [(Planar, 4, 15), (Sample, 7, 13), (Line, 7, 13)] {
        assert_eq!(header.destination_len(layout, None).unwrap(), 12);
        let needed = header.destination_len(layout, Some(stride)).unwrap();
        assert_eq!(needed, len);
        let mut pixels = vec![0; needed];
        decode_into(&bytes, &mut pixels, stride, layout).unwrap();
        assert!(header.destination_len(layout, Some(stride - 2)).is_err());
        assert!(header.destination_len(layout, Some(usize::MAX)).is_err());
    }
}

#[test]
fn cropped_destination_uses_region_rows_and_frame_components() {
    let bytes = frame();
    let header = jpegls::read_header(&bytes).unwrap();
    let region = jpegls::Region {
        x: 1,
        y: 0,
        width: 2,
        height: 2,
    };
    for (layout, stride, needed) in [(Planar, 3, 11), (Line, 5, 9), (Sample, 5, 9)] {
        assert_eq!(
            header.region_destination_len(region, layout, None).unwrap(),
            8
        );
        assert_eq!(
            header
                .region_destination_len(region, layout, Some(stride))
                .unwrap(),
            needed
        );
        let mut out = vec![0; needed];
        jpegls::decode_region_into(&bytes, region, &mut out, stride, layout).unwrap();
        assert!(header
            .region_destination_len(region, layout, Some(usize::MAX))
            .is_err());
    }
    for x in [2, u32::MAX] {
        assert!(header
            .region_destination_len(jpegls::Region { x, ..region }, Planar, None)
            .is_err());
    }
}
