#![cfg(feature = "htj2k")]
use jpeg2k::{decode_components64, decode_planar64, DecodeOptions};
use std::{env, fs, path::PathBuf, process::Command};

// OpenJPEG 2.5.4 supports these raw ISO HT sets. Request only the first
// component of p0_13 (ROI elsewhere) and the first layer of p0_16.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert and opj_decompress"]
fn openjpeg_ht_sets() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let dir = env::temp_dir().join(format!("dicos_ht_sets_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (p, id, b) in [
        (0, 1, 11),
        (0, 9, 11),
        (0, 11, 10),
        (0, 12, 11),
        (0, 13, 11),
        (0, 14, 11),
        (0, 16, 11),
        (1, 4, 9),
        (1, 5, 11),
        (1, 6, 11),
        (1, 7, 11),
    ] {
        let name = format!("ds{p}_ht_{id:02}_b{b}");
        let file = root.join(format!(
            "htj2k_bsets_profile{p}/p{p}_{id:02}_bset/{name}.j2k"
        ));
        let data = fs::read(&file).unwrap();
        let mut opts = DecodeOptions::default();
        opts.high_throughput = true;
        let mut cmd = Command::new("opj_decompress");
        cmd.arg("-i")
            .arg(&file)
            .arg("-o")
            .arg(dir.join(format!("{name}.pgx")));
        if id == 16 {
            opts.max_layers = std::num::NonZero::new(1);
            cmd.args(["-l", "1"]);
        }
        let image = if id == 13 {
            cmd.args(["-c", "0"]);
            decode_components64(&data, opts, &[0])
        } else {
            decode_planar64(&data, opts)
        }
        .unwrap();
        let result = cmd.output().unwrap();
        assert!(result.status.success(), "{name}: {result:?}");
        for (c, plane) in image.components.iter().enumerate() {
            let pgx = fs::read(dir.join(format!("{name}_{c}.pgx"))).unwrap();
            let header = format!(
                "PG ML + {} {} {}\n",
                plane.precision, plane.width, plane.height
            );
            assert!(
                !plane.signed && pgx.starts_with(header.as_bytes()),
                "{name} {c} {header}"
            );
            let size = usize::from(plane.precision.div_ceil(8));
            let pixels = &pgx[header.len()..];
            assert_eq!(pixels.len(), plane.samples.len() * size);
            let peak = pixels
                .chunks_exact(size)
                .zip(&plane.samples)
                .map(|(s, &v)| {
                    s.iter()
                        .fold(0u64, |n, &b| (n << 8) | u64::from(b))
                        .abs_diff(v)
                })
                .max()
                .unwrap();
            assert_eq!(peak, 0, "{name} plane {c}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// OpenJPEG rejects the full lower-budget stream. Component 1 at these
// reductions remains at the unsigned midpoint through layer four. This
// checks selective decoding and level shifting only, not textured detail.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert and opj_decompress"]
fn openjpeg_lower_budget_component_previews() {
    let file = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap())
        .join("htj2k_bsets_profile0/p0_05_bset/ds0_ht_05_b11.j2k");
    let data = fs::read(&file).unwrap();
    let dir = env::temp_dir().join(format!("ht_component_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for reduce in [2, 3] {
        for layers in 1..=4 {
            let mut opts = DecodeOptions::default();
            opts.high_throughput = true;
            opts.reduce = reduce;
            opts.max_layers = std::num::NonZero::new(layers);
            let image = decode_components64(&data, opts, &[1]).unwrap();
            let plane = &image.components[0];
            assert_eq!((plane.precision, plane.signed), (8, false));
            let result = Command::new("opj_decompress")
                .arg("-i")
                .arg(&file)
                .arg("-o")
                .arg(dir.join("preview.pgx"))
                .args([
                    "-c",
                    "1",
                    "-r",
                    &reduce.to_string(),
                    "-l",
                    &layers.to_string(),
                ])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let path = dir.join("preview_0.pgx");
            let pgx = fs::read(&path).unwrap();
            fs::remove_file(path).unwrap();
            let header = format!("PG ML + 8 {} {}\n", plane.width, plane.height);
            let pixels = pgx.strip_prefix(header.as_bytes()).unwrap();
            assert_eq!(pixels.len(), plane.samples.len());
            assert!(pixels.iter().all(|&v| v == 128));
            assert!(pixels
                .iter()
                .copied()
                .map(u64::from)
                .eq(plane.samples.iter().copied()));
        }
    }
    fs::remove_dir(dir).unwrap();
}
