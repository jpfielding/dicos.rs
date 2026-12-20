#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{decode_pair, encode_pair, join_jpeg_tables, split_jpeg_tables},
    transfer::*,
};

#[test]
fn standalone_roundtrip() {
    for uid in [
        JPEG_BASELINE,
        JPEG_EXTENDED,
        JPEG_EXTENDED_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION,
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    ] {
        let bits = if uid == JPEG_BASELINE { 8 } else { 12 };
        let pixels = Image::from_data(17, 9, (0..153).map(|i| [i, 200 - i]).collect()).unwrap();
        let frame = encode_pair(&pixels, bits, 90, uid).unwrap();
        let frame = dicos::jpeg_markers::write_marker(&frame, 0xe3, b"test").unwrap();
        let (tables, image) = split_jpeg_tables(&frame).unwrap();
        assert!(image.starts_with(&[255, 216, 255, 227]));
        assert!(split_jpeg_tables(&image).is_err());
        let joined = join_jpeg_tables(&tables, &image).unwrap();
        assert_eq!(
            decode_pair(&joined, 17, 9).unwrap(),
            decode_pair(&frame, 17, 9).unwrap()
        );
        assert_eq!(split_jpeg_tables(&joined).unwrap(), (tables, image));
    }
}

#[test]
fn rejects_invalid_tables() {
    let frame = encode_pair(&Image::new(1, 1, [3, 2]), 8, 90, JPEG_BASELINE).unwrap();
    let (tables, image) = split_jpeg_tables(&frame).unwrap();
    for bad in [
        &frame[..],
        &tables[..tables.len() - 1],
        &[255, 216, 255, 217],
        &[255, 216, 255, 196, 0, 3, 0, 255, 217],
        &[255, 216, 255, 204, 0, 4, 0, 15, 255, 217],
        &[255, 216, 255, 219, 0, 3, 0, 255, 217],
        &[255, 216, 255, 221, 0, 3, 0, 255, 217],
    ] {
        assert!(join_jpeg_tables(bad, &image).is_err(), "{bad:?}");
    }
    assert!(join_jpeg_tables(&tables, &tables).is_err());
}

#[test]
fn scan_local_tables_and_entropy_are_preserved() {
    let frame = encode_pair(&Image::new(17, 9, [3, 2]), 8, 90, JPEG_FULL_PROGRESSION).unwrap();
    let sos = frame.windows(2).position(|p| p == [255, 218]).unwrap();
    let suffix = &frame[sos..];
    assert!(suffix.windows(2).any(|p| p == [255, 196]));
    let (tables, image) = split_jpeg_tables(&frame).unwrap();
    assert!(image.ends_with(suffix));
    assert!(join_jpeg_tables(&tables, &image).unwrap().ends_with(suffix));
}

#[test]
fn libjpeg_turbo_reads_rejoined_scans() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    use std::io::Write;
    use std::process::{Command, Stdio};
    fn run(tool: &str, args: &[&str], input: &[u8]) -> Vec<u8> {
        let mut child = Command::new(tool)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{tool} {args:?}");
        output.stdout
    }
    let mut ppm = b"P6\n19 17\n255\n".to_vec();
    ppm.extend((0..19 * 17 * 3).map(|i| (i * 37 + i / 13) as u8));
    for args in [
        &["-optimize"][..],
        &["-progressive", "-restart", "1B"],
        &["-arithmetic"],
        &["-arithmetic", "-progressive"],
    ] {
        let source = run("cjpeg", args, &ppm);
        let (tables, image) = split_jpeg_tables(&source).unwrap();
        let mut marked = tables.clone();
        // A table stream's metadata must not override or leak into the image.
        marked.splice(2..2, [255, 254, 0, 5, 255, 217, 42]);
        let joined = join_jpeg_tables(&marked, &image).unwrap();
        assert_eq!(
            run("djpeg", &[], &joined),
            run("djpeg", &[], &source),
            "{args:?}"
        );
        assert_eq!(split_jpeg_tables(&joined).unwrap(), (tables, image));
    }
}
