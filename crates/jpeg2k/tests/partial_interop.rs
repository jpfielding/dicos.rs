use jpeg2k::{decode_partial_planar64, decode_planar64, packet_index, DecodeOptions};
use std::{fs, num::NonZeroU16, process::Command};

#[test]
fn openjpeg_jp2_prefixes() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_partial_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |tool: &str, args: &[&str]| {
        let output = Command::new(tool)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{tool}: {output:?}");
    };
    let mut pgm = b"P5\n64 64\n255\n".to_vec();
    pgm.extend((0..4096u32).map(|i| (i * i + 91 * i) as u8));
    fs::write(dir.join("input.pgm"), &pgm).unwrap();
    run(
        "opj_compress",
        &["-i", "input.pgm", "-o", "image.jp2", "-r", "8,1", "-n", "3"],
    );
    run("opj_decompress", &["-i", "image.jp2", "-o", "full.raw"]);
    run(
        "opj_decompress",
        &["-i", "image.jp2", "-o", "first.raw", "-l", "1"],
    );
    let data = fs::read(dir.join("image.jp2")).unwrap();
    let full = fs::read(dir.join("full.raw")).unwrap();
    let first = fs::read(dir.join("first.raw")).unwrap();
    run(
        "opj_compress",
        &[
            "-i",
            "input.pgm",
            "-o",
            "tiles.jp2",
            "-t",
            "32,32",
            "-n",
            "3",
        ],
    );
    run(
        "opj_decompress",
        &["-i", "tiles.jp2", "-o", "crop.raw", "-d", "13,5,49,27"],
    );
    let tiled = fs::read(dir.join("tiles.jp2")).unwrap();
    let crop = fs::read(dir.join("crop.raw")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    check_tiled_window(&tiled, &crop);
    assert_eq!(full, &pgm[pgm.len() - 4096..]);
    assert_ne!(first, full);
    let end = packet_index(&data, Default::default())
        .unwrap()
        .iter()
        .filter(|p| p.layer == 0)
        .map(|p| p.range.end)
        .max()
        .unwrap();
    let mut preview = DecodeOptions::default();
    preview.max_layers = NonZeroU16::new(1);
    assert!(decode_partial_planar64(&data[..end - 1], preview).is_err());
    assert!(decode_partial_planar64(&data[..end], Default::default()).is_err());
    let soc = data.windows(4).position(|w| w == b"jp2c").unwrap() + 4;
    for (prefix, options, reference) in [
        (&data[..data.len() - 2], DecodeOptions::default(), full),
        (&data[..end], preview, first),
    ] {
        assert!(decode_planar64(prefix, options).is_err());
        let image = decode_partial_planar64(&prefix[soc..], options).unwrap();
        assert_eq!(
            (image.width, image.height, image.components.len()),
            (64, 64, 1)
        );
        assert!(image.components[0]
            .samples
            .iter()
            .copied()
            .eq(reference.into_iter().map(u64::from)));
        assert_eq!(image, decode_partial_planar64(prefix, options).unwrap());
    }
}

// This window crosses the vertical tile boundary but needs neither bottom tile.
fn check_tiled_window(tiled: &[u8], crop: &[u8]) {
    let opts = DecodeOptions::default();
    let parts = jpeg2k::tile_part_index(tiled, opts).unwrap();
    assert_eq!(parts.len(), 4);
    let decode = |end| jpeg2k::decode_partial_window64(&tiled[..end], opts, 13..49, 5..27);
    assert!(decode(parts[0].range.end).is_err());
    let prefix_end = parts[1].range.end;
    assert!(jpeg2k::decode_window64(&tiled[..prefix_end], opts, 13..49, 5..27).is_err());
    let image = decode(prefix_end).unwrap();
    assert_eq!((image.origin, image.width, image.height), ((13, 5), 36, 22));
    assert_eq!(crop.len(), 36 * 22);
    assert!(image.components[0]
        .samples
        .iter()
        .copied()
        .eq(crop.iter().copied().map(u64::from)));
}
