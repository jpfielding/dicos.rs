#![cfg(feature = "encode")]
use jpeg2k::{
    decode_components64, decode_jpp_components64, decode_jpp_planar64,
    decode_jpp_window_components64, decode_window_components64, encode_rgb, packet_index,
    tile_part_index, DecodeOptions, Jpeg2kOptions, PacketHeaders,
};

fn bin(response: &mut Vec<u8>, class: u8, id: u8, data: &[u8]) {
    assert!(id < 16 && data.len() < 16384);
    response.extend([0x50 | id, class, 0]);
    if data.len() >= 128 {
        response.push(128 | (data.len() >> 7) as u8);
    }
    response.push((data.len() & 127) as u8);
    response.extend(data);
}

#[test]
fn sparse_coded_components_across_layers_and_resolutions() {
    let pixels: Vec<_> = (0..512u16)
        .map(|i| [i * 13 % 256, i * 7 % 256, i * 19 % 256])
        .collect();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        for headers in [
            PacketHeaders::Inline,
            PacketHeaders::Main,
            PacketHeaders::TilePart,
        ] {
            let mut encoder = Jpeg2kOptions::default();
            encoder.precision = 8;
            encoder.high_throughput = ht;
            encoder.multi_component_transform = true;
            encoder.num_decomp_levels = 1;
            encoder.preview_layers = vec![3];
            encoder.packet_headers = headers;
            let mut data = Vec::new();
            encode_rgb(&pixels, 32, 16, &encoder, &mut data).unwrap();
            let mut opts = DecodeOptions::default();
            opts.high_throughput = ht;
            let parts = tile_part_index(&data, opts).unwrap();
            let [part] = parts.as_slice() else {
                panic!("expected one tile part")
            };
            // One precinct per resolution per component. Concatenate both layers.
            let mut bins = [const { Vec::new() }; 6];
            for packet in packet_index(&data, opts).unwrap() {
                assert_eq!(packet.precinct, 0);
                let id = usize::from(packet.component) + 3 * usize::from(packet.resolution);
                bins[id].extend_from_slice(&data[packet.range]);
            }
            let response = |ids: &[usize]| {
                let mut out = Vec::new();
                bin(&mut out, 6, 0, &data[..part.range.start]);
                bin(
                    &mut out,
                    2,
                    0,
                    &data[part.range.start + 12..part.header_end - 2],
                );
                for &id in ids {
                    bin(&mut out, 0, id as u8, &bins[id]);
                }
                out.extend([0, 1, 0]);
                out
            };
            let full = response(&[0, 1, 2, 3, 4, 5]);
            let sparse = response(&[0, 2, 3, 5]);
            let ids = &[2, 0];
            let expected = decode_components64(&data, opts, ids).unwrap();
            let crop = decode_window_components64(&data, opts, ids, 3..27, 1..12).unwrap();
            for input in [&full, &sparse] {
                assert_eq!(
                    decode_jpp_components64(0, &[input], opts, ids).unwrap(),
                    expected
                );
                assert_eq!(
                    decode_jpp_window_components64(0, &[input], opts, ids, 3..27, 1..12).unwrap(),
                    crop
                );
            }
            assert!(decode_jpp_planar64(0, &[&sparse], opts).is_err());
            for invalid in [&[][..], &[0, 0], &[3], &[1]] {
                assert!(decode_jpp_components64(0, &[&sparse], opts, invalid).is_err());
            }
            // All requested samples are present, but the last precinct lacks
            // its completion flag. A full-quality request must still fail.
            let mut unfinished = sparse.clone();
            let last = response(&[0, 2, 3]).len() - 3;
            unfinished[last] &= !0x10;
            assert!(decode_jpp_components64(0, &[&unfinished], opts, ids).is_err());
            assert!(
                decode_jpp_window_components64(0, &[&sparse], opts, ids, 3..33, 1..12).is_err()
            );
            let low = response(&[0, 2]);
            assert!(decode_jpp_components64(0, &[&low], opts, ids).is_err());
            let mut reduced = opts;
            reduced.reduce = 1;
            assert_eq!(
                decode_jpp_components64(0, &[&low], reduced, ids).unwrap(),
                decode_components64(&data, reduced, ids).unwrap()
            );
        }
    }
}
