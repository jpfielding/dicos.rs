//! Verify packet boundaries against OpenJPEG's SOP, EPH and SOT markers.
use jpeg2k::{index_jp2, read_jp2_index};
use std::{fs, process::Command};

#[test]
fn openjpeg_packet_boundaries() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("jpip_read_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let pixels: Vec<u8> = (0..67 * 39).map(|i| (i * 73 + i / 67) as u8).collect();
    fs::write(
        dir.join("gray.pgm"),
        [b"P5\n67 39\n255\n".as_slice(), &pixels].concat(),
    )
    .unwrap();
    let result = Command::new("opj_compress")
        .current_dir(&dir)
        .args([
            "-i",
            "gray.pgm",
            "-o",
            "gray.jp2",
            "-n",
            "3",
            "-t",
            "35,21",
            "-p",
            "RPCL",
            "-SOP",
            "-EPH",
            "-r",
            "8,1",
            "-c",
            "[16,16],[8,8],[4,4]",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let original = fs::read(dir.join("gray.jp2")).unwrap();
    let indexed = index_jp2(&original, Default::default()).unwrap();
    fs::write(dir.join("indexed.jp2"), &indexed).unwrap();
    if let Some(reader) = std::env::var_os("DICOS_OPENJPIP_READER") {
        let result = Command::new(reader)
            .arg(dir.join("indexed.jp2"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let result = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "indexed.jp2", "-o", "output.pgx"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let decoded = fs::read(dir.join("output_0.pgx")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(decoded.strip_prefix(b"PG ML + 8 67 39\n").unwrap(), pixels);
    let index = read_jp2_index(&indexed).unwrap();
    index.verify_packets(Default::default()).unwrap();
    let stream = index.codestream();
    let first = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    assert!(std::ptr::eq(index.main_header(), &stream[..first]));
    let mut total = 0;
    for (start, _) in stream
        .windows(2)
        .enumerate()
        .filter(|(_, v)| *v == [255, 144])
    {
        let tile = u16::from_be_bytes(stream[start + 4..start + 6].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(stream[start + 6..start + 10].try_into().unwrap()) as usize;
        let part = &stream[start..start + len];
        let sod_end = part.windows(2).position(|v| v == [255, 147]).unwrap() + 2;
        let header = index.tile_part_header(tile, 0).unwrap().unwrap();
        assert!(std::ptr::eq(header, &part[..sod_end]));
        let payload = &part[sod_end..];
        let offsets: Vec<_> = payload
            .windows(2)
            .enumerate()
            .filter_map(|(i, v)| (v == [255, 145]).then_some(i))
            .collect();
        assert!(offsets.len() > 6);
        let mut seen = vec![false; offsets.len()];
        for ordinal in 0..offsets.len() {
            let packet = index.packet(0, tile, ordinal).unwrap().unwrap();
            let sequence = u16::from_be_bytes(packet[4..6].try_into().unwrap()) as usize;
            assert!(!std::mem::replace(&mut seen[sequence], true));
            let end = offsets.get(sequence + 1).copied().unwrap_or(payload.len());
            let expected = &payload[offsets[sequence]..end];
            assert!(std::ptr::eq(packet, expected));
            let eph = expected.windows(2).position(|v| v == [255, 146]).unwrap();
            let header = index.packet_header(0, tile, ordinal).unwrap().unwrap();
            assert!(std::ptr::eq(header, &expected[..eph + 2]));
        }
        total += offsets.len();
    }
    assert_eq!(total, 144);
}
