#![cfg(feature = "encode")]
//! Compare the on-wire PLT payload for a single tile-part with OpenJPEG.
use jpeg2k::{encode, Jpeg2kOptions};
use std::{fs, process::Command};

fn packet_lengths(stream: &[u8]) -> Vec<usize> {
    let pos = stream.windows(2).position(|m| m == [0xff, 0x58]).unwrap();
    let size = usize::from(u16::from_be_bytes([stream[pos + 2], stream[pos + 3]]));
    assert_eq!(stream[pos + 4], 0);
    let mut lengths = Vec::new();
    let mut length = 0;
    for &byte in &stream[pos + 5..pos + 2 + size] {
        length = (length << 7) | usize::from(byte & 127);
        if byte < 128 {
            lengths.push(length);
            length = 0;
        }
    }
    assert!(stream[pos + 1 + size] < 128);
    assert_eq!(lengths.len(), 3);
    assert!(lengths.iter().any(|&n| n > 127));
    let sod = stream.windows(2).position(|m| m == [0xff, 0x93]).unwrap();
    assert_eq!(lengths.iter().sum::<usize>(), stream.len() - sod - 4);
    lengths
}

#[test]
fn openjpeg_packet_lengths() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_plt_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let result = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{name} {args:?}: {result:?}");
    };
    let pixels: Vec<_> = (0..65 * 49)
        .map(|i| ((i * 13) ^ ((i / 65) * 67)) as u8)
        .collect();
    let mut pgm = b"P5\n65 49\n255\n".to_vec();
    pgm.extend(&pixels);
    fs::write(dir.join("source.pgm"), pgm).unwrap();
    let samples = pixels.iter().copied().map(u16::from).collect::<Vec<_>>();
    for (sop, eph) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut args = vec!["-i", "source.pgm", "-o", "ref.j2k", "-n", "3", "-PLT"];
        if sop {
            args.push("-SOP");
        }
        if eph {
            args.push("-EPH");
        }
        run("opj_compress", &args);
        let reference = fs::read(dir.join("ref.j2k")).unwrap();
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 2;
        opts.plt = true;
        opts.sop = sop;
        opts.eph = eph;
        let mut stream = Vec::new();
        encode(&samples, 65, 49, &opts, &mut stream).unwrap();
        assert_eq!(
            packet_lengths(&stream),
            packet_lengths(&reference),
            "{args:?}"
        );
        fs::write(dir.join("rust.j2k"), stream).unwrap();
        run("opj_decompress", &["-i", "rust.j2k", "-o", "output.raw"]);
        assert_eq!(fs::read(dir.join("output.raw")).unwrap(), pixels);
    }
    fs::remove_dir_all(dir).unwrap();
}
