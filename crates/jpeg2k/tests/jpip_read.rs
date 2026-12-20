#![cfg(feature = "encode")]
//! Compare JPIP fragment lookups with an independent walk of the packet headers.
use jpeg2k::{
    encode_jp2_planar, encode_tpix, index_jp2, packet_index, read_jp2_index, ComponentPlane,
    Jp2ColorSpace, Jpeg2kOptions, PacketHeaders, PlanarImage, ProgressionOrder,
};

fn fixture(headers: PacketHeaders) -> Vec<u8> {
    let image = PlanarImage {
        width: 41,
        height: 32,
        origin: (0, 0),
        components: (0..3)
            .map(|c| ComponentPlane {
                width: 41,
                height: 32,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                // The last component produces real zero-length packed packet bodies.
                samples: if c == 2 {
                    vec![128; 41 * 32]
                } else {
                    (0..41 * 32).map(|i| (i * 13 + c * 67) % 256).collect()
                },
            })
            .collect(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 32;
    opts.tile_height = 32;
    opts.num_decomp_levels = 2;
    opts.precinct_exponents = vec![(4, 4); 3];
    opts.preview_layers = vec![4];
    opts.progression = ProgressionOrder::Lrcp;
    opts.packet_headers = headers;
    opts.tile_parts = jpeg2k::TileParts::Layer;
    opts.multi_component_transform = false;
    opts.sop = true;
    opts.eph = true;
    let mut file = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Srgb, &opts, &mut file).unwrap();
    index_jp2(&file, Default::default()).unwrap()
}

#[test]
fn borrowed_packet_ranges_match_codestream() {
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        let file = fixture(mode);
        let index = read_jp2_index(&file).unwrap();
        assert_eq!(
            index.tile_index(),
            encode_tpix(&file, Default::default()).unwrap()
        );
        let stream = index.codestream();
        assert!(stream.starts_with(&[255, 79]) && stream.ends_with(&[255, 217]));
        index.verify_packets(Default::default()).unwrap();
        let parts = jpeg2k::tile_part_index(stream, Default::default()).unwrap();
        assert_eq!(parts.len(), 4);
        assert!(std::ptr::eq(
            index.main_header(),
            &stream[..parts[0].range.start]
        ));
        for part in parts {
            let header = index
                .tile_part_header(part.tile.into(), part.part.into())
                .unwrap()
                .unwrap();
            assert!(header.starts_with(&[255, 144]) && header.ends_with(&[255, 147]));
            assert!(std::ptr::eq(
                header,
                &stream[part.range.start..part.header_end]
            ));
            let bytes = index
                .tile_part(part.tile.into(), part.part.into())
                .unwrap()
                .unwrap();
            assert!(std::ptr::eq(bytes, &stream[part.range]));
        }
        assert!(index.tile_part_header(0, 2).unwrap().is_none());
        assert!(index.tile_part_header(usize::MAX, 0).unwrap().is_none());
        assert!(index.tile_part(0, usize::MAX).unwrap().is_none());
        let mut packets = packet_index(stream, Default::default()).unwrap();
        packets.sort_unstable_by_key(|p| (p.component, p.tile, p.resolution, p.precinct, p.layer));
        let mut counts = [[0; 2]; 3];
        let mut empty = false;
        for p in packets {
            let c = usize::from(p.component);
            let t = usize::from(p.tile);
            let ordinal = counts[c][t];
            counts[c][t] += 1;
            let (header, packet) = if let Some(header) = p.packed_header {
                (header, p.header_end..p.range.end)
            } else {
                (p.range.start..p.header_end, p.range)
            };
            let actual = index.packet(c, t, ordinal).unwrap().unwrap();
            let actual_header = index.packet_header(c, t, ordinal).unwrap().unwrap();
            assert!(std::ptr::eq(actual, &stream[packet]));
            assert!(std::ptr::eq(actual_header, &stream[header]));
            empty |= actual.is_empty();
        }
        assert_eq!(empty, mode != PacketHeaders::Inline);
        for (c, [full, edge]) in counts.into_iter().enumerate() {
            assert!(full > edge && edge > 0);
            for padding in edge..full {
                assert!(index.packet(c, 1, padding).unwrap().is_none());
                assert!(index.packet_header(c, 1, padding).unwrap().is_none());
            }
        }
        for (c, t, n) in [(usize::MAX, 0, 0), (0, usize::MAX, 0), (0, 0, usize::MAX)] {
            assert!(index.packet(c, t, n).unwrap().is_none());
            assert!(index.packet_header(c, t, n).unwrap().is_none());
        }
    }
}

