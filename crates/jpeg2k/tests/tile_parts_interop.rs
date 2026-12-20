#![cfg(feature = "encode")]
//! Compare packet grouping with OpenJPEG independently of layer rate control.
use jpeg2k::{encode_rgb, Jpeg2kOptions, ProgressionOrder, TileParts};
use std::{fs, process::Command};

// The small fixture fits a single PLT segment in each tile-part.
fn packet_counts(stream: &[u8]) -> Vec<usize> {
    let start = stream.windows(2).position(|m| m == [0xff, 0x90]).unwrap();
    let mut rest = &stream[start..];
    let mut counts = Vec::new();
    let total = usize::from(rest[11]);
    while rest.starts_with(&[0xff, 0x90]) {
        assert_eq!(usize::from(rest[10]), counts.len());
        assert_eq!(usize::from(rest[11]), total);
        let size = u32::from_be_bytes(rest[6..10].try_into().unwrap()) as usize;
        let (part, tail) = rest.split_at(size);
        let plt = part.windows(2).position(|m| m == [0xff, 0x58]).unwrap();
        let len = usize::from(u16::from_be_bytes([part[plt + 2], part[plt + 3]]));
        counts.push(
            part[plt + 5..plt + 2 + len]
                .iter()
                .filter(|&&b| b < 128)
                .count(),
        );
        rest = tail;
    }
    assert_eq!(rest, &[0xff, 0xd9]);
    assert_eq!(counts.len(), total);
    counts
}

#[test]
fn openjpeg_tile_parts() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_tile_parts_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let result = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{name} {args:?}: {result:?}");
    };
    let pixels: Vec<[u16; 3]> = (0..35 * 29)
        .map(|i| [i % 256, (i * 7) % 256, (i * 31) % 256])
        .collect();
    let mut ppm = b"P6\n35 29\n255\n".to_vec();
    ppm.extend(pixels.iter().flatten().map(|&v| v as u8));
    fs::write(dir.join("source.ppm"), ppm).unwrap();
    let expected: Vec<u8> = (0..3)
        .flat_map(|c| pixels.iter().map(move |p| p[c] as u8))
        .collect();
    use ProgressionOrder::*;
    for (order, progression) in [
        ("LRCP", Lrcp),
        ("RLCP", Rlcp),
        ("RPCL", Rpcl),
        ("PCRL", Pcrl),
        ("CPRL", Cprl),
    ] {
        for (split, tile_parts) in [
            ("R", TileParts::Resolution),
            ("L", TileParts::Layer),
            ("C", TileParts::Component),
            ("P", TileParts::Position),
        ] {
            let mut args = vec![
                "-i",
                "source.ppm",
                "-o",
                "ref.j2k",
                "-n",
                "3",
                "-r",
                "8,1",
                "-p",
                order,
                "-TP",
                split,
                "-PLT",
            ];
            // OpenJPEG accepts P even though its help only lists R, L and C.
            // Match six reference-grid positions across all three resolutions.
            let position = tile_parts == TileParts::Position;
            if position {
                args.extend(["-c", "[16,16],[8,8],[4,4]"]);
            }
            run("opj_compress", &args);
            let mut opts = Jpeg2kOptions::default();
            opts.precision = 8;
            opts.num_decomp_levels = 2;
            opts.preview_layers = vec![3];
            opts.progression = progression;
            opts.tile_parts = tile_parts;
            opts.plt = true;
            if position {
                opts.precinct_exponents = vec![(2, 2), (3, 3), (4, 4)];
            }
            let mut stream = Vec::new();
            encode_rgb(&pixels, 35, 29, &opts, &mut stream).unwrap();
            let reference = fs::read(dir.join("ref.j2k")).unwrap();
            assert_eq!(
                jpeg2k::decode_rgb(&reference, 35, 29, Default::default()).unwrap(),
                pixels,
                "OpenJPEG input {order} {split}"
            );
            let counts = packet_counts(&stream);
            assert_eq!(
                counts.iter().sum::<usize>(),
                3 * 3 * 2 * if position { 6 } else { 1 }
            );
            assert_eq!(counts, packet_counts(&reference), "{order} {split}");
            fs::write(dir.join("rust.j2k"), stream).unwrap();
            run("opj_decompress", &["-i", "rust.j2k", "-o", "output.raw"]);
            assert_eq!(
                fs::read(dir.join("output.raw")).unwrap(),
                expected,
                "{order} {split}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
