#![cfg(feature = "encode")]
//! Measure the samples reconstructed by OpenJPEG at each quality layer.
use jpeg2k::{rate, Jpeg2kOptions};
use std::{fs, process::Command};

#[test]
fn openjpeg_meets_layer_psnr_targets() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_psnr_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |program: &str, args: &[&str]| {
        let output = Command::new(program)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{program} {args:?}: {output:?}");
        output.stdout
    };
    let pixels: Vec<u16> = (0..65 * 63u32)
        .map(|i| ((i * 37 + i * i / 7 + 17 * (i / 65)) % 256) as u16)
        .collect();
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 3;
    for targets in [&[24., 36., 0.][..], &[30.]] {
        let result = rate::encode_psnr(&pixels, 65, 63, &options, targets).unwrap();
        fs::write(dir.join("image.j2k"), result.bytes).unwrap();
        let dump = String::from_utf8(run("opj_dump", &["-i", "image.j2k"])).unwrap();
        assert!(dump
            .lines()
            .any(|line| line.trim() == format!("numlayers={}", targets.len())));
        let mut previous = u64::MAX;
        for (index, &target) in targets.iter().enumerate() {
            let layer = index + 1;
            run(
                "opj_decompress",
                &[
                    "-i",
                    "image.j2k",
                    "-o",
                    "layer.raw",
                    "-l",
                    &layer.to_string(),
                ],
            );
            let decoded = fs::read(dir.join("layer.raw")).unwrap();
            assert_eq!(decoded.len(), pixels.len());
            let error: u64 = decoded
                .iter()
                .zip(&pixels)
                .map(|(&v, &p)| u64::from(p.abs_diff(u16::from(v))).pow(2))
                .sum();
            assert!(error < previous, "layer {layer} did not improve quality");
            previous = error;
            if target == 0.0 {
                assert_eq!(error, 0, "lossless layer {layer}");
            } else {
                assert_ne!(error, 0, "unexpectedly lossless layer {layer}");
                let psnr = 10.0 * (255.0 * 255.0 * pixels.len() as f64 / error as f64).log10();
                eprintln!("OpenJPEG layer {layer}, target {target} dB, measured {psnr:.3} dB");
                assert!(psnr >= target, "layer {layer}: {psnr} dB < {target} dB");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
