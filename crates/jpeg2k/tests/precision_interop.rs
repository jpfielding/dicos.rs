#![cfg(feature = "encode")]
//! Compare clipping and scaling of every signed and unsigned 8-bit sample.
use jpeg2k::{decode_planar, encode_planar, Jpeg2kOptions, Precision};
use std::{fs, process::Command};

#[test]
fn openjpeg_component_precision() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_precision_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let output = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{name} {args:?}: {output:?}");
    };
    fs::write(dir.join("input.raw"), (0..=255u8).collect::<Vec<_>>()).unwrap();
    for sign in ["s", "u"] {
        run(
            "opj_compress",
            &[
                "-i",
                "input.raw",
                "-F",
                &format!("16,16,1,8,{sign}"),
                "-n",
                "2",
                "-o",
                "source.j2k",
            ],
        );
        let bytes = fs::read(dir.join("source.j2k")).unwrap();
        let source = decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(source.components[0].signed, sign == "s");
        for bits in [4, 12] {
            for (flag, mode) in [("C", Precision::Clip(bits)), ("S", Precision::Scale(bits))] {
                run(
                    "opj_decompress",
                    &[
                        "-i",
                        "source.j2k",
                        "-o",
                        "output.rawl",
                        "-p",
                        &format!("{bits}{flag}"),
                    ],
                );
                // OpenJPEG masks signed raw output to the declared precision.
                let expected: Vec<u16> = fs::read(dir.join("output.rawl"))
                    .unwrap()
                    .chunks_exact(if bits <= 8 { 1 } else { 2 })
                    .map(|word| {
                        let v = u16::from_le_bytes([word[0], word.get(1).copied().unwrap_or(0)]);
                        if sign == "s" {
                            (((v << (16 - bits)) as i16) >> (16 - bits)) as u16
                        } else {
                            v
                        }
                    })
                    .collect();
                let mut image = source.clone();
                image.convert_precision(&[mode]).unwrap();
                assert_eq!(image.components[0].precision, bits);
                assert_eq!(image.components[0].samples, expected, "{sign} {bits}{flag}");
                // Conversion also sets the precision used by the native writer.
                let mut opts = Jpeg2kOptions::default();
                opts.num_decomp_levels = 1;
                let mut encoded = Vec::new();
                encode_planar(&image, &opts, &mut encoded).unwrap();
                fs::write(dir.join("converted.j2k"), encoded).unwrap();
                run(
                    "opj_decompress",
                    &["-i", "converted.j2k", "-o", "converted.rawl"],
                );
                assert_eq!(
                    fs::read(dir.join("converted.rawl")).unwrap(),
                    fs::read(dir.join("output.rawl")).unwrap(),
                    "{sign} {bits}{flag}"
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
