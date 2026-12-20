#![cfg(feature = "encode")]
//! Independent single-coefficient reference streams for 31–38 bit samples.
use jpeg2k::{decode_gray64, encode_gray64, error::CodecError, Jpeg2kOptions};

// One LL block with no leading zero planes. T.800 B.10: packet present,
// included, zero tag tree value, 9 one bits, pass count minus 37 in seven
// bits, no Lblock increment, nine length bits. Stuff a zero after FF.
fn stream(bits: u8, signed: bool, planes: u8, mq: &[u8]) -> Vec<u8> {
    let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
    for v in [1u32, 1, 0, 0, 1, 1, 0, 0] {
        data.extend(v.to_be_bytes());
    }
    data.extend([0, 1, (bits - 1) | (u8::from(signed) << 7), 1, 1]);
    data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
    // No quantization, exponent 30 or 31, guard bits chosen to give Mb = planes.
    let exponent = planes.min(31);
    data.extend([
        0xff,
        0x5c,
        0,
        4,
        (planes - exponent + 1) << 5,
        exponent << 3,
    ]);
    data.extend([
        0xff,
        0x90,
        0,
        10,
        0,
        0,
        0,
        0,
        0,
        18 + mq.len() as u8,
        0,
        1,
        0xff,
        0x93,
    ]);
    let n = 3 * planes - 2 - 37;
    data.extend([0xff, 0x78 | (n >> 4), n << 4, (mq.len() as u8) << 2]);
    data.extend(mq);
    data.extend([0xff, 0xd9]);
    data
}

#[test]
fn openjpeg_mq_endpoint_vectors() {
    // OpenJPEG 2.5.4's MQ coder can generate these payloads independently
    // of its image precision limit. After opj_mqc_reset_enc/init_enc, use
    // opj_mqc_encode_macro with (context, decision) = (0,1), (9,sign),
    // (14,refinement), then (16,refinement) repeated planes-2 times. Flush
    // with opj_mqc_flush. Each payload is identical for 30..=37 planes.
    for bits in 31..=38 {
        let half = 1i64 << (bits - 1);
        for signed in [false, true] {
            let mut options = Jpeg2kOptions::default();
            options.precision = bits;
            options.signed = signed;
            options.num_decomp_levels = 0;
            let center = if signed { 0 } else { half };
            for (value, planes, payload) in [
                (half - 1, bits - 1, &[0x01, 0x3f][..]),
                (1 - half, bits - 1, &[0x0a, 0x3f]),
                (-half, bits, &[0x07]),
            ] {
                let word = (center + value) as u64;
                let mut encoded = Vec::new();
                let result = encode_gray64(&[word], 1, 1, &options, &mut encoded);
                if planes > 37 {
                    assert!(matches!(result, Err(CodecError::CoefficientOverflow)));
                    continue;
                }
                result.unwrap();
                let reference = stream(bits, signed, planes, payload);
                assert_eq!(
                    decode_gray64(&reference, 1, 1, Default::default())
                        .unwrap()
                        .0,
                    [word]
                );
                assert!(encoded[..encoded.len() - 2].ends_with(payload));
            }
        }
    }
}

#[test]
fn extreme_pairs_after_reversible_lifting() {
    for bits in 31..=38 {
        let half = 1i64 << (bits - 1);
        for signed in [false, true] {
            let mut options = Jpeg2kOptions::default();
            options.precision = bits;
            options.signed = signed;
            options.num_decomp_levels = 1;
            let low = if signed { -half } else { 0 };
            // A two-sample 5/3 transform gives high = b-a and
            // low = a + floor((high+1)/2). At 38 bits, lifting by
            // one saves the minimum while opposite endpoints overflow.
            for difference in [0, 1, 2 * half - 1] {
                let samples = [low as u64, (low + difference) as u64];
                let mut bytes = Vec::new();
                let result = encode_gray64(&samples, 2, 1, &options, &mut bytes);
                if bits == 38 && difference != 1 {
                    assert!(matches!(result, Err(CodecError::CoefficientOverflow)));
                } else {
                    result.unwrap();
                    assert_eq!(
                        decode_gray64(&bytes, 2, 1, Default::default()).unwrap().0,
                        samples
                    );
                }
            }
        }
    }
}

// Three 4×4 tiles, each reduced to one LL sample by two 5/3 levels.
// Constant tiles have zero detail coefficients at both resolutions.
// Use the independent OpenJPEG MQ words above for LL and empty detail
// packets. The center tile has an empty LL packet as well.
#[test]
fn tiled_two_level_reference_images() {
    for bits in 31u8..=38 {
        for signed in [false, true] {
            let mut data = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
            for v in [12u32, 4, 0, 0, 4, 4, 0, 0] {
                data.extend(v.to_be_bytes());
            }
            data.extend([0, 1, (bits - 1) | (u8::from(signed) << 7), 1, 1]);
            data.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 2, 4, 4, 0, 1]);
            let planes = bits - 1;
            let exponent = planes.min(31);
            data.extend([0xff, 0x5c, 0, 10, (planes - exponent + 1) << 5]);
            data.extend([exponent << 3; 7]);
            for (tile, sign_byte) in [Some(0x0a), None, Some(0x01)].into_iter().enumerate() {
                let len = if sign_byte.is_some() { 22 } else { 17 };
                data.extend([
                    0xff, 0x90, 0, 10, 0, tile as u8, 0, 0, 0, len, 0, 1, 0xff, 0x93,
                ]);
                if let Some(byte) = sign_byte {
                    let n = 3 * planes - 2 - 37;
                    data.extend([0xff, 0x78 | (n >> 4), n << 4, 8, byte, 0x3f]);
                } else {
                    data.push(0);
                }
                data.extend([0, 0]);
            }
            data.extend([0xff, 0xd9]);
            let half = 1i64 << planes;
            let center = if signed { 0 } else { half };
            for reduce in 0..=2 {
                let mut opts = jpeg2k::DecodeOptions::default();
                opts.reduce = reduce;
                let image = jpeg2k::decode_planar64(&data, opts).unwrap();
                let side = 4usize >> reduce;
                let row = [center + 1 - half, center, center + half - 1]
                    .map(|v| vec![v as u64; side])
                    .concat();
                assert_eq!(
                    image.components[0].samples,
                    row.repeat(side),
                    "{bits} {signed} {reduce}"
                );
            }
        }
    }
}
