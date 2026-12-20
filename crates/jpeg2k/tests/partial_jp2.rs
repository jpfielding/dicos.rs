#![cfg(feature = "encode")]
use jpeg2k::{
    decode_partial_planar64, decode_planar64, encode_jp2_planar, packet_index, ComponentPlane,
    DecodeOptions, Jp2ColorSpace, Jpeg2kOptions, PlanarImage,
};

fn gray() -> (Vec<u8>, usize) {
    let image = PlanarImage {
        width: 32,
        height: 32,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 32,
            height: 32,
            sampling: (1, 1),
            precision: 8,
            signed: false,
            samples: (0..1024u16).map(|i| (i * 53) % 256).collect(),
        }],
    };
    let mut opts = Jpeg2kOptions::default();
    opts.preview_layers = vec![3];
    opts.num_decomp_levels = 2;
    let mut bytes = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Gray, &opts, &mut bytes).unwrap();
    let start = bytes.windows(4).position(|w| w == b"jp2c").unwrap() - 4;
    (bytes, start)
}

#[test]
fn partial_gray_with_all_box_length_forms() {
    let (normal, start) = gray();
    let mut extended = normal.clone();
    extended[start..start + 4].copy_from_slice(&1u32.to_be_bytes());
    let length = (normal.len() - start + 8) as u64;
    extended.splice(start + 8..start + 8, length.to_be_bytes());
    let mut open = normal.clone();
    open[start..start + 4].fill(0);
    let opts = DecodeOptions::default();
    for prefix in 0..=16 {
        assert!(decode_partial_planar64(&extended[..start + prefix], opts).is_err());
    }
    let expected = decode_planar64(&normal, opts).unwrap();
    let mut preview = opts;
    preview.max_layers = std::num::NonZeroU16::new(1);
    let first = decode_planar64(&normal, preview).unwrap();
    assert_ne!(first, expected);
    for bytes in [normal, extended, open] {
        for cut in 0..=2 {
            let prefix = &bytes[..bytes.len() - cut];
            assert_eq!(decode_partial_planar64(prefix, opts).unwrap(), expected);
            if cut > 0 {
                assert!(decode_planar64(prefix, opts).is_err());
            }
        }
        let end = packet_index(&bytes, opts)
            .unwrap()
            .iter()
            .filter(|packet| packet.layer == 0)
            .map(|packet| packet.range.end)
            .max()
            .unwrap();
        assert_eq!(
            decode_partial_planar64(&bytes[..end], preview).unwrap(),
            first
        );
        assert!(decode_partial_planar64(&bytes[..end - 1], preview).is_err());
        assert!(decode_partial_planar64(&bytes[..end], opts).is_err());
    }
}

#[test]
fn malformed_boxes_are_not_repaired() {
    let (mut bytes, start) = gray();
    let opts = DecodeOptions::default();
    let mut trailing = bytes.clone();
    trailing.extend_from_slice(b"\0\0\0\x10xml <x/>");
    assert!(decode_partial_planar64(&trailing, opts).is_err());

    bytes.truncate(bytes.len() - 2);
    let mut wrong_height = bytes.clone();
    let ihdr = bytes.windows(4).position(|w| w == b"ihdr").unwrap();
    wrong_height[ihdr + 7] ^= 1;
    assert!(decode_partial_planar64(&wrong_height, opts).is_err());

    let mut metadata = bytes.clone();
    metadata[start + 4..start + 8].copy_from_slice(b"uuid");
    assert!(decode_partial_planar64(&metadata, opts).is_err());

    // This box explicitly ends before EOC. Its contents are malformed,
    // unlike a transfer that ended before the declared box boundary.
    let length = (bytes.len() - start) as u32;
    bytes[start..start + 4].copy_from_slice(&length.to_be_bytes());
    assert!(decode_partial_planar64(&bytes, opts).is_err());
}
