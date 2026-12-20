#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar, encode_jp2_planar, encode_planar, visit_jp2_metadata, ComponentPlane,
    DecodeOptions, Jp2ColorSpace,
    Jp2Metadata::{Uuid, Xml},
    Jpeg2kOptions, PlanarImage,
};

fn round_trip(ht: bool) {
    let image = PlanarImage {
        width: 3,
        height: 2,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 3,
            height: 2,
            sampling: (1, 1),
            precision: 8,
            signed: false,
            samples: vec![0, 1, 2, 129, 230, 255],
        }],
    };
    let encode = |options: &Jpeg2kOptions| {
        let mut container = Vec::new();
        let mut raw = Vec::new();
        encode_jp2_planar(&image, Jp2ColorSpace::Gray, options, &mut container).unwrap();
        encode_planar(&image, options, &mut raw).unwrap();
        (container, raw)
    };
    let mut options = Jpeg2kOptions::default();
    options.high_throughput = ht;
    options.num_decomp_levels = 0;
    options.precision = 8;
    let (plain, raw) = encode(&options);
    visit_jp2_metadata(&plain, |_| panic!("unexpected default metadata")).unwrap();

    let id = *b"0123456789abcdef";
    let binary = b"\x00\xffxml \x00uuid";
    options.jp2_metadata = vec![
        Xml(b"<first/>".to_vec()),
        Uuid(id, binary.to_vec()),
        Xml(b"<second/>".to_vec()),
        Uuid(id, b"again".to_vec()),
    ];
    let (encoded, raw_with_options) = encode(&options);
    assert_eq!(raw, raw_with_options);
    let mut found = Vec::new();
    visit_jp2_metadata(&encoded, |item| found.push(item)).unwrap();
    assert_eq!(
        found,
        [
            Xml(&b"<first/>"[..]),
            Uuid(id, binary),
            Xml(b"<second/>"),
            Uuid(id, b"again"),
        ]
    );
    let mut decode = DecodeOptions::default();
    decode.high_throughput = ht;
    assert_eq!(decode_planar(&encoded, decode).unwrap(), image);

    // Only metadata boxes should differ from the default container.
    let mut remaining = &encoded[..];
    let mut stripped = Vec::new();
    while !remaining.is_empty() {
        let len = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
        assert!(len >= 8);
        let (current, rest) = remaining.split_at(len);
        if !matches!(&current[4..8], b"xml " | b"uuid") {
            stripped.extend_from_slice(current);
        }
        remaining = rest;
    }
    assert_eq!(stripped, plain);
}

#[test]
fn jp2_preserves_order_and_pixels() {
    round_trip(false);
}

#[cfg(feature = "htj2k")]
#[test]
fn jph_preserves_order_and_pixels() {
    round_trip(true);
}
