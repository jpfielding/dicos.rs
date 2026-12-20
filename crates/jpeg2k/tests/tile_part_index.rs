#![cfg(feature = "encode")]
use jpeg2k::{encode, encode_jp2_rgba, tile_part_index, DecodeOptions, Jpeg2kOptions, TileParts};
use std::{fs, process::Command};

// The fixtures have no SOPs. Walk marker lengths independently of the decoder,
// including PLT segments and the marker-like bytes inside a COM segment.
fn verify(data: &[u8], start: usize, end: usize, ht: bool, expected: &[(u16, u8)]) {
    let mut opts = DecodeOptions::default();
    opts.high_throughput = ht;
    let entries = tile_part_index(data, opts).unwrap();
    assert_eq!(entries.len(), expected.len());
    let tpix = jpeg2k::encode_tpix(data, opts).unwrap();
    let order = jpeg2k::tpix_tile_order(&tpix).unwrap();
    assert!(order.iter().copied().eq(expected.iter().map(|p| p.0)));
    let columns = u32::from_be_bytes(tpix[17..21].try_into().unwrap()) as usize;
    for entry in &entries {
        let pos = 25 + 8 * (usize::from(entry.tile) * columns + usize::from(entry.part));
        let offset = u32::from_be_bytes(tpix[pos..pos + 4].try_into().unwrap());
        let length = u32::from_be_bytes(tpix[pos + 4..pos + 8].try_into().unwrap());
        assert_eq!(start + offset as usize, entry.range.start);
        assert_eq!(length as usize, entry.range.len());
    }
    let word = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    assert_eq!(word(start), 0xff4f);
    let mut at = start + 2;
    while word(at) != 0xff90 {
        at += 2 + usize::from(word(at + 2));
    }
    for (entry, &(tile, part)) in entries.iter().zip(expected) {
        assert_eq!((entry.tile, entry.part), (tile, part));
        assert_eq!(word(at), 0xff90);
        assert_eq!(word(at + 4), tile);
        assert_eq!(data[at + 10], part);
        let size = u32::from_be_bytes(data[at + 6..at + 10].try_into().unwrap()) as usize;
        let next = if size == 0 { end - 2 } else { at + size };
        assert_eq!(entry.range, at..next);
        at += 12;
        while word(at) != 0xff93 {
            at += 2 + usize::from(word(at + 2));
        }
        assert_eq!(entry.header_end, at + 2);
        assert!(entry.header_end < next);
        at = next;
    }
    assert_eq!(at, end - 2);
    assert_eq!(word(at), 0xffd9);
}

#[test]
fn wire_order_zero_length_and_invalid_lengths() {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    options.tile_width = 8;
    options.tile_height = 8;
    options.comments = vec![jpeg2k::Comment::Binary(vec![255, 144, 255, 147])];
    let mut data = Vec::new();
    encode(&[31; 128], 16, 8, &options, &mut data).unwrap();
    let sot = data
        .windows(4)
        .position(|s| s == [255, 144, 0, 10])
        .unwrap();
    let second = sot + u32::from_be_bytes(data[sot + 6..sot + 10].try_into().unwrap()) as usize;
    let end = data.len() - 2;
    data[sot..end].rotate_left(second - sot);
    verify(&data, 0, data.len(), false, &[(1, 0), (0, 0)]);
    let last = sot + end - second;
    for bad in [1, 13, u32::MAX] {
        data[last + 6..last + 10].copy_from_slice(&bad.to_be_bytes());
        assert!(tile_part_index(&data, Default::default()).is_err());
    }
    data[last + 6..last + 10].fill(0);
    verify(&data, 0, data.len(), false, &[(1, 0), (0, 0)]);
    data.pop();
    assert!(tile_part_index(&data, Default::default()).is_err());
}

#[test]
fn container_offsets_exclude_trailing_boxes() {
    for ht in std::iter::once(false).chain(cfg!(feature = "htj2k").then_some(true)) {
        let mut options = Jpeg2kOptions::default();
        options.precision = 8;
        options.num_decomp_levels = 0;
        options.high_throughput = ht;
        options.tile_parts = TileParts::Component;
        options.plt = true;
        let mut file = Vec::new();
        encode_jp2_rgba(&[[12, 9, 41, 255]; 64], 8, 8, &options, &mut file).unwrap();
        let start = file.windows(4).position(|s| s == b"jp2c").unwrap() + 4;
        let end = file.len();
        file.extend_from_slice(b"\0\0\0\x0cfree\xff\x90\xff\x93");
        verify(&file, start, end, ht, &[(0, 0), (0, 1), (0, 2), (0, 3)]);
    }
}

#[test]
fn openjpeg_tiled_jp2() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_index_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut pgm = b"P5\n64 64\n255\n".to_vec();
    pgm.extend((0..4096).map(|i| (i * 37) as u8));
    fs::write(dir.join("in.pgm"), pgm).unwrap();
    let out = Command::new("opj_compress")
        .current_dir(&dir)
        .args([
            "-i", "in.pgm", "-o", "out.jp2", "-t", "32,32", "-n", "3", "-p", "RPCL", "-TP", "R",
            "-PLT",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let file = fs::read(dir.join("out.jp2")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let start = file.windows(4).position(|s| s == b"jp2c").unwrap() + 4;
    let expected: Vec<_> = (0..4).flat_map(|t| (0..3).map(move |p| (t, p))).collect();
    verify(&file, start, file.len(), false, &expected);
}

#[test]
fn wide_auxiliary_index_and_invalid_fragments() {
    // Two tiles, two parts in the first row and one in the second.
    let mut data = vec![];
    data.extend(113u32.to_be_bytes());
    data.extend(b"tpix");
    data.extend(105u32.to_be_bytes());
    data.extend(b"faix");
    data.push(3);
    data.extend(2u64.to_be_bytes());
    data.extend(2u64.to_be_bytes());
    let base = 1u64 << 33;
    for (offset, len, hint) in [
        (base, 14u64, 1u32),
        (base + 34, 16, 2),
        (base + 14, 20, 1),
        (0, 0, 0),
    ] {
        data.extend(offset.to_be_bytes());
        data.extend(len.to_be_bytes());
        data.extend(hint.to_be_bytes());
    }
    assert_eq!(jpeg2k::tpix_tile_order(&data).unwrap(), [0, 1, 0]);
    for (pos, value) in [(16, 4), (32, 3), (60, 33), (60, 35), (112, 1)] {
        let mut broken = data.clone();
        broken[pos] = value;
        assert!(jpeg2k::tpix_tile_order(&broken).is_err());
    }
    for n in 0..data.len() {
        assert!(jpeg2k::tpix_tile_order(&data[..n]).is_err());
    }
}
