#![cfg(feature = "encode")]
//! Parse the marker lengths independently of the decoder, which skips PLT.
use jpeg2k::{
    decode_with_options, encode, DecodeOptions, Jpeg2kOptions, PacketHeaders, ProgressionOrder,
};

fn word(data: &[u8]) -> usize {
    usize::from(u16::from_be_bytes(data[..2].try_into().unwrap()))
}

fn check_parts(data: &[u8], opts: &Jpeg2kOptions, empty: bool) {
    let inline = opts.packet_headers == PacketHeaders::Inline;
    let parts = if inline && opts.high_throughput { 3 } else { 1 };
    let mut rest = &data[2..];
    while word(rest) != 0xff90 {
        rest = &rest[2 + word(&rest[2..])..];
    }
    for tile in 0..2 {
        let mut sequence = 0;
        for part in 0..parts {
            assert_eq!(word(rest), 0xff90);
            assert_eq!(word(&rest[4..]), tile);
            assert_eq!(rest[10..12], [part, parts]);
            let size = u32::from_be_bytes(rest[6..10].try_into().unwrap()) as usize;
            let mut body = &rest[12..size];
            rest = &rest[size..];
            let mut lengths = Vec::new();
            let mut index = 0;
            while word(body) != 0xff93 {
                let end = 2 + word(&body[2..]);
                if word(body) == 0xff58 {
                    assert_eq!(body[4], index);
                    index += 1;
                    let mut len = 0;
                    for &b in &body[5..end] {
                        len = (len << 7) | usize::from(b & 127);
                        if b < 128 {
                            lengths.push(len);
                            len = 0;
                        }
                    }
                    assert!(body[end - 1] < 128);
                }
                body = &body[end..];
            }
            body = &body[2..];
            // Three resolutions, one precinct per resolution, two layers.
            assert_eq!(lengths.len(), 6 / usize::from(parts));
            for length in lengths {
                let (packet, tail) = body.split_at(length);
                body = tail;
                if opts.sop {
                    assert_eq!(&packet[..4], &[255, 145, 0, 4]);
                    assert_eq!(word(&packet[4..]), sequence);
                }
                if empty {
                    let header = if inline { 3 } else { 0 };
                    assert_eq!(length, header + 6 * usize::from(opts.sop));
                }
                if inline {
                    assert!(packet.windows(2).any(|m| m == [255, 146]));
                }
                sequence += 1;
            }
            assert!(body.is_empty());
        }
    }
    assert_eq!(rest, &[255, 217]);
}

#[test]
fn packet_lengths_cover_only_tile_payload_and_restart_per_part() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::Main,
            PacketHeaders::TilePart,
        ] {
            let mut opts = Jpeg2kOptions::default();
            opts.precision = 8;
            opts.high_throughput = ht;
            opts.progression = ProgressionOrder::Rpcl;
            opts.tile_width = 64;
            opts.num_decomp_levels = 2;
            opts.packet_headers = headers;
            opts.eph = true;
            opts.preview_layers = vec![2];
            assert!(!opts.plt);
            opts.plt = true;
            for empty in [true, false] {
                let pixels: Vec<u16> = (0..128 * 64u32)
                    .map(|i| {
                        if empty {
                            128
                        } else {
                            (((i * 251) ^ (i >> 3)) & 255) as u16
                        }
                    })
                    .collect();
                opts.sop = !empty;
                let mut data = vec![];
                encode(&pixels, 128, 64, &opts, &mut data).unwrap();
                check_parts(&data, &opts, empty);
                let mut decode = DecodeOptions::default();
                decode.high_throughput = ht;
                assert_eq!(
                    decode_with_options(&data, 128, 64, decode).unwrap().0,
                    pixels
                );
            }
        }
    }
}
