#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

#[test]
fn refinement_reconstructs_odd_stripes_and_stuffed_bits() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.preview_layers = vec![1];
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    for causal in [false, true] {
        opts.code_block_style.vertical_causal = causal;
        for (width, height) in [(1, 31), (31, 1), (4, 4), (7, 5), (63, 61), (64, 64)] {
            for first in [127, 129, 125, 131] {
                let mut samples = vec![first; (width * height) as usize];
                samples[0] = 131;
                let mut stream = Vec::new();
                encode_gray64(&samples, width, height, &opts, &mut stream).unwrap();
                let img = decode_planar64(&stream, decode).unwrap();
                assert_eq!(img.components[0].samples, samples);
            }
        }
    }
}
