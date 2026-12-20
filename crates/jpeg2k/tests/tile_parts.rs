#![cfg(feature = "encode")]
use jpeg2k::{
    decode_rgb, encode, encode_rgb, DecodeOptions, Jpeg2kOptions, PacketHeaders, ProgressionOrder,
    TileParts,
};

fn word(data: &[u8]) -> usize {
    usize::from(u16::from_be_bytes(data[..2].try_into().unwrap()))
}

fn size(data: &[u8]) -> usize {
    u32::from_be_bytes(data[..4].try_into().unwrap()) as usize
}

fn check_parts(data: &[u8], count: u8, headers: PacketHeaders) {
    let mut rest = &data[2..];
    let mut tlm = &[][..];
    let mut ppm = &[][..];
    while word(rest) != 0xff90 {
        let end = 2 + word(&rest[2..]);
        match word(rest) {
            0xff55 => {
                assert_eq!(rest[5], 0x50);
                tlm = &rest[6..end];
            }
            0xff60 => ppm = &rest[5..end],
            _ => (),
        }
        rest = &rest[end..];
    }
    for tile in 0..2 {
        for index in 0..count {
            assert_eq!(word(rest), 0xff90);
            assert_eq!(word(&rest[4..]), tile);
            assert_eq!(rest[10..12], [index, count]);
            let len = size(&rest[6..]);
            assert_eq!(usize::from(tlm[0]), tile);
            assert_eq!(size(&tlm[1..]), len);
            tlm = &tlm[5..];
            if headers == PacketHeaders::Main {
                let n = size(ppm);
                assert!(n > 0);
                ppm = &ppm[4 + n..];
            }
            let mut part = &rest[12..len];
            rest = &rest[len..];
            let mut packets = 0;
            let mut ppt = false;
            while word(part) != 0xff93 {
                let end = 2 + word(&part[2..]);
                match word(part) {
                    0xff58 => {
                        assert_eq!(part[4], 0);
                        packets += part[5..end].iter().filter(|&&v| v < 128).count();
                    }
                    0xff61 => {
                        assert_eq!(part[4], 0);
                        ppt = true;
                    }
                    _ => (),
                }
                part = &part[end..];
            }
            assert_eq!(ppt, headers == PacketHeaders::TilePart);
            assert_eq!(packets, 12 / usize::from(count));
        }
    }
    assert!(tlm.is_empty() && ppm.is_empty());
    assert_eq!(rest, [255, 217]);
}

#[test]
fn splits_follow_progression_prefix() {
    use ProgressionOrder::*;
    use TileParts::*;
    let pixels: Vec<_> = (0..32 * 16u16)
        .map(|n| [n % 256, n * 11 % 256, n * 17 % 256])
        .collect();
    // Two resolutions, two layers, three components, one position per tile.
    for (order, counts) in [
        (Lrcp, [4, 2, 12]),
        (Rlcp, [2, 4, 12]),
        (Rpcl, [2, 12, 6]),
        (Pcrl, [6, 12, 3]),
        (Cprl, [6, 12, 3]),
    ] {
        for ht in [false, true] {
            if ht && !cfg!(feature = "htj2k") {
                continue;
            }
            for headers in [
                PacketHeaders::Inline,
                PacketHeaders::Main,
                PacketHeaders::TilePart,
            ] {
                let auto = if ht && order == Rpcl && headers == PacketHeaders::Inline {
                    2
                } else {
                    1
                };
                for (split, count) in [
                    (Resolution, counts[0]),
                    (Layer, counts[1]),
                    (Component, counts[2]),
                    (Single, 1),
                    (Auto, auto),
                ] {
                    let mut opts = Jpeg2kOptions::default();
                    opts.precision = 8;
                    opts.num_decomp_levels = 1;
                    opts.tile_width = 16;
                    opts.preview_layers = vec![2];
                    opts.progression = order;
                    opts.high_throughput = ht;
                    opts.tile_parts = split;
                    opts.packet_headers = headers;
                    opts.sop = true;
                    opts.eph = true;
                    opts.tlm = true;
                    opts.plt = true;
                    let mut bytes = vec![];
                    encode_rgb(&pixels, 32, 16, &opts, &mut bytes)
                        .unwrap_or_else(|e| panic!("{order:?} {split:?} {ht} {headers:?}: {e}"));
                    check_parts(&bytes, count, headers);
                    let mut decode = DecodeOptions::default();
                    decode.high_throughput = ht;
                    assert_eq!(decode_rgb(&bytes, 32, 16, decode).unwrap(), pixels);
                }
            }
        }
    }
}

