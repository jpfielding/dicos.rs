#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions, PacketHeaders, TileParts,
};
use std::num::NonZeroU16;

fn layer(stream: &[u8], count: u16) -> Vec<u64> {
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    opts.max_layers = NonZeroU16::new(count);
    decode_planar64(stream, opts)
        .unwrap()
        .components
        .remove(0)
        .samples
}

#[test]
fn first_inclusion_restores_every_sample_in_the_block() {
    for coding in [jpeg2k::HtBlockCoding::HtOnly, jpeg2k::HtBlockCoding::Mixed] {
        check_inclusion(coding);
    }
}

fn check_inclusion(coding: jpeg2k::HtBlockCoding) {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.ht_whole_block_layers = true;
    opts.ht_block_coding = coding;
    opts.signed = true;
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    opts.cb_width_exp = 2;
    opts.cb_height_exp = 2;
    opts.precinct_exponents = vec![(4, 3)];
    opts.preview_layers = vec![6, 4, 1];
    // Each four-column block contains smaller values that must appear
    // alongside its peak. The last two blocks share a second precinct.
    let row = [
        -16i64, 1, -3, 0, 15, -1, 0, 3, -2, 0, 1, 0, -1, 0, 1, 0, 0, 0, 0, 0, 17, -2, 0, 1,
    ];
    let samples = row.map(|s| s as u64).repeat(5);
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        opts.packet_headers = headers;
        for refinement in [false, true] {
            opts.ht_single_layer_refinement = refinement;
            let mut stream = Vec::new();
            encode_gray64(&samples, 24, 5, &opts, &mut stream).unwrap();
            for count in 1..=4 {
                let mut expected = samples.clone();
                for (i, block) in expected.chunks_exact_mut(4).enumerate() {
                    let first = [2, 3, 3, 4, 5, 2][i % 6];
                    if count < first {
                        block.fill(0);
                    }
                }
                assert_eq!(
                    layer(&stream, count),
                    expected,
                    "layer {count}, {headers:?}, refinement {refinement}"
                );
            }
        }
    }
}

#[test]
fn empty_preview_and_final_reconstruction_across_tile_parts() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.ht_whole_block_layers = true;
    opts.ht_single_layer_refinement = true;
    opts.precision = 12;
    opts.num_decomp_levels = 2;
    opts.tile_width = 37;
    opts.tile_height = 29;
    opts.tile_parts = TileParts::Resolution;
    opts.progression = jpeg2k::ProgressionOrder::Rpcl;
    opts.precinct_exponents = vec![(3, 3), (4, 4), (4, 4)];
    opts.preview_layers = vec![20, 9, 4];
    let samples: Vec<_> = (0..79 * 61)
        .map(|i| ((i * 997 + 19) % 4096) as u64)
        .collect();
    for headers in [PacketHeaders::Main, PacketHeaders::TilePart] {
        opts.packet_headers = headers;
        let mut stream = vec![];
        encode_gray64(&samples, 79, 61, &opts, &mut stream).unwrap();
        assert_eq!(layer(&stream, 1), vec![2048; samples.len()]);
        assert_eq!(layer(&stream, 4), samples);
    }
}

#[test]
fn whole_blocks_require_ht_and_signal_one_ht_set() {
    let mut opts = Jpeg2kOptions::default();
    opts.ht_whole_block_layers = true;
    opts.preview_layers = vec![4, 1];
    assert!(opts.validate().is_err());
    opts.high_throughput = true;

    opts.ht_block_coding = jpeg2k::HtBlockCoding::HtOnly;
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    for whole in [false, true] {
        opts.ht_whole_block_layers = whole;
        let mut data = Vec::new();
        encode_gray64(&[131; 16], 4, 4, &opts, &mut data).unwrap();
        let cap = data
            .windows(8)
            .position(|w| w == [0xff, 0x50, 0, 8, 0, 2, 0, 0])
            .unwrap();
        assert_eq!(data[cap + 8] & 0x20 != 0, !whole);
    }
}

#[test]
fn part1_and_ht_components_arrive_together() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.ht_whole_block_layers = true;
    opts.ht_block_coding = jpeg2k::HtBlockCoding::Part1Components(vec![0, 2]);
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.preview_layers = vec![6, 3];
    // The reversible color transform produces peaks 13, 18 and 36.
    // Every channel has low bits that a split contribution would omit.
    let pixels = [[164, 128, 146], [131, 128, 129]].repeat(8);
    let mut data = Vec::new();
    jpeg2k::encode_rgb(&pixels, 4, 4, &opts, &mut data).unwrap();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    decode.max_layers = NonZeroU16::new(2);
    assert_eq!(jpeg2k::decode_rgb(&data, 4, 4, decode).unwrap(), pixels);
}
