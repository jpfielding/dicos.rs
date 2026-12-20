#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{decode_native_planes, Color, DctOptions},
    transfer::*,
    GrayImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn raw_samples_match_libjpeg_turbo() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let peer = std::env::temp_dir().join(format!("dicos-raw-{}", std::process::id()));
    let mut compiler = Command::new("c++");
    if cfg!(target_os = "macos") && std::env::var_os("CPLUS_INCLUDE_PATH").is_none() {
        compiler.args(["-I/opt/homebrew/include", "-L/opt/homebrew/lib"]);
    }
    assert!(compiler
        .args(["-std=c++11", "tests/jpeg_native_peer.cpp", "-ljpeg", "-o"])
        .arg(&peer)
        .status()
        .unwrap()
        .success());
    for (bits, uid) in [
        (8, JPEG_BASELINE),
        (12, JPEG_EXTENDED),
        (8, JPEG_EXTENDED_ARITHMETIC),
        (12, JPEG_SPECTRAL_SELECTION),
        (8, JPEG_SPECTRAL_SELECTION_ARITHMETIC),
        (12, JPEG_FULL_PROGRESSION),
        (12, JPEG_FULL_PROGRESSION_ARITHMETIC),
    ] {
        for (color, sx, sy) in [
            (Color::Ycbcr444, 1, 1),
            (Color::Ycbcr422, 2, 1),
            (Color::Ycbcr420, 2, 2),
            (Color::Ycbcr440, 1, 2),
            (Color::Ycbcr411, 4, 1),
            (Color::Ycbcr441, 1, 4),
            (Color::Ycbcr410, 4, 2),
            (Color::Ycbcr24, 2, 4),
        ] {
            let plane = |w: u32, h: u32, offset: u32| {
                let values = (0..w * h)
                    .map(|i| ((offset + 2 * (i % w) + i / w) << (bits - 8)) as u16)
                    .collect();
                GrayImage::from_data(w, h, values).unwrap()
            };
            let (w, h) = (37u32, 35u32);
            let (cw, ch) = (w.div_ceil(sx), h.div_ceil(sy));
            let source = [plane(w, h, 11), plane(cw, ch, 69), plane(cw, ch, 137)];
            let jpeg = DctOptions::new(bits, 100)
                .encode_ycbcr_planes(source.each_ref(), uid, color)
                .unwrap();
            let mut child = Command::new(&peer)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&jpeg).unwrap();
            let reference = child.wait_with_output().unwrap();
            assert!(reference.status.success());
            let mut bytes = reference.stdout.chunks_exact(2);
            let decoded = decode_native_planes(&jpeg).unwrap();
            assert_eq!(decoded.len(), 3);
            for (src, dst) in source.iter().zip(&decoded) {
                assert_eq!((src.width(), src.height()), (dst.width(), dst.height()));
                for (&s, &d) in src.data().iter().zip(dst.data()) {
                    let r = u16::from_be_bytes(bytes.next().unwrap().try_into().unwrap());
                    // Allow rounding differences between integer and floating IDCTs.
                    assert!(
                        d.abs_diff(r) <= 1,
                        "{color:?} {bits}: decoded {d} vs peer {r}"
                    );
                    assert!(
                        s.abs_diff(r) <= 2,
                        "{color:?} {bits}: source {s} vs peer {r}"
                    );
                }
            }
            assert!(bytes.next().is_none() && bytes.remainder().is_empty());
        }
    }
    std::fs::remove_file(peer).unwrap();
}