#[test]
fn spatial_parts_stop_at_255_without_writing_partial_output() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precinct_exponents = vec![(2, 2)];
    opts.progression = ProgressionOrder::Pcrl;
    opts.tile_parts = TileParts::Component;
    let mut output = Vec::new();
    // 16 by 16 positions and one component produce 256 tile-parts.
    assert!(encode(&[0; 64 * 64], 64, 64, &opts, &mut output).is_err());
    assert!(output.is_empty());
    // 15 by 17 positions still fit in TNsot.
    encode(&[0; 60 * 68], 60, 68, &opts, &mut output).unwrap();
    let sot = output.windows(2).position(|m| m == [255, 144]).unwrap();
    assert_eq!(output[sot + 11], 255);
}

#[test]
fn progression_changes_split_even_with_empty_packet_bodies() {
    let pixels = vec![[128; 3]; 32 * 16];
    for headers in [PacketHeaders::Main, PacketHeaders::TilePart] {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 1;
        opts.tile_width = 16;
        opts.preview_layers = vec![2];
        opts.tile_parts = TileParts::Layer;
        opts.packet_headers = headers;
        opts.tlm = true;
        opts.plt = true;
        // Each volume contains one distinct resolution. Split its two layers.
        opts.progression_changes = [ProgressionOrder::Lrcp, ProgressionOrder::Rlcp]
            .into_iter()
            .enumerate()
            .map(|(i, order)| jpeg2k::ProgressionChange {
                resolutions: i as u8..i as u8 + 1,
                components: 0..3,
                layer_end: 2,
                order,
            })
            .collect();
        let mut bytes = vec![];
        encode_rgb(&pixels, 32, 16, &opts, &mut bytes).unwrap();
        check_parts(&bytes, 4, headers);
        assert_eq!(
            decode_rgb(&bytes, 32, 16, DecodeOptions::default()).unwrap(),
            pixels
        );
    }
}

#[test]
fn position_split_uses_reference_grid_across_resolutions() {
    use ProgressionOrder::*;
    let pixels: Vec<_> = (0..15 * 15u16)
        .map(|n| [n, n * 11 % 256, n * 17 % 256])
        .collect();
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        // At origin (1,1), the 2x2 coarse grid coincides with every other
        // position of the 4x4 fine grid. Three components, two layers each.
        for (order, count) in [(Lrcp, 120), (Rlcp, 120), (Rpcl, 20), (Pcrl, 16), (Cprl, 48)] {
            let mut opts = Jpeg2kOptions::default();
            opts.precision = 8;
            opts.image_origin = (1, 1);
            opts.tile_origin = (1, 1);
            opts.num_decomp_levels = 1;
            opts.precinct_exponents = vec![(2, 2), (2, 2)];
            opts.preview_layers = vec![2];
            opts.progression = order;
            opts.tile_parts = TileParts::Position;
            opts.packet_headers = headers;
            opts.sop = true;
            opts.eph = true;
            opts.plt = true;
            let mut bytes = vec![];
            encode_rgb(&pixels, 15, 15, &opts, &mut bytes).unwrap();
            let parts = jpeg2k::tile_part_index(&bytes, Default::default()).unwrap();
            let packets = jpeg2k::packet_index(&bytes, Default::default()).unwrap();
            assert_eq!(parts.len(), count, "{order:?} {headers:?}");
            assert_eq!(packets.len(), 120);
            let mut previous = None;
            let mut part_index = 0;
            for packet in packets {
                let width = if packet.resolution == 0 { 2 } else { 4 };
                let p = packet.precinct;
                let position = (p / width * (4 / width), p % width * (4 / width));
                let prefix = match order {
                    Lrcp | Rlcp => (packet.layer, packet.resolution, packet.component),
                    Rpcl => (0, packet.resolution, 0),
                    Pcrl => (0, 0, 0),
                    Cprl => (0, 0, packet.component),
                };
                let key = (prefix, position);
                if previous.is_some_and(|old| old != key) {
                    part_index += 1;
                }
                previous = Some(key);
                let part = &parts[part_index];
                assert!(
                    part.header_end <= packet.range.start && packet.range.end <= part.range.end,
                    "{order:?} {headers:?} part {part_index}, {packet:?}"
                );
            }
            assert_eq!(part_index + 1, count);
            assert_eq!(
                decode_rgb(&bytes, 15, 15, Default::default()).unwrap(),
                pixels
            );
        }
    }
}
