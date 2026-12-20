#![cfg(feature = "encode")]
use jpeg2k::{
    decode_partial_tile64, decode_partial_tile_components64, decode_tile64,
    decode_tile_components64, encode_jp2_planar, packet_index, ComponentPlane, DecodeOptions,
    Jp2ColorSpace, Jpeg2kOptions, PlanarImage, ProgressionOrder,
};

fn boxed_tile(ht: bool) {
    let image = PlanarImage {
        width: 96,
        height: 32,
        origin: (0, 0),
        components: [7, 13, 19]
            .map(|k| ComponentPlane {
                width: 96,
                height: 32,
                sampling: (1, 1),
                precision: 8,
                signed: false,
                samples: (0..96 * 32u32)
                    .map(|i| ((i * k + i * i) % 256) as u16)
                    .collect(),
            })
            .into(),
    };
    let mut encoder = Jpeg2kOptions::default();
    encoder.high_throughput = ht;
    encoder.num_decomp_levels = 2;
    encoder.tile_width = 32;
    encoder.progression = ProgressionOrder::Cprl;
    let mut file = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Srgb, &encoder, &mut file).unwrap();
    assert_eq!(&file[20..24], if ht { b"jph " } else { b"jp2 " });
    let mut opts = DecodeOptions::default();
    opts.high_throughput = ht;
    let packets = packet_index(&file, opts).unwrap();
    // CPRL finishes components 0 and 1 before any packet of component 2.
    let end = |c| {
        packets
            .iter()
            .rfind(|p| p.tile == 1 && p.component == c)
            .unwrap()
            .range
            .end
    };
    let selected = decode_tile_components64(&file, opts, 1, &[1, 0]).unwrap();
    let tile = decode_tile64(&file, opts, 1).unwrap();
    assert_eq!(tile.origin, (32, 0));
    for bytes in [&file[..], &file[..end(2)]] {
        assert_eq!(decode_partial_tile64(bytes, opts, 1).unwrap(), tile);
    }
    for bytes in [&file[..], &file[..end(1)]] {
        assert_eq!(
            decode_partial_tile_components64(bytes, opts, 1, &[1, 0]).unwrap(),
            selected
        );
    }
    assert!(decode_tile64(&file[..end(2)], opts, 1).is_err());
    assert!(decode_partial_tile64(&file[..end(2)], opts, 2).is_err());
    assert!(decode_partial_tile64(&file[..end(2) - 1], opts, 1).is_err());
    assert!(decode_partial_tile64(&file[..end(1)], opts, 1).is_err());
    assert!(decode_partial_tile_components64(&file[..end(1) - 1], opts, 1, &[1, 0]).is_err());
}

#[test]
fn jp2_tile_prefix() {
    boxed_tile(false);
}

#[cfg(feature = "htj2k")]
#[test]
fn jph_tile_prefix() {
    boxed_tile(true);
}
