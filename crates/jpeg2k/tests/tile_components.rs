#![cfg(feature = "encode")]
use jpeg2k::{
    decode_tile_components64, encode_component_planes, ComponentTransform, DecodeOptions,
    Jpeg2kOptions, TileDecoder64,
};

#[test]
fn coded_tile_selection_preserves_residuals_and_order() {
    let mut encoder = Jpeg2kOptions::default();
    encoder.precision = 8;
    encoder.num_decomp_levels = 0;
    encoder.signed = true;
    encoder.part2_transform = ComponentTransform::PreviousFrame;
    encoder.tile_width = 2;
    let mut data = vec![];
    encode_component_planes(
        vec![vec![-100, 120, 10], vec![120, -100, 12]],
        3,
        1,
        1,
        &encoder,
        &mut data,
    )
    .unwrap();
    let opts = DecodeOptions::default();
    let decoder = TileDecoder64::new(&data, opts).unwrap();
    let first = decoder.decode_components(0, &[1, 0]).unwrap();
    assert_eq!(first.components[0].samples, [220, -220i64 as u64]);
    assert_eq!(first.components[1].samples, [-100i64 as u64, 120]);
    let last = decode_tile_components64(&data, opts, 1, &[1]).unwrap();
    assert_eq!(last.origin, (2, 0));
    assert_eq!(last.components.len(), 1);
    assert_eq!(last.components[0].samples, [2]);
    assert_eq!(decoder.decode(1).unwrap().components[1].samples, [12]);
    for invalid in [&[][..], &[1, 1], &[2], &[usize::MAX]] {
        assert!(decoder.decode_components(0, invalid).is_err());
    }
    assert!(decoder.decode_components(2, &[0]).is_err());
}

#[test]
fn reduced_tile_matches_coded_window() {
    let pixels: Vec<_> = (0..39 * 29u16).map(|i| [i, i * 3, i * 7]).collect();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut encoder = Jpeg2kOptions::default();
        encoder.high_throughput = ht;
        encoder.tile_width = 21;
        encoder.tile_height = 15;
        encoder.num_decomp_levels = 2;
        encoder.packet_headers = jpeg2k::PacketHeaders::Main;
        let mut bytes = Vec::new();
        jpeg2k::encode_rgb(&pixels, 39, 29, &encoder, &mut bytes).unwrap();
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        opts.reduce = 1;
        let decoder = TileDecoder64::new(&bytes, opts).unwrap();
        for index in 0..decoder.tile_count() {
            let (x, y) = decoder.tile_bounds(index).unwrap();
            let expected = jpeg2k::decode_window_components64(&bytes, opts, &[2, 0], x, y).unwrap();
            assert_eq!(decoder.decode_components(index, &[2, 0]).unwrap(), expected);
        }
    }
}
