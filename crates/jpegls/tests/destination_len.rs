#![cfg(feature = "encode")]
use jpegls::{
    encode_image, read_header, DecodeImageOptions, EncodeOptions, InterleaveMode::*, Region,
};

const LAST_ROW: Region = Region {
    x: 1,
    y: 1,
    width: 2,
    height: 1,
};

fn frame() -> Vec<u8> {
    let mut data = Vec::new();
    let mut options = EncodeOptions::default();
    options.precision = Some(8);
    encode_image(&(1..=18).collect::<Vec<_>>(), 3, 2, 3, &options, &mut data).unwrap();
    data
}

#[test]
fn minimum_span_is_exact_for_bytes_and_words() {
    let data = frame();
    let header = read_header(&data).unwrap();
    let decoder = DecodeImageOptions::default();
    for (region, layout, width, rows) in [
        (None, Planar, 3, 6),
        (None, Line, 9, 2),
        (None, Sample, 9, 2),
        (Some(LAST_ROW), Planar, 2, 3),
        (Some(LAST_ROW), Line, 6, 1),
        (Some(LAST_ROW), Sample, 6, 1),
    ] {
        let span = |stride| match region {
            Some(r) => header.region_destination_len(r, layout, stride),
            None => header.destination_len(layout, stride),
        };
        assert_eq!(span(None).unwrap(), width * rows);
        assert!(span(Some(width - 1)).is_err());
        if rows > 1 {
            assert!(span(Some(usize::MAX)).is_err());
        }
        for stride in [width, width + 3] {
            let len = span(Some(stride)).unwrap();
            assert_eq!(len, stride * (rows - 1) + width);
            let mut bytes = vec![255; len];
            let mut words = vec![255; len];
            assert!(decoder
                .decode_into_u8(&data, region, &mut bytes[..len - 1], stride, layout)
                .is_err());
            assert!(decoder
                .decode_into(&data, region, &mut words[..len - 1], stride, layout)
                .is_err());
            assert!(bytes.iter().all(|&v| v == 255));
            assert!(words.iter().all(|&v| v == 255));
            decoder
                .decode_into_u8(&data, region, &mut bytes, stride, layout)
                .unwrap();
            decoder
                .decode_into(&data, region, &mut words, stride, layout)
                .unwrap();
            for (i, (byte, word)) in bytes.into_iter().zip(words).enumerate() {
                assert_eq!(u16::from(byte), word);
                assert_eq!(byte == 255, i % stride >= width);
            }
        }
    }
}

#[test]
fn one_output_row_needs_no_trailing_padding() {
    let data = frame();
    let header = read_header(&data).unwrap();
    for layout in [Line, Sample] {
        assert_eq!(
            header
                .region_destination_len(LAST_ROW, layout, Some(usize::MAX))
                .unwrap(),
            6
        );
        let mut pixels = [0; 6];
        DecodeImageOptions::default()
            .decode_into_u8(&data, Some(LAST_ROW), &mut pixels, usize::MAX, layout)
            .unwrap();
        assert_eq!(pixels[5], 18);
    }
    for region in [
        Region {
            width: 0,
            ..LAST_ROW
        },
        Region {
            height: 0,
            ..LAST_ROW
        },
        Region {
            y: u32::MAX,
            ..LAST_ROW
        },
    ] {
        assert!(header.region_destination_len(region, Sample, None).is_err());
    }
}
