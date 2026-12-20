#![cfg(feature = "encode")]
use jpegli::{encode, read_header};

#[test]
fn inspection_stops_at_first_scan_header() {
    let mut data = Vec::new();
    encode(&[1, 2, 3, 4, 5, 6], 3, 2, &mut data).unwrap();
    let sos = data.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    let end = sos + 2 + usize::from(u16::from_be_bytes([data[sos + 2], data[sos + 3]]));
    let header = read_header(&data[..end]).unwrap();
    assert_eq!((header.width, header.height, header.precision), (3, 2, 16));
    assert_eq!(header.component_ids, [1]);
    assert_eq!(header.sampling, [(1, 1)]);
    assert_eq!(header, read_header(&data).unwrap());
    for len in 0..end {
        assert!(read_header(&data[..len]).is_err(), "accepted {len} bytes");
    }
}

#[test]
fn deferred_height_is_reported_verbatim() {
    let mut data = Vec::new();
    encode(&[1], 1, 1, &mut data).unwrap();
    let sof = data.windows(2).position(|w| w == [0xff, 0xc3]).unwrap();
    data[sof + 5..sof + 7].fill(0);
    assert_eq!(read_header(&data).unwrap().height, 0);
}

#[test]
fn output_sizes_match_padded_rgb_buffers() {
    use jpegli::{decode_into, decode_into_u8, encode_strided_u8, EncodeOptions};
    let mut data = Vec::new();
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    encode_strided_u8(&[37; 30], 5, 2, b"RGB", 15, &opts, &mut data).unwrap();
    let mut h = read_header(&data).unwrap();
    assert_eq!(h.output_len(16), Some(31));
    assert_eq!(h.output_len_u8(16), Some(31));
    let mut wide = vec![0; h.output_len(16).unwrap()];
    let mut bytes = vec![0; h.output_len_u8(16).unwrap()];
    decode_into(&data, 5, 2, 3, &mut wide, 16).unwrap();
    decode_into_u8(&data, 5, 2, 3, &mut bytes, 16).unwrap();
    assert_eq!(bytes[15], 0);
    assert_eq!(wide[30], 37);
    for stride in [14, usize::MAX, isize::MAX as usize] {
        assert_eq!(h.output_len(stride), None);
        assert_eq!(h.output_len_u8(stride), None);
    }
    h.precision = 16;
    assert_eq!(h.output_len(15), Some(30));
    assert_eq!(h.output_len_u8(15), None);
    h.height = 0;
    assert_eq!(h.output_len(15), None);
    h.height = u16::MAX;
    h.width = u16::MAX;
    assert_eq!(h.output_len(3 * usize::from(h.width)), None);
}
