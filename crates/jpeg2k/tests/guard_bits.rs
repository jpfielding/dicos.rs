#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar, encode, encode_gray64, encode_planar, ComponentPlane, DecodeOptions,
    Jpeg2kOptions, PlanarImage,
};

// Inspect the marker bytes independently of the decoder. These images have
// two components, so Cqcc occupies one byte.
fn guards(data: &[u8]) -> Vec<(Option<u8>, u8)> {
    let mut rest = &data[2..];
    let mut values = vec![];
    while !rest.starts_with(&[0xff, 0x90]) {
        match rest[1] {
            0x5c => values.push((None, rest[4] >> 5)),
            0x5d => values.push((Some(rest[4]), rest[5] >> 5)),
            _ => (),
        }
        rest = &rest[2 + usize::from(u16::from_be_bytes([rest[2], rest[3]]))..];
    }
    values
}

#[test]
fn guard_bits_apply_to_default_and_component_tables() {
    let image = PlanarImage {
        origin: (0, 0),
        width: 17,
        height: 9,
        components: [8, 12]
            .map(|precision| ComponentPlane {
                width: 17,
                height: 9,
                precision,
                signed: false,
                sampling: (1, 1),
                samples: (0..153u16)
                    .map(|i| (1u16 << (precision - 1)) - 8 + i % 17)
                    .collect(),
            })
            .to_vec(),
    };
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut options = Jpeg2kOptions::default();
        options.high_throughput = ht;
        options.precision = 8;
        options.num_decomp_levels = 1;
        assert_eq!(options.guard_bits, None);
        let mut automatic = vec![];
        encode_planar(&image, &options, &mut automatic).unwrap();
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        for bits in 0..=7 {
            options.guard_bits = Some(bits);
            let mut bytes = vec![];
            encode_planar(&image, &options, &mut bytes).unwrap();
            assert_eq!(guards(&bytes), [(None, bits), (Some(1), bits)]);
            assert_eq!(jpeg2k::read_header(&bytes).unwrap().guard_bits, bits);
            let decoder = jpeg2k::TileDecoder64::new(&bytes, decode).unwrap();
            assert_eq!(decoder.guard_bits(0, 0), Some(bits));
            assert_eq!(decoder.guard_bits(0, 1), Some(bits));
            assert_eq!(decoder.guard_bits(0, 2), None);
            assert_eq!(decoder.guard_bits(1, 0), None);
            assert_eq!(decode_planar(&bytes, decode).unwrap(), image);
            if bits == 2 {
                assert_eq!(bytes, automatic);
            }
        }
    }
}

#[test]
fn explicit_guard_bits_override_wide_automatic_headroom() {
    let mut options = Jpeg2kOptions::default();
    options.precision = 38;
    options.num_decomp_levels = 0;
    for (setting, expected) in [(None, 7), (Some(1), 1), (Some(7), 7)] {
        options.guard_bits = setting;
        let mut bytes = vec![];
        encode_gray64(&[1 << 37, (1 << 37) + 5], 2, 1, &options, &mut bytes).unwrap();
        assert_eq!(guards(&bytes), [(None, expected)]);
        assert_eq!(
            jpeg2k::decode_planar64(&bytes, Default::default())
                .unwrap()
                .components[0]
                .samples,
            [1 << 37, (1 << 37) + 5]
        );
    }
}

#[test]
fn invalid_or_insufficient_guard_bits_leave_output_untouched() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.tile_width = 8;
    let mut pixels = [128; 16];
    // The second tile's centered -128 needs eight magnitude bits.
    pixels[15] = 0;
    for bits in [8, 255, 0] {
        opts.guard_bits = Some(bits);
        assert_eq!(opts.validate().is_ok(), bits == 0);
        let mut out = vec![42];
        assert!(encode(&pixels, 16, 1, &opts, &mut out).is_err());
        assert_eq!(out, [42]);
    }
    opts.guard_bits = Some(1);
    encode(&pixels, 16, 1, &opts, &mut Vec::new()).unwrap();
}
