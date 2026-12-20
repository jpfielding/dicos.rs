#![cfg(feature = "encode")]
//! Compare PPM/PPT packet locations with independent inline encodings.
use jpeg2k::{
    decode_planar, encode_jp2_planar, index_jp2, packet_index, tile_part_index, ComponentPlane,
    Jp2ColorSpace, Jpeg2kOptions, PacketHeaders, PlanarImage, ProgressionOrder, TileParts,
};
use std::{fs, process::Command};

fn word(b: &[u8]) -> usize {
    u32::from_be_bytes(b[..4].try_into().unwrap()) as usize
}

fn payload<'a>(mut boxes: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    loop {
        let (current, rest) = boxes.split_at(word(boxes));
        if &current[4..8] == kind {
            return &current[8..];
        }
        boxes = rest;
    }
}

#[test]
fn packed_packet_and_header_tables() {
    let image = PlanarImage {
        width: 64,
        height: 32,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 64,
            height: 32,
            precision: 8,
            signed: false,
            sampling: (1, 1),
            samples: (0..2048)
                .map(|i| {
                    if i % 64 < 32 {
                        128
                    } else {
                        (i * 17 + i / 64) % 256
                    }
                })
                .collect(),
        }],
    };
    for sop in [false, true] {
        let encode = |packet_headers, tile_parts| {
            let mut opts = Jpeg2kOptions::default();
            opts.tile_width = 32;
            opts.tile_height = 32;
            opts.num_decomp_levels = 2;
            opts.progression = ProgressionOrder::Rpcl;
            opts.preview_layers = vec![2];
            opts.tile_parts = tile_parts;
            opts.packet_headers = packet_headers;
            opts.sop = sop;
            opts.eph = true;
            let mut file = Vec::new();
            encode_jp2_planar(&image, Jp2ColorSpace::Gray, &opts, &mut file).unwrap();
            file
        };
        let inline = encode(PacketHeaders::Inline, TileParts::Resolution);
        let reference = packet_index(&inline, Default::default()).unwrap();
        assert_eq!(reference.len(), 12);
        for mode in [PacketHeaders::Main, PacketHeaders::TilePart] {
            let input = encode(mode, TileParts::Resolution);
            let indexed = index_jp2(&input, Default::default()).unwrap();
            assert_eq!(decode_planar(&indexed, Default::default()).unwrap(), image);
            let stream = payload(&indexed, b"jp2c");
            assert_eq!(stream, payload(&input, b"jp2c"));
            let soc = stream.as_ptr() as usize - indexed.as_ptr() as usize;
            let cidx = payload(&indexed, b"cidx");
            let entry = |kind, i| {
                let faix = payload(payload(cidx, kind), b"faix");
                assert_eq!(faix[0], 0);
                assert_eq!((word(&faix[1..]), word(&faix[5..])), (6, 2));
                let row = &faix[9 + 8 * i..];
                let start = soc + word(row);
                start..start + word(&row[4..])
            };
            let packets = packet_index(&indexed, Default::default()).unwrap();
            let parts = tile_part_index(&indexed, Default::default()).unwrap();
            assert_eq!(parts.len(), 6);
            assert_eq!(packets.len(), reference.len());
            for (i, (p, r)) in packets.iter().zip(&reference).enumerate() {
                let part = &parts[i / 2];
                let header = p.packed_header.clone().unwrap();
                assert_eq!(
                    (p.tile, p.resolution, p.layer),
                    (r.tile, r.resolution, r.layer)
                );
                let skip = if sop { 6 } else { 0 };
                assert_eq!(
                    &indexed[header.clone()],
                    &inline[r.range.start + skip..r.header_end]
                );
                assert_eq!(
                    &indexed[p.header_end..p.range.end],
                    &inline[r.header_end..r.range.end]
                );
                assert_eq!(p.header_end, p.range.start + skip);
                assert!(part.header_end <= p.range.start && p.range.end <= part.range.end);
                assert_eq!(entry(b"phix", i), header);
                assert_eq!(entry(b"ppix", i), p.header_end..p.range.end);
                if mode == PacketHeaders::Main {
                    assert!(header.end <= parts[0].range.start);
                } else {
                    assert!(header.start >= part.range.start && header.end <= part.header_end);
                }
            }
            if sop && std::env::var_os("DICOS_INTEROP").is_some() {
                let dir = std::env::temp_dir().join(format!("packed_index_{}", std::process::id()));
                fs::create_dir(&dir).unwrap();
                // OpenJPEG 2.5.4 rejects Zppt restarting at zero on a second
                // tile-part. Keep multipart PPT coverage above, and use a
                // single part per tile for the independent PPT pixel check.
                let peer_input = if mode == PacketHeaders::TilePart {
                    index_jp2(&encode(mode, TileParts::Single), Default::default()).unwrap()
                } else {
                    indexed
                };
                fs::write(dir.join("in.jp2"), peer_input).unwrap();
                if let Some(reader) = std::env::var_os("DICOS_OPENJPIP_READER") {
                    let parsed = Command::new(reader)
                        .arg(dir.join("in.jp2"))
                        .output()
                        .unwrap();
                    assert!(
                        parsed.status.success(),
                        "{}",
                        String::from_utf8_lossy(&parsed.stderr)
                    );
                }
                let out = Command::new("opj_decompress")
                    .current_dir(&dir)
                    .args(["-i", "in.jp2", "-o", "out.pgx"])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{out:?}");
                let bytes = fs::read(dir.join("out_0.pgx")).unwrap();
                assert!(bytes
                    .strip_prefix(b"PG ML + 8 64 32\n")
                    .unwrap()
                    .iter()
                    .copied()
                    .map(u16::from)
                    .eq(image.components[0].samples.iter().copied()));
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }
}
