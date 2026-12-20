#![cfg(feature = "jpeg-extended")]

use dicos::jpeg_extended::read_coefficients;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(tool: &str, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

#[test]
fn distinct_arithmetic_selectors() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let mut ppm = format!("P6\n37 25\n{max}\n").into_bytes();
        for i in 0..37 * 25 * 3u32 {
            let sample = ((i * i + 137 * i) as u16) & max;
            if bits == 8 {
                ppm.push(sample as u8);
            } else {
                ppm.extend(sample.to_be_bytes());
            }
        }
        let args = ["-precision", &bits.to_string(), "-restart", "2B"];
        let huffman = run("cjpeg", &args, &ppm);
        let expected = read_coefficients(&huffman).unwrap();
        let pixels = run("djpeg", &["-strict"], &huffman);
        let mut options = args.to_vec();
        options.push("-arithmetic");
        let original = run("cjpeg", &options, &ppm);
        // Permute DC and AC destinations independently. Preserve the original
        // sharing between the two chroma components and all entropy bytes.
        for (dc, ac) in [([0, 1], [2, 3]), ([3, 2], [1, 0])] {
            let mut bytes = original.clone();
            let mut pos = 2;
            loop {
                assert_eq!(bytes[pos], 255);
                let len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
                let code = bytes[pos + 1];
                let body = &mut bytes[pos + 4..pos + 2 + len];
                match code {
                    0xcc => {
                        for entry in body.chunks_exact_mut(2) {
                            let slot = usize::from(entry[0] & 15);
                            entry[0] = if entry[0] < 16 {
                                dc[slot]
                            } else {
                                16 | ac[slot]
                            };
                        }
                    }
                    0xda => {
                        assert_eq!(body[0], 3);
                        for c in body[1..7].chunks_exact_mut(2) {
                            c[1] = dc[usize::from(c[1] >> 4)] << 4 | ac[usize::from(c[1] & 15)];
                        }
                        break;
                    }
                    _ => (),
                }
                pos += len + 2;
            }
            assert!(run("djpeg", &["-strict"], &bytes) == pixels);
            assert!(read_coefficients(&bytes).unwrap() == expected);
        }
        options.push("-progressive");
        assert!(read_coefficients(&run("cjpeg", &options, &ppm)).unwrap() == expected);
    }
}
