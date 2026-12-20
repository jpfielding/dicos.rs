#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, HtBlockCoding, Jpeg2kOptions};
use std::num::NonZeroU16;

fn read(stream: &[u8], layers: u16, reduce: u8) -> Vec<u64> {
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    opts.max_layers = NonZeroU16::new(layers);
    opts.reduce = reduce;
    decode_planar64(stream, opts)
        .unwrap()
        .components
        .remove(0)
        .samples
}

#[test]
fn each_layer_completes_exactly_its_target_resolution() {
    let samples: Vec<u64> = (0..79 * 61)
        .map(|i| ((i * 997 + i * i + 19) % 4096) as u64)
        .collect();
    for coding in [HtBlockCoding::HtOnly, HtBlockCoding::Mixed] {
        let mut opts = Jpeg2kOptions::default();
        opts.high_throughput = true;
        opts.ht_block_coding = coding;
        opts.precision = 12;
        opts.num_decomp_levels = 2;
        opts.tile_width = 37;
        opts.tile_height = 29;
        opts.precinct_exponents = vec![(3, 3), (4, 4), (4, 4)];
        opts.set_ht_resolution_layers(&[2, 1]).unwrap();
        let mut stream = Vec::new();
        encode_gray64(&samples, 79, 61, &opts, &mut stream).unwrap();
        for (layers, reduce) in [(1, 2), (2, 1), (3, 0)] {
            let expected = read(&stream, 0, reduce);
            assert_eq!(read(&stream, layers, reduce), expected);
            if layers > 1 {
                assert_ne!(read(&stream, layers - 1, reduce), expected);
            }
        }
        assert_eq!(read(&stream, 3, 0), samples);
    }
}

#[test]
fn reductions_are_checked_before_mutating_options_and_again_at_encode() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    for invalid in [&[3][..], &[0], &[1, 2], &[2, 2]] {
        assert!(opts.set_ht_resolution_layers(invalid).is_err());
        assert!(!opts.high_throughput);
        assert!(opts.preview_layers.is_empty());
    }
    opts.set_ht_resolution_layers(&[2, 1]).unwrap();
    assert!(opts.validate().is_ok());
    opts.num_decomp_levels = 1;
    assert!(opts.validate().is_err());
    opts.set_ht_resolution_layers(&[]).unwrap();
    assert!(opts.validate().is_ok());
    assert!(!opts.resolution_layers);
}
