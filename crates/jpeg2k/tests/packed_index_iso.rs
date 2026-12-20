//! The ISO profile 1 PPM and PPT streams delimit every body with SOP and
//! every relocated header with EPH. Walk the markers independently of tier 2.
use std::path::PathBuf;

fn word(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap()))
}

fn long(bytes: &[u8], at: usize) -> usize {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_packed_header_and_body_offsets() {
    let root = PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap());
    for (name, tiles, count) in [("p1_05.j2k", 225, 26472), ("p1_06.j2k", 16, 138)] {
        let bytes = std::fs::read(root.join("codestreams_profile1").join(name)).unwrap();
        let packets = jpeg2k::packet_index(&bytes, Default::default()).unwrap();
        assert_eq!(packets.len(), count, "{name}");
        let mut indexed = packets.iter();
        let mut ppm = Vec::new();
        let mut pos = 2;
        while word(&bytes, pos) != 0xff90 {
            let end = pos + 2 + word(&bytes, pos + 2);
            if word(&bytes, pos) == 0xff60 {
                // This fixture has a complete Nppm record per marker.
                assert_eq!(bytes[pos + 4] as usize, ppm.len());
                assert_eq!(pos + 9 + long(&bytes, pos + 5), end);
                ppm.push(pos + 9..end);
            }
            pos = end;
        }
        let mut ppm = ppm.into_iter();
        for _ in 0..tiles {
            assert_eq!(word(&bytes, pos), 0xff90);
            let tile = word(&bytes, pos + 4);
            let end = pos + long(&bytes, pos + 6);
            pos += 12;
            let headers = if name == "p1_05.j2k" {
                ppm.next().unwrap()
            } else {
                assert_eq!(word(&bytes, pos), 0xff61);
                let start = pos + 5;
                pos += 2 + word(&bytes, pos + 2);
                start..pos
            };
            assert_eq!(word(&bytes, pos), 0xff93);
            pos += 2;
            let mut starts: Vec<_> = bytes[pos..end]
                .windows(4)
                .enumerate()
                .filter_map(|(j, w)| (w == [255, 145, 0, 4]).then_some(pos + j))
                .collect();
            assert_eq!(starts[0], pos);
            starts.push(end);
            let mut h = headers.start;
            for pair in starts.windows(2) {
                let len = bytes[h..headers.end]
                    .windows(2)
                    .position(|w| w == [255, 146])
                    .unwrap()
                    + 2;
                let p = indexed.next().unwrap();
                assert_eq!(usize::from(p.tile), tile);
                assert_eq!(p.range, pair[0]..pair[1]);
                assert_eq!(p.header_end, pair[0] + 6);
                assert_eq!(p.packed_header, Some(h..h + len));
                h += len;
            }
            assert_eq!(h, headers.end);
            pos = end;
        }
        assert_eq!(&bytes[pos..], &[255, 217]);
        assert!(indexed.next().is_none());
        assert!(ppm.next().is_none());
    }
}
