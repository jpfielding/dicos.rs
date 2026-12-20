#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{DecodeOptions, Jpeg2kOptions, Quantization};
use std::{fs, process::Command};

fn reference(data: &[u8], read: u8, reduce: u8) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("ojph-skip-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input.j2c"), data).unwrap();
    let output = Command::new("ojph_expand")
        .current_dir(&dir)
        .args(["-i", "input.j2c", "-o", "out.pgm", "-skip_res"])
        .arg(format!("{read},{reduce}"))
        .output();
    let pgm = fs::read(dir.join("out.pgm"));
    fs::remove_dir_all(dir).unwrap();
    let output = output.expect("run ojph_expand");
    assert!(output.status.success(), "{output:?}");
    pgm.unwrap()
}

#[test]
fn independent_skip_and_reconstruction_match_openjph() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    let pixels: Vec<u16> = (0..129 * 97)
        .map(|i| ((i * 17 + i / 129 * 11) % 256) as u16)
        .collect();
    for lossy in [false, true] {
        let mut opts = Jpeg2kOptions::default();
        opts.high_throughput = true;
        opts.precision = 8;
        opts.num_decomp_levels = 3;
        if lossy {
            opts.quantization = Quantization::from_step_size(0.01, 3).unwrap();
        }
        let mut data = Vec::new();
        jpeg2k::encode(&pixels, 129, 97, &opts, &mut data).unwrap();
        for read in 0..=3 {
            for reduce in 0..=read {
                let mut decode = DecodeOptions::default();
                decode.high_throughput = true;
                decode.skip_read_resolutions = Some(read);
                decode.reduce = reduce;
                let image = jpeg2k::decode_planar(&data, decode).unwrap();
                let (w, h) = (129u32.div_ceil(1 << reduce), 97u32.div_ceil(1 << reduce));
                assert_eq!((image.width, image.height), (w, h));
                let pgm = reference(&data, read, reduce);
                let header = format!("P5\n{w} {h}\n255\n");
                let expected = pgm.strip_prefix(header.as_bytes()).unwrap();
                let actual = &image.components[0].samples;
                assert_eq!(expected.len(), actual.len());
                let peak = actual
                    .iter()
                    .zip(expected)
                    .map(|(a, b)| a.abs_diff(u16::from(*b)))
                    .max()
                    .unwrap();
                assert!(
                    peak <= u16::from(lossy),
                    "lossy={lossy} skip_res={read},{reduce} peak={peak}"
                );
            }
        }
    }
}
