#![cfg(feature = "encode")]
use jpeg2k::{
    decode_jpt_planar64, decode_planar64, encode, tile_part_index, DecodeOptions, Jpeg2kOptions,
    TileParts,
};

#[test]
fn layer_preview_checks_available_fields_of_next_tile_part() {
    let mut encoder = Jpeg2kOptions::default();
    encoder.tile_parts = TileParts::Layer;
    encoder.preview_layers = vec![4];
    encoder.num_decomp_levels = 1;
    let pixels: Vec<_> = (0..256u16).map(|i| i * 251).collect();
    let mut data = Vec::new();
    encode(&pixels, 16, 16, &encoder, &mut data).unwrap();
    let parts = tile_part_index(&data, Default::default()).unwrap();
    assert_eq!(parts.len(), 2);
    let first = parts[0].range.start;
    let next = parts[1].range.start;
    assert_eq!(data[first + 11], 2);
    let mut opts = DecodeOptions::default();
    opts.max_layers = std::num::NonZeroU16::new(1);
    let expected = decode_planar64(&data, opts).unwrap();
    let preview = |bytes: &[u8]| {
        let mut response = Vec::new();
        // Complete main header followed by a contiguous, incomplete tile bin.
        for (id, class, payload) in [(0x50, 6, &bytes[..first]), (0x40, 4, &bytes[first..])] {
            response.extend([id, class, 0]);
            assert!(payload.len() < 1 << 14);
            if payload.len() >= 128 {
                response.push(128 | (payload.len() >> 7) as u8);
            }
            response.push((payload.len() & 127) as u8);
            response.extend(payload);
        }
        response.extend([0, 4, 0]);
        decode_jpt_planar64(0, &[&response], opts)
    };
    for cut in 0..=14 {
        assert_eq!(preview(&data[..next + cut]).unwrap(), expected, "cut {cut}");
    }
    for (offset, field) in [
        (0, &[0][..]),
        (1, &[0x91]),
        (2, &[0, 9]),
        (4, &[0, 1]),
        (6, &[0, 0, 0, 13]),
        (10, &[2]),
        (11, &[1]),
        (11, &[3]),
        (12, &[0]),
    ] {
        let mut broken = data[..next + offset].to_vec();
        broken.extend(field);
        assert!(
            preview(&broken).is_err(),
            "accepted field at {offset}: {field:?}"
        );
    }
}
