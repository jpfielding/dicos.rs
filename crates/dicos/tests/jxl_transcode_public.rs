//! Paired JPEG originals and cjxl output from the pinned libjxl test data.
#![cfg(feature = "jpeg-xl")]

use dicos::reconstruct_jpeg_from_jpeg_xl;
use std::{env, fs, path::PathBuf};

const PAIRS: [&str; 10] = [
    "1x1_exif_xmp",
    "flower.png.im_q85_420_progr",
    "flower.png.im_q85_420_R13B",
    "flower.png.im_q85_422",
    "flower.png.im_q85_440",
    "flower.png.im_q85_444",
    "flower.png.im_q85_gray",
    "flower.png.im_q85_rgb",
    "flower_small.q85_420_non_interleaved",
    "flower_small.q85_420_partially_interleaved",
];

fn read(name: &str, ext: &str) -> Vec<u8> {
    let path = PathBuf::from(env::var_os("PYDICOM_FIXTURES").unwrap())
        .join("jxl")
        .join(format!("{name}.{ext}"));
    fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn check(name: &str, jxl: &[u8], jpeg: &[u8]) {
    let restored = reconstruct_jpeg_from_jpeg_xl(jxl)
        .unwrap_or_else(|e| panic!("{name}: reconstruction failed: {e}"));
    assert!(restored == jpeg, "{name}: reconstructed JPEG differs");
}

#[test]
#[ignore = "requires public libjxl JPEG and cjxl pairs"]
fn standalone_cjxl_reconstruction() {
    for name in PAIRS {
        check(name, &read(name, "jxl"), &read(name, "jpg"));
    }
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
#[ignore = "requires public libjxl JPEG originals"]
fn standalone_jpeg_recompression() {
    for name in PAIRS {
        let jpeg = read(name, "jpg");
        let encoded = dicos::recompress_jpeg_to_jpeg_xl(&jpeg)
            .unwrap_or_else(|e| panic!("{name}: recompression failed: {e}"));
        check(name, &encoded, &jpeg);
    }
}