#[test]
fn reject_broken_file_pointers() {
    let file = fixture(PacketHeaders::Inline);
    for end in [0, 12, file.len() / 2, file.len() - 1] {
        assert!(read_jp2_index(&file[..end]).is_err());
    }
    for (kind, offset) in [
        (b"iptr", 8),
        (b"iptr", 16),
        (b"cptr", 12),
        (b"cptr", 20),
        (b"prxy", 8),
        (b"prxy", 25),
    ] {
        let mut damaged = file.clone();
        let at = file.windows(4).position(|w| w == kind).unwrap() - 4 + offset;
        damaged[at..at + 8].fill(255);
        assert!(read_jp2_index(&damaged).is_err(), "{kind:?} + {offset}");
    }
}

fn first_array(file: &[u8], headers: bool) -> usize {
    let index = read_jp2_index(file).unwrap();
    let table = if headers {
        index.packet_header_index().unwrap()
    } else {
        index.packet_index()
    };
    // The three manifest entries precede the first narrow FAIX.
    let first = table.as_ptr() as usize - file.as_ptr() as usize + 8 + 8 + 3 * 8;
    assert_eq!(&file[first + 4..first + 9], b"faix\0");
    first
}

#[test]
fn reject_stale_in_bounds_fragment_offsets() {
    for mode in [
        PacketHeaders::Inline,
        PacketHeaders::Main,
        PacketHeaders::TilePart,
    ] {
        let file = fixture(mode);
        for headers in [false, true] {
            let first = first_array(&file, headers);
            let mut stale = file.clone();
            // Move the first fragment one byte earlier, preserving length and padding.
            let field = &mut stale[first + 17..first + 21];
            let offset = u32::from_be_bytes(field[..].try_into().unwrap());
            field.copy_from_slice(&(offset - 1).to_be_bytes());
            let index = read_jp2_index(&stale).unwrap();
            assert!(
                index.verify_packets(Default::default()).is_err(),
                "{mode:?} headers={headers}"
            );
        }
    }
}

#[test]
fn reject_fragment_extent_outside_codestream() {
    let file = fixture(PacketHeaders::Main);
    for headers in [false, true] {
        let first = first_array(&file, headers);
        for field in [9, 13, 17, 21] {
            let mut damaged = file.clone();
            damaged[first + field..first + field + 4].fill(255);
            assert!(
                read_jp2_index(&damaged).is_err(),
                "header={headers}, field={field}"
            );
        }
    }
}

#[test]
fn tile_header_index_cannot_reference_another_tiles_sot() {
    let mut file = fixture(PacketHeaders::TilePart);
    let index = read_jp2_index(&file).unwrap();
    let other = index.tile_part_header(1, 0).unwrap().unwrap();
    let offset = other.as_ptr() as usize - index.codestream().as_ptr() as usize + 2;
    // THIX contains an 8-byte header and a two-entry MANF before tile zero.
    let thix = file.windows(4).rposition(|w| w == b"thix").unwrap() - 4;
    let mhix = thix + 8 + 8 + 2 * 8;
    assert_eq!(&file[mhix + 4..mhix + 8], b"mhix");
    let first = mhix + 16;
    assert_eq!(&file[first..first + 2], &[255, 144]);
    file[first + 4..first + 12].copy_from_slice(&(offset as u64).to_be_bytes());
    assert!(read_jp2_index(&file).is_err());
}

#[test]
fn optional_indexes_can_be_absent() {
    let mut file = fixture(PacketHeaders::Main);
    let original = read_jp2_index(&file).unwrap();
    let expected = original.tile_part_header(1, 1).unwrap().unwrap().to_vec();
    // Hide both boxes and their manifest entries without shifting file offsets.
    for kind in [b"thix", b"phix"] {
        let positions: Vec<_> = file
            .windows(4)
            .enumerate()
            .filter_map(|(i, v)| (v == kind).then_some(i))
            .collect();
        assert_eq!(positions.len(), 2);
        for pos in positions {
            file[pos..pos + 4].copy_from_slice(b"free");
        }
    }
    let index = read_jp2_index(&file).unwrap();
    assert_eq!(index.tile_part_header(1, 1).unwrap().unwrap(), expected);
    assert!(index.packet_header(0, 0, 0).unwrap().is_none());
    index.verify_packets(Default::default()).unwrap();
}
