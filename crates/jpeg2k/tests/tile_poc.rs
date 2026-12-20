#![cfg(feature = "encode")]
use jpeg2k::{
    decode, encode, packet_index, tile_part_index, Jpeg2kOptions, PacketHeaders, ProgressionChange,
    ProgressionOrder::*, TileParts,
};
use std::{fs, process::Command};

fn options() -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 1;
    opts.tile_width = 16;
    opts.tile_height = 16;
    opts.preview_layers = vec![2];
    opts.tlm = true;
    opts.plt = true;
    opts.progression = Lrcp;
    opts.progression_changes = vec![ProgressionChange {
        resolutions: 0..2,
        components: 0..1,
        layer_end: 2,
        order: Rlcp,
    }];
    opts.tile_progression_changes.insert(
        1,
        [1, 0]
            .map(|r| ProgressionChange {
                resolutions: r..r + 1,
                components: 0..1,
                layer_end: 2,
                order: Lrcp,
            })
            .to_vec(),
    );
    opts
}

fn pixels() -> Vec<u16> {
    (0..48 * 16).map(|i| (i * 37 + i / 48) % 256).collect()
}

#[test]
fn tile_header_replaces_main_progression() {
    let pixels = pixels();
    for headers in [
        PacketHeaders::Inline,
        PacketHeaders::TilePart,
        PacketHeaders::Main,
    ] {
        let mut opts = options();
        opts.packet_headers = headers;
        opts.tile_parts = TileParts::Layer;
        let mut bytes = Vec::new();
        encode(&pixels, 48, 16, &opts, &mut bytes).unwrap();
        let parts = tile_part_index(&bytes, Default::default()).unwrap();
        assert_eq!(parts.len(), 12);
        for part in parts {
            let header = &bytes[part.range.start..part.header_end];
            assert_eq!(header.windows(2).any(|m| m == [0xff, 0x5f]), part.part == 0);
        }
        let packets = packet_index(&bytes, Default::default()).unwrap();
        for tile in 0..3 {
            let order: Vec<_> = packets
                .iter()
                .filter(|p| p.tile == tile)
                .map(|p| (p.resolution, p.layer))
                .collect();
            let first = u8::from(tile == 1);
            assert_eq!(
                order,
                [(first, 0), (first, 1), (1 - first, 0), (1 - first, 1)]
            );
        }
        assert_eq!(decode(&bytes, 48, 16).unwrap().0, pixels);
    }
}

#[test]
fn invalid_tile_progressions_leave_writer_untouched() {
    let pixels = pixels();
    for case in 0..5 {
        let mut opts = options();
        let mut volumes = opts.tile_progression_changes.remove(&1).unwrap();
        match case {
            0 => volumes.clear(),
            1 => volumes.truncate(1),
            2 => volumes[0].components.end = 2,
            3 => volumes[0].layer_end = 3,
            _ => {}
        }
        opts.tile_progression_changes
            .insert(if case == 4 { 3 } else { 1 }, volumes);
        let mut bytes = vec![123];
        assert!(
            encode(&pixels, 48, 16, &opts, &mut bytes).is_err(),
            "case {case}"
        );
        assert_eq!(bytes, [123]);
    }
}

#[test]
fn openjpeg_tile_progression() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let pixels = pixels();
    let mut bytes = vec![];
    let mut opts = options();
    // OpenJPEG accepts tile-local POC but fails this fixture when a
    // conflicting main-header progression is also present.
    opts.progression_changes.clear();
    encode(&pixels, 48, 16, &opts, &mut bytes).unwrap();
    let dir = std::env::temp_dir().join(format!("dicos-tile-poc-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("test.j2k"), bytes).unwrap();
    let peer = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "test.j2k", "-o", "out.pgm"])
        .output()
        .unwrap();
    let pgm = fs::read(dir.join("out.pgm"));
    fs::remove_dir_all(dir).unwrap();
    assert!(peer.status.success(), "{peer:?}");
    let pgm = pgm.unwrap();
    assert!(pgm.ends_with(&pixels.iter().map(|&v| v as u8).collect::<Vec<_>>()));
}

#[test]
fn tile_poc_uses_siz_component_width() {
    for count in [256u16, 257] {
        let input = jpeg2k::PlanarImage {
            width: 2,
            height: 1,
            origin: (0, 0),
            components: (0..count)
                .map(|c| jpeg2k::ComponentPlane {
                    width: 2,
                    height: 1,
                    precision: 9,
                    signed: false,
                    sampling: (1, 1),
                    samples: vec![c, 511 - c],
                })
                .collect(),
        };
        let mut opts = Jpeg2kOptions::default();
        opts.tile_width = 1;
        opts.tile_height = 1;
        opts.num_decomp_levels = 0;
        opts.tile_progression_changes.insert(
            1,
            [count - 1..count, 0..count - 1]
                .map(|components| ProgressionChange {
                    resolutions: 0..1,
                    components,
                    layer_end: 1,
                    order: Cprl,
                })
                .to_vec(),
        );
        let mut bytes = Vec::new();
        jpeg2k::encode_planar(&input, &opts, &mut bytes).unwrap();
        let parts = tile_part_index(&bytes, Default::default()).unwrap();
        let first = &bytes[parts[0].range.start..parts[0].header_end];
        assert!(!first.windows(2).any(|m| m == [0xff, 0x5f]));
        let second = &bytes[parts[1].range.start..parts[1].header_end];
        let pos = second.windows(2).position(|m| m == [0xff, 0x5f]).unwrap();
        let expected: &[u8] = if count == 256 {
            &[0, 16, 0, 255, 0, 1, 1, 0, 4]
        } else {
            &[0, 20, 0, 1, 0, 0, 1, 1, 1, 1, 4]
        };
        assert!(second[pos + 2..].starts_with(expected));
        let packets = packet_index(&bytes, Default::default()).unwrap();
        assert_eq!(packets[count as usize].component, count - 1);
        assert_eq!(
            jpeg2k::decode_planar(&bytes, Default::default()).unwrap(),
            input
        );
    }
}

#[test]
fn sampling_constraint_follows_effective_tile_order() {
    let image = jpeg2k::PlanarImage {
        width: 12,
        height: 2,
        origin: (0, 0),
        components: vec![jpeg2k::ComponentPlane {
            width: 4,
            height: 2,
            precision: 8,
            signed: false,
            sampling: (3, 1),
            samples: (0..8).collect(),
        }],
    };
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 6;
    opts.tile_height = 2;
    opts.num_decomp_levels = 0;
    let volume = |order| {
        vec![ProgressionChange {
            resolutions: 0..1,
            components: 0..1,
            layer_end: 1,
            order,
        }]
    };
    opts.tile_progression_changes.insert(1, volume(Pcrl));
    let mut bytes = Vec::new();
    assert!(jpeg2k::encode_planar(&image, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
    opts.progression_changes = volume(Rpcl);
    opts.tile_progression_changes.insert(1, volume(Cprl));
    assert!(jpeg2k::encode_planar(&image, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
    opts.tile_progression_changes.insert(0, volume(Lrcp));
    jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
    assert_eq!(
        jpeg2k::decode_planar(&bytes, Default::default()).unwrap(),
        image
    );
}
