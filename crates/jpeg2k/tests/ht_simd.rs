#![cfg(all(feature = "encode", feature = "htj2k"))]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

// Length and FNV-1a over the entire stream, including every packet header
// and cleanup byte. Recorded with the scalar encode_codeblock64 backend.
#[test]
fn scalar_cleanup_streams() {
    for (bits, signed, levels, previews, expected) in [
        (8, false, 0, vec![], (2980, 0x518a_82e4_b960_50ea)),
        (16, true, 0, vec![8, 3], (13004, 0xa10a_6f58_e6d3_7aa0)),
        (24, false, 2, vec![12, 5], (19327, 0x21f2_4bad_86b0_53bf)),
        (38, true, 0, vec![20, 6], (29486, 0x3ef3_b6ce_c033_4093)),
    ] {
        let mut opts = Jpeg2kOptions::default();
        opts.high_throughput = true;
        opts.precision = bits;
        opts.signed = signed;
        opts.num_decomp_levels = levels;
        opts.preview_layers = previews;
        opts.cb_width_exp = 5;
        opts.cb_height_exp = 5;

        // Two full blocks across, odd partial blocks and a single bottom row.
        let (w, h) = (77, 33);
        let mut seed = 0x1294_0735_1493_d781u64;
        let samples: Vec<_> = (0..w * h)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let v = seed >> (64 - bits);
                if signed {
                    v.wrapping_sub(1 << (bits - 1))
                } else {
                    v
                }
            })
            .collect();
        let mut data = vec![];
        encode_gray64(&samples, w, h, &opts, &mut data).unwrap();
        let hash = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        assert_eq!((data.len(), hash), expected, "{bits} bits");
        let mut decode = DecodeOptions::default();
        decode.high_throughput = true;
        let image = decode_planar64(&data, decode).unwrap();
        assert_eq!(image.components[0].samples, samples);
    }
}
