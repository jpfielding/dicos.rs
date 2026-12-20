#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, decode_planar64_parallel, encode_planar64, encode_planar64_parallel,
    encode_rgb64, tile_part_index, ComponentPlane, DecodeOptions, Jpeg2kOptions, PacketHeaders,
    PlanarImage,
};

fn tiled(ht: bool, headers: PacketHeaders) -> Vec<u8> {
    let mut encoder = Jpeg2kOptions::default();
    encoder.precision = 12;
    encoder.multi_component_transform = true;
    encoder.tile_width = 17;
    encoder.tile_height = 13;
    encoder.num_decomp_levels = 2;
    encoder.packet_headers = headers;
    encoder.high_throughput = ht;
    encoder.preview_layers = vec![2];
    let mut data = Vec::new();
    let samples: Vec<_> = (0..49 * 35)
        .map(|n| [n, n * 3 % 4096, n * 31 % 4096])
        .collect();
    encode_rgb64(&samples, 49, 35, &encoder, &mut data).unwrap();
    data
}

#[test]
fn parallel_matches_serial() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let data = tiled(ht, PacketHeaders::Main);
        let mut opts = DecodeOptions::default();
        opts.high_throughput = ht;
        for reduce in 0..=2 {
            opts.reduce = reduce;
            for layers in [None, std::num::NonZeroU16::new(1)] {
                opts.max_layers = layers;
                let expected = decode_planar64(&data, opts).unwrap();
                for threads in [1, 2, 4, usize::MAX] {
                    assert_eq!(
                        decode_planar64_parallel(&data, opts, threads).unwrap(),
                        expected
                    );
                }
            }
        }
        assert!(decode_planar64_parallel(&data, opts, 0).is_err());
        opts.max_samples = Some(49 * 35 * 3 - 1);
        assert!(decode_planar64_parallel(&data, opts, 3).is_err());
    }
}

#[test]
fn damaged_tile_does_not_block_other_workers() {
    let data = tiled(false, PacketHeaders::Inline);
    let opts = DecodeOptions::default();
    for part in tile_part_index(&data, opts).unwrap().iter().take(3) {
        let mut bad = data.clone();
        bad[part.header_end..part.range.end].fill(0xff);
        let expected = decode_planar64(&bad, opts).unwrap_err();
        assert_eq!(
            decode_planar64_parallel(&bad, opts, 3)
                .unwrap_err()
                .to_string(),
            expected.to_string()
        );
    }
}

#[test]
fn legacy_policy_is_enforced_before_parallel_work() {
    let data = tiled(false, PacketHeaders::Inline);
    let mut opts = DecodeOptions::default();
    opts.legacy = jpeg2k::LegacyPolicy::LegacyOnly;
    assert_eq!(
        decode_planar64_parallel(&data, opts, 3)
            .unwrap_err()
            .to_string(),
        decode_planar64(&data, opts).unwrap_err().to_string()
    );
}

fn mixed_planes() -> PlanarImage<u64> {
    PlanarImage {
        width: 49,
        height: 35,
        origin: (0, 0),
        components: vec![
            ComponentPlane {
                width: 49,
                height: 35,
                precision: 12,
                signed: false,
                sampling: (1, 1),
                samples: (0..49 * 35).map(|i| i * 73 % 4096).collect(),
            },
            ComponentPlane {
                width: 25,
                height: 18,
                precision: 8,
                signed: true,
                sampling: (2, 2),
                samples: (0..25 * 18).map(|i| (i * 53 % 256 - 128) as u64).collect(),
            },
        ],
    }
}

#[test]
fn parallel_encoding_preserves_packet_order_and_lengths() {
    let image = mixed_planes();
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 17;
    opts.tile_height = 13;
    opts.num_decomp_levels = 2;
    opts.preview_layers = vec![2];
    opts.tlm = true;
    opts.plt = true;
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        opts.high_throughput = ht;
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::Main,
            PacketHeaders::TilePart,
        ] {
            opts.packet_headers = headers;
            for quantization in [
                jpeg2k::Quantization::Reversible,
                jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
                    exponent: 11,
                    mantissa: 0,
                }),
            ] {
                opts.quantization = quantization;
                let mut expected = Vec::new();
                encode_planar64(&image, &opts, &mut expected).unwrap();
                for threads in [1, 2, usize::MAX] {
                    let mut encoded = Vec::new();
                    encode_planar64_parallel(&image, &opts, threads, &mut encoded).unwrap();
                    assert_eq!(encoded, expected);
                }
            }
        }
    }
}

#[test]
fn parallel_encoding_rejects_zero_threads_and_propagates_write_failure() {
    let image = mixed_planes();
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 17;
    opts.tile_height = 13;
    opts.num_decomp_levels = 2;
    let mut output = Vec::new();
    assert!(encode_planar64_parallel(&image, &opts, 0, &mut output).is_err());
    assert!(output.is_empty());
    let mut short = [0; 32];
    let error = encode_planar64_parallel(&image, &opts, 3, &mut &mut short[..]).unwrap_err();
    assert!(
        matches!(error, jpeg2k::error::CodecError::Io(e) if e.kind() == std::io::ErrorKind::WriteZero)
    );
}

#[test]
fn maxshift_measures_each_component_across_tiles() {
    // With no DWT each peak needs exactly its own bit length. Put the
    // maxima on different worker tiles and keep the last tile outside ROI.
    let plane = |samples| ComponentPlane {
        width: 4,
        height: 1,
        precision: 38,
        signed: true,
        sampling: (1, 1),
        samples,
    };
    let image = PlanarImage {
        width: 4,
        height: 1,
        origin: (0, 0),
        components: vec![
            plane(vec![2, 1 << 36, 4, (1 << 18) - 1]),
            plane(vec![3, 5, 1 << 33, (1 << 21) - 1]),
        ],
    };
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 1;
    opts.num_decomp_levels = 0;
    opts.regions_of_interest.push(jpeg2k::RegionOfInterest {
        x: 0..3,
        y: 0..1,
        component: None,
    });
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        opts.high_throughput = ht;
        let mut serial = Vec::new();
        encode_planar64(&image, &opts, &mut serial).unwrap();
        let mut parallel = Vec::new();
        encode_planar64_parallel(&image, &opts, 3, &mut parallel).unwrap();
        assert_eq!(parallel, serial);
        // A single layer permits 55 MQ or 56 HT magnitude planes.
        // Both measured shifts must be below the conservative 37.
        let limit = if ht { 56 } else { 55 };
        for (component, bits) in [(0, 37), (1, 34)] {
            let rgn = [0xff, 0x5e, 0, 5, component, 0, limit - bits];
            assert!(parallel.windows(7).any(|w| w == rgn), "{rgn:?}");
        }
        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        assert_eq!(decode_planar64(&parallel, decode).unwrap(), image);
    }
}
