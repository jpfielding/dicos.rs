//! Compare tile indices and reduced, clipped tile bounds against OpenJPEG.
use jpeg2k::{decode_tile64, DecodeOptions};
use std::{fs, process::Command};

#[test]
fn openjpeg_tiles_with_offset_grid() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_j2k_tiles_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let result = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{name} {args:?}: {result:?}");
    };
    let mut pgm = b"P5\n37 35\n255\n".to_vec();
    pgm.extend((0..37 * 35).map(|i| (i * 13 + i / 37 * 7) as u8));
    fs::write(dir.join("source.pgm"), pgm).unwrap();
    run(
        "opj_compress",
        &[
            "-i",
            "source.pgm",
            "-o",
            "source.j2k",
            "-n",
            "2",
            "-t",
            "16,16",
            "-d",
            "5,7",
            "-T",
            "2,3",
        ],
    );
    let stream = fs::read(dir.join("source.j2k")).unwrap();
    for reduce in [0, 1] {
        let mut opts = DecodeOptions::default();
        opts.reduce = reduce;
        let scale = |v: u32| v.div_ceil(1 << reduce);
        // Tile grid starts at (2,3), image covers [5,42) x [7,42).
        let xs = [5, 18, 34, 42].map(scale);
        let ys = [7, 19, 35, 42].map(scale);
        // OpenJPEG takes absolute full-resolution coordinates. Our window
        // API takes offsets from the reduced image origin.
        run(
            "opj_decompress",
            &[
                "-i",
                "source.j2k",
                "-o",
                "window.raw",
                "-d",
                "10,12,30,32",
                "-r",
                &reduce.to_string(),
                "-threads",
                "3",
            ],
        );
        let mut threaded = opts;
        threaded.threads = std::num::NonZeroUsize::new(3);
        let window = jpeg2k::decode_window64(
            &stream,
            threaded,
            scale(10) - xs[0]..scale(30) - xs[0],
            scale(12) - ys[0]..scale(32) - ys[0],
        )
        .unwrap();
        assert_eq!(window.origin, (scale(10), scale(12)));
        let expected = fs::read(dir.join("window.raw")).unwrap();
        assert_eq!(
            window.components[0].samples,
            expected.into_iter().map(u64::from).collect::<Vec<_>>()
        );
        for index in 0..9 {
            let output = format!("{index}-{reduce}.raw");
            run(
                "opj_decompress",
                &[
                    "-i",
                    "source.j2k",
                    "-o",
                    &output,
                    "-t",
                    &index.to_string(),
                    "-r",
                    &reduce.to_string(),
                ],
            );
            let expected = fs::read(dir.join(output)).unwrap();
            let image = decode_tile64(&stream, opts, index).unwrap();
            let (x, y) = (index % 3, index / 3);
            assert_eq!(image.origin, (xs[x], ys[y]));
            assert_eq!(
                (image.width, image.height),
                (xs[x + 1] - xs[x], ys[y + 1] - ys[y])
            );
            assert_eq!(image.components.len(), 1);
            assert_eq!(
                image.components[0].samples,
                expected.into_iter().map(u64::from).collect::<Vec<_>>(),
                "tile {index}, reduction {reduce}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
