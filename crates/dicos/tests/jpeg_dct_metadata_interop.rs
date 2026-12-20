#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::DctOptions,
    jpeg_markers::visit_markers,
    transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_FULL_PROGRESSION, JPEG_SPECTRAL_SELECTION},
    GrayImage,
};
use std::{fs, process::Command};

fn metadata(data: &[u8]) -> (Vec<&[u8]>, Vec<&[u8]>) {
    let mut chunks = Vec::new();
    let mut comments = Vec::new();
    visit_markers(data, |code, payload| match code {
        0xe2 => chunks.push(payload),
        0xfe => comments.push(payload),
        _ => {}
    })
    .unwrap();
    (chunks, comments)
}

#[test]
fn icc_and_comment_during_dct_encoding() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-dct-icc-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |tool: &str, args: &[&str]| {
        let output = Command::new(tool)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{tool} {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    // Two full APP2 chunks followed by two more bytes.
    let profile: Vec<_> = (0..131_040).map(|i| (i % 251) as u8).collect();
    fs::write(dir.join("input.icc"), &profile).unwrap();
    let comment = b"gray\0\xff\xd9metadata";
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let pixels: Vec<_> = (0..23 * 17u32).map(|i| (i * 137) as u16 & max).collect();
        let mut pgm = format!("P5\n23 17\n{max}\n").into_bytes();
        for &v in &pixels {
            if bits == 8 {
                pgm.push(v as u8);
            } else {
                pgm.extend(v.to_be_bytes());
            }
        }
        fs::write(dir.join("input.pgm"), pgm).unwrap();
        let image = GrayImage::from_data(23, 17, pixels).unwrap();
        let precision = bits.to_string();
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_SPECTRAL_SELECTION,
            JPEG_FULL_PROGRESSION,
        ] {
            if uid == JPEG_BASELINE && bits != 8 {
                continue;
            }
            let mut args = vec!["-precision", &precision, "-icc", "input.icc"];
            match uid {
                JPEG_BASELINE => args.push("-baseline"),
                JPEG_EXTENDED => args.extend(["-quality", "7"]),
                JPEG_SPECTRAL_SELECTION => args.extend([
                    "-scans",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/spectral.scans"),
                ]),
                JPEG_FULL_PROGRESSION => args.push("-progressive"),
                _ => unreachable!(),
            }
            args.push("input.pgm");
            let external = run("cjpeg", &args);
            let expected = metadata(&external).0;
            assert_eq!(expected.len(), 3);
            let mut options = DctOptions::new(bits, 90);
            let plain = options.encode_gray(&image, uid).unwrap();
            options.metadata.add_icc_profile(&profile).unwrap();
            options.metadata.add_marker(0xfe, comment).unwrap();
            let marked = options.encode_gray(&image, uid).unwrap();
            let (chunks, comments) = metadata(&marked);
            assert!(chunks == expected, "{uid} {bits}-bit APP2 mismatch");
            assert_eq!(comments, [comment.as_slice()]);
            fs::write(dir.join("plain.jpg"), plain).unwrap();
            fs::write(dir.join("marked.jpg"), marked).unwrap();
            let reference = run("djpeg", &["-strict", "plain.jpg"]);
            let decoded = run("djpeg", &["-strict", "-icc", "output.icc", "marked.jpg"]);
            assert!(decoded == reference, "{uid} {bits}-bit pixel mismatch");
            assert!(fs::read(dir.join("output.icc")).unwrap() == profile);
            fs::remove_file(dir.join("output.icc")).unwrap();
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
