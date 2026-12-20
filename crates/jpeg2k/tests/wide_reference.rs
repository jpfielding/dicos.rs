//! Hand-assembled RGB codestreams for reversible component transform testing.
use jpeg2k::decode_rgb64;

// A single pixel, three LL packets, no spatial decomposition.
// Each nonzero coefficient has magnitude 2^(bits-1)-1. The MQ
// payloads come from OpenJPEG 2.5.4 (see precision_vectors.rs), which
// permits testing component arithmetic beyond its image precision limit.
fn rct_stream(bits: u8, signed: bool, signs: [i64; 3]) -> Vec<u8> {
    let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 47, 0, 0];
    for v in [1u32, 1, 0, 0, 1, 1, 0, 0] {
        data.extend(v.to_be_bytes());
    }
    data.extend([0, 3]);
    for _ in 0..3 {
        data.extend([(bits - 1) | (u8::from(signed) << 7), 1, 1]);
    }
    data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 1, 0, 4, 4, 0, 1]);
    let planes = bits - 1;
    data.extend([0xff, 0x5c, 0, 4, (planes - 30) << 5, 31 << 3]);

    let mut packets = Vec::new();
    for sign in signs {
        if sign == 0 {
            packets.push(0);
            continue;
        }
        // No leading zero planes, 3*planes-2 passes, 2 bytes of MQ data.
        let n = 3 * planes - 2 - 37;
        packets.extend([0xff, 0x78 | (n >> 4), n << 4, 8]);
        packets.extend([if sign < 0 { 0x0a } else { 0x01 }, 0x3f]);
    }
    data.extend([0xff, 0x90, 0, 10, 0, 0]);
    data.extend((14 + packets.len() as u32).to_be_bytes());
    data.extend([0, 1, 0xff, 0x93]);
    data.extend(packets);
    data.extend([0xff, 0xd9]);
    data
}

#[test]
fn wide_inverse_rct_rounds_negative_chroma_down() {
    for bits in 32..=38 {
        let center = 1_i64 << (bits - 1);
        for cb in -1..=1 {
            for cr in -1..=1 {
                let data = rct_stream(bits, false, [0, cb, cr]);
                let blue_delta = cb * (center - 1);
                let red_delta = cr * (center - 1);
                let green = center - (blue_delta + red_delta).div_euclid(4);
                let expected = [green + red_delta, green, green + blue_delta];
                assert_eq!(
                    decode_rgb64(&data, 1, 1, Default::default()).unwrap(),
                    [expected.map(|v| v as u64)],
                    "bits={bits}, Cb sign={cb}, Cr sign={cr}"
                );
            }
        }
    }
}

#[test]
fn signed_inverse_rct_clips_after_reconstruction_and_sign_extends() {
    for bits in 32..=38 {
        let max = (1_i64 << (bits - 1)) - 1;
        let min = -max - 1;
        // Opposite chroma cancels the green correction. At either luma
        // extreme one reconstructed channel exceeds the signed range.
        for (signs, expected) in [
            ([1, -1, 1], [max, max, 0]),
            ([-1, -1, 1], [0, -max, min]),
            ([1, 1, -1], [0, max, max]),
            ([-1, 1, -1], [min, -max, 0]),
            ([0, -1, 1], [max, 0, -max]),
            ([0, 1, -1], [-max, 0, max]),
            // Equal chroma pushes green outside the legal range. Red
            // and blue must use the unclipped green value.
            ([1, -1, -1], [max / 2 + 1, max, max / 2 + 1]),
            ([-1, 1, 1], [-(max / 2), min, -(max / 2)]),
        ] {
            let data = rct_stream(bits, true, signs);
            let image = jpeg2k::decode_planar64(&data, Default::default()).unwrap();
            assert_eq!(image.components.len(), 3);
            for (plane, value) in image.components.iter().zip(expected) {
                assert!(plane.signed);
                assert_eq!(plane.precision, bits);
                assert_eq!(
                    plane.samples,
                    [value as u64],
                    "bits={bits}, signs={signs:?}"
                );
            }
        }
    }
}

// No MQ payloads or encoder output. Every packet starts with a zero
// present bit and ends with seven padding bits, so every coefficient
// is exactly zero. Only unsigned components receive the DC level shift.
#[test]
fn empty_packets_restore_each_native_midpoint_on_an_offset_grid() {
    for bits in 32..=38 {
        let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 47, 0, 0];
        // SIZ: [3,16) x [5,14), split at x=10. The tile boundary
        // is aligned to the second component's grid but not the third's.
        for v in [16u32, 14, 3, 5, 7, 9, 3, 5] {
            data.extend(v.to_be_bytes());
        }
        let other = 38 - (bits - 32);
        data.extend([0, 3, bits - 1, 1, 1, 0x80 | 36, 2, 3, other - 1, 3, 2]);
        // LRCP, two layers, no component transform, only LL, reversible.
        data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 2, 0, 0, 4, 4, 0, 1]);
        data.extend([0xff, 0x5c, 0, 4, 7 << 5, 31 << 3]);
        for tile in 0..2 {
            data.extend([0xff, 0x90, 0, 10, 0, tile, 0, 0, 0, 20, 0, 1, 0xff, 0x93]);
            data.extend([0; 6]);
        }
        data.extend([0xff, 0xd9]);

        let image = jpeg2k::decode_planar64(&data, Default::default()).unwrap();
        assert_eq!(image.origin, (3, 5));
        assert_eq!((image.width, image.height), (13, 9));
        assert_eq!(image.components.len(), 3);
        // Count grid points within the half-open SIZ bounds independently.
        let expected = [
            (bits, false, (1, 1), (13, 9), 1u64 << (bits - 1)),
            (37, true, (2, 3), (6, 3), 0),
            (other, false, (3, 2), (5, 4), 1u64 << (other - 1)),
        ];
        for (p, (depth, signed, sampling, size, value)) in image.components.iter().zip(expected) {
            assert_eq!(
                (p.precision, p.signed, p.sampling),
                (depth, signed, sampling)
            );
            assert_eq!((p.width, p.height), size);
            assert_eq!(p.samples, vec![value; (size.0 * size.1) as usize]);
        }
    }
}
