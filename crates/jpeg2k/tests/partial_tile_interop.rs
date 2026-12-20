//! Decode exactly through the requested tile, without EOC or later tiles.
use jpeg2k::{decode_partial_tile64, decode_tile64, tile_part_index, DecodeOptions};
use std::{fs, process::Command};

#[test]
fn openjpeg_tile_prefixes() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_partial_tile_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |tool: &str, args: &[&str]| {
        let result = Command::new(tool)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{tool} {args:?}: {result:?}");
    };
    let mut pgm = b"P5\n51 47\n255\n".to_vec();
    pgm.extend((0..51 * 47).map(|i| (i * 13 + i / 51 * 7) as u8));
    fs::write(dir.join("source.pgm"), pgm).unwrap();
    run(
        "opj_compress",
        &[
            "-i",
            "source.pgm",
            "-o",
            "source.j2k",
            "-n",
            "3",
            "-t",
            "32,32",
        ],
    );
    let data = fs::read(dir.join("source.j2k")).unwrap();
    let parts = tile_part_index(&data, Default::default()).unwrap();
    assert_eq!(parts.len(), 4);
    for (index, part) in parts.iter().enumerate() {
        let prefix = &data[..part.range.end];
        fs::write(dir.join("prefix.j2k"), prefix).unwrap();
        for reduce in [0, 1] {
            let mut opts = DecodeOptions::default();
            opts.reduce = reduce;
            let name = format!("{index}-{reduce}.raw");
            run(
                "opj_decompress",
                &[
                    "-i",
                    "prefix.j2k",
                    "-o",
                    &name,
                    "-allow-partial",
                    "-t",
                    &index.to_string(),
                    "-r",
                    &reduce.to_string(),
                ],
            );
            let expected = fs::read(dir.join(name)).unwrap();
            assert!(decode_tile64(prefix, opts, index).is_err());
            let tile = decode_partial_tile64(prefix, opts, index).unwrap();
            assert_eq!(tile, decode_tile64(&data, opts, index).unwrap());
            assert_eq!(
                tile.components[0].samples,
                expected.into_iter().map(u64::from).collect::<Vec<_>>()
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
