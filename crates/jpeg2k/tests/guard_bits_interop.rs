#![cfg(feature = "encode")]
//! Exercise the entire QCD guard-bit field in both directions against OpenJPEG.
use jpeg2k::{decode, encode, Jpeg2kOptions};
use std::{fs, process::Command};

fn guard_bits(data: &[u8]) -> u8 {
    let qcd = data.windows(2).position(|m| m == [0xff, 0x5c]).unwrap();
    data[qcd + 4] >> 5
}

#[test]
fn openjpeg_guard_bits() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_guard_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let output = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{name} {args:?}: {output:?}");
    };

    // Center around the level shift so even zero guard bits suffice after 5/3.
    let pixels: Vec<_> = (0..65 * 49)
        .map(|i| 120 + (((i * 13) ^ ((i / 65) * 7)) & 15) as u8)
        .collect();
    let samples: Vec<_> = pixels.iter().copied().map(u16::from).collect();
    let mut pgm = b"P5\n65 49\n255\n".to_vec();
    pgm.extend(&pixels);
    fs::write(dir.join("source.pgm"), pgm).unwrap();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    for bits in 0..=7u8 {
        run(
            "opj_compress",
            &[
                "-i",
                "source.pgm",
                "-o",
                "ref.j2k",
                "-n",
                "3",
                "-GuardBits",
                &bits.to_string(),
            ],
        );
        let reference = fs::read(dir.join("ref.j2k")).unwrap();
        assert_eq!(guard_bits(&reference), bits);
        assert_eq!(
            decode(&reference, 65, 49).unwrap().0,
            samples,
            "guard bits {bits}"
        );

        opts.guard_bits = Some(bits);
        let mut encoded = Vec::new();
        encode(&samples, 65, 49, &opts, &mut encoded).unwrap();
        assert_eq!(guard_bits(&encoded), bits);
        fs::write(dir.join("rust.j2k"), encoded).unwrap();
        run("opj_decompress", &["-i", "rust.j2k", "-o", "output.raw"]);
        assert_eq!(
            fs::read(dir.join("output.raw")).unwrap(),
            pixels,
            "guard bits {bits}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
