#![cfg(feature = "encode")]
//! Walk the emitted boxes and packet delimiters without using the index reader.
use jpeg2k::{
    encode_jp2_planar, index_jp2, ComponentPlane, Jp2ColorSpace, Jpeg2kOptions, PlanarImage,
    ProgressionOrder,
};
use std::{fs, process::Command};

fn fixture() -> (PlanarImage, Vec<u8>) {
    let image = PlanarImage {
        width: 64,
        height: 32,
        origin: (0, 0),
        components: (0..3)
            .map(|c| ComponentPlane {
                width: 64,
                height: 32,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: (0..2048).map(|i| (i * 13 + c * 67) % 256).collect(),
            })
            .collect(),
    };
    let mut opts = Jpeg2kOptions::default();
    opts.tile_width = 32;
    opts.tile_height = 32;
    opts.num_decomp_levels = 2;
    opts.progression = ProgressionOrder::Rpcl;
    opts.sop = true;
    opts.eph = true;
    let mut file = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Srgb, &opts, &mut file).unwrap();
    (image, file)
}

fn word(data: &[u8]) -> usize {
    usize::try_from(data.iter().fold(0u64, |n, &b| (n << 8) | u64::from(b))).unwrap()
}

fn children(mut data: &[u8]) -> Vec<&[u8]> {
    let mut boxes = Vec::new();
    while !data.is_empty() {
        let n = word(&data[..4]);
        assert!(n >= 8);
        boxes.push(&data[..n]);
        data = &data[n..];
    }
    boxes
}

fn find<'a>(data: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    let boxes = children(data);
    let mut matches = boxes.into_iter().filter(|b| &b[4..8] == kind);
    let result = matches.next().unwrap();
    assert!(matches.next().is_none());
    result
}

fn manifested(data: &[u8]) -> Vec<&[u8]> {
    let mut boxes = children(data);
    let manifest = boxes.remove(0);
    assert_eq!(&manifest[4..8], b"manf");
    assert_eq!(manifest.len(), 8 + 8 * boxes.len());
    for (h, b) in manifest[8..].chunks_exact(8).zip(&boxes) {
        assert_eq!(h, &b[..8]);
    }
    boxes
}

fn fragments(b: &[u8], columns: usize) -> Vec<(usize, usize)> {
    assert_eq!(&b[4..8], b"faix");
    let size = if b[8] & 1 == 0 { 4 } else { 8 };
    assert_eq!(word(&b[9..9 + size]), columns);
    assert_eq!(word(&b[9 + size..9 + 2 * size]), 2);
    let stride = 2 * size + if b[8] & 2 == 0 { 0 } else { 4 };
    let entries = &b[9 + 2 * size..];
    assert_eq!(entries.len(), 2 * columns * stride);
    entries
        .chunks_exact(stride)
        .map(|e| (word(&e[..size]), word(&e[size..2 * size])))
        .collect()
}

#[test]
fn file_and_packet_offsets() {
    let (image, original) = fixture();
    let indexed = index_jp2(&original, Default::default()).unwrap();
    let file = &indexed[..];
    let offset = |b: &[u8]| b.as_ptr() as usize - file.as_ptr() as usize;
    let iptr = find(file, b"iptr");
    let fidx = find(file, b"fidx");
    let cidx = find(file, b"cidx");
    let jp2c = find(file, b"jp2c");
    assert_eq!(jp2c, find(&original, b"jp2c"));
    assert_eq!(offset(iptr) + iptr.len(), offset(jp2c));
    assert_eq!(word(&iptr[8..16]), offset(fidx));
    assert_eq!(word(&iptr[16..]), fidx.len());
    let proxy = find(&fidx[8..], b"prxy");
    assert_eq!(word(&proxy[8..16]), offset(jp2c));
    assert_eq!(&proxy[16..24], &jp2c[..8]);
    assert_eq!(proxy[24], 1);
    assert_eq!(word(&proxy[25..33]), offset(cidx));
    assert_eq!(&proxy[33..], &cidx[..8]);
    let stream = &jp2c[8..];
    let cptr = find(&cidx[8..], b"cptr");
    assert_eq!(&cptr[8..12], &[0; 4]);
    assert_eq!(word(&cptr[12..20]), offset(stream));
    assert_eq!(word(&cptr[20..28]), stream.len());
    let boxes = &cidx[8 + cptr.len()..];
    assert_eq!(manifested(boxes).len(), 5);
    let main = find(boxes, b"mhix");
    let mh_len = word(&main[8..16]);
    assert_eq!(&stream[mh_len..mh_len + 2], &[255, 144]);
    for code in [81, 82] {
        let record = main[16..]
            .chunks_exact(14)
            .find(|r| r[..2] == [255, code])
            .unwrap();
        let at = word(&record[4..12]);
        assert_eq!(&stream[at - 2..at], &record[..2]);
        assert_eq!(&stream[at..at + 2], &record[12..14]);
    }
    let tiles = fragments(find(&find(boxes, b"tpix")[8..], b"faix"), 1);
    let headers = manifested(&find(boxes, b"thix")[8..]);
    assert_eq!(headers.len(), 2);
    let packets = manifested(&find(boxes, b"ppix")[8..]);
    let lengths = manifested(&find(boxes, b"phix")[8..]);
    assert_eq!((packets.len(), lengths.len()), (3, 3));
    for (t, &(start, len)) in tiles.iter().enumerate() {
        assert_eq!(word(&stream[start + 4..start + 6]), t);
        assert_eq!(word(&stream[start + 6..start + 10]), len);
        assert_eq!(&headers[t][4..8], b"mhix");
        assert_eq!(word(&headers[t][8..16]), 14);
        assert_eq!(&headers[t][16..18], &[255, 144]);
        assert_eq!(word(&headers[t][20..28]), start + 2);
        assert_eq!(word(&headers[t][28..30]), 10);
        let mut pos = start + 14;
        assert_eq!(&stream[pos - 2..pos], &[255, 147]);
        // One precinct per resolution. RPCL visits the three components in order.
        for resolution in 0..3 {
            for c in 0..3 {
                let entry = t * 3 + resolution;
                let (packet, size) = fragments(packets[c], 3)[entry];
                let (header, header_len) = fragments(lengths[c], 3)[entry];
                assert_eq!((packet, header), (pos, pos));
                assert_eq!(&stream[pos..pos + 4], &[255, 145, 0, 4]);
                assert!(header_len <= size);
                assert_eq!(&stream[pos + header_len - 2..pos + header_len], &[255, 146]);
                pos += size;
            }
        }
        assert_eq!(pos, start + len);
    }
    assert_eq!(
        jpeg2k::decode_planar(file, Default::default()).unwrap(),
        image
    );
    assert!(index_jp2(file, Default::default()).is_err());
    assert!(index_jp2(stream, Default::default()).is_err());
}

#[test]
fn length_to_eof_and_truncation() {
    let (_, mut file) = fixture();
    let jp2c = find(&file, b"jp2c").to_vec();
    let start = file.len() - jp2c.len();
    file[start..start + 4].fill(0);
    let indexed = index_jp2(&file, Default::default()).unwrap();
    assert_eq!(find(&indexed, b"jp2c"), jp2c);
    file.pop();
    assert!(index_jp2(&file, Default::default()).is_err());
}

#[test]
fn openjpeg_reads_indexed_jp2() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let (image, file) = fixture();
    let dir = std::env::temp_dir().join(format!("jpip_file_index_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("in.jp2"),
        index_jp2(&file, Default::default()).unwrap(),
    )
    .unwrap();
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
    let output = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "in.jp2", "-o", "out.pgx"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for (i, plane) in image.components.iter().enumerate() {
        let data = fs::read(dir.join(format!("out_{i}.pgx"))).unwrap();
        let raw = data.strip_prefix(b"PG ML + 8 64 32\n").unwrap();
        assert!(raw
            .iter()
            .copied()
            .map(u16::from)
            .eq(plane.samples.iter().copied()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ancillary_boxes_survive_and_existing_index_boxes_are_rejected() {
    let (_, mut file) = fixture();
    let tail = b"\0\0\0\x10freeiptrcidx";
    file.extend(tail);
    let indexed = index_jp2(&file, Default::default()).unwrap();
    assert_eq!(find(&indexed, b"free"), tail);
    for kind in [b"iptr", b"fidx", b"cidx"] {
        let mut duplicate = file.clone();
        duplicate.extend(24_u32.to_be_bytes());
        duplicate.extend(kind);
        duplicate.extend([0; 16]);
        assert!(index_jp2(&duplicate, Default::default()).is_err());
    }
}
