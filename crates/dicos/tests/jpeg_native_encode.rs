#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        decode_native_planes, read_coefficients,
        Color::{self, *},
        DctMethod, DctOptions,
    },
    transfer::*,
    GrayImage,
};

// A native chroma plane must reach the FDCT unchanged. Compare every
// quantized block to the same samples encoded as a standalone gray image.
#[test]
fn native_blocks_match_independent_grayscale_planes() {
    for (bits, uid) in [
        (8, JPEG_BASELINE),
        (12, JPEG_EXTENDED),
        (8, JPEG_EXTENDED_ARITHMETIC),
        (12, JPEG_SPECTRAL_SELECTION),
        (8, JPEG_SPECTRAL_SELECTION_ARITHMETIC),
        (12, JPEG_FULL_PROGRESSION),
        (12, JPEG_FULL_PROGRESSION_ARITHMETIC),
    ] {
        for method in [DctMethod::Integer, DctMethod::Fast, DctMethod::Float] {
            let mut opts = DctOptions::new(bits, 87);
            opts.method = method;
            opts.restart_interval = 2;
            opts.quant_tables = Some([[7; 64], [11; 64]]);
            for (color, sx, sy) in [
                (Ycbcr444, 1, 1),
                (Ycbcr422, 2, 1),
                (Ycbcr420, 2, 2),
                (Ycbcr440, 1, 2),
                (Ycbcr411, 4, 1),
                (Ycbcr441, 1, 4),
                (Ycbcr410, 4, 2),
                (Ycbcr24, 2, 4),
            ] {
                let make = |w, h, seed| {
                    let samples = (0..w * h)
                        .map(|i: u32| ((i * seed + i / 3 + seed) % (1 << bits)) as u16)
                        .collect();
                    GrayImage::from_data(w, h, samples).unwrap()
                };
                let y = make(35, 19, 13u32);
                let chroma = |seed| make(35u32.div_ceil(sx), 19u32.div_ceil(sy), seed);
                let cb = chroma(53);
                let cr = chroma(97);
                let planes = [&y, &cb, &cr];
                let bytes = opts.encode_ycbcr_planes(planes, uid, color).unwrap();
                let blocks = read_coefficients(&bytes).unwrap();
                let decoded = decode_native_planes(&bytes).unwrap();
                assert_eq!((blocks.len(), decoded.len()), (3, 3));
                for (i, plane) in planes.into_iter().enumerate() {
                    let mut gray = opts.clone();
                    gray.quant_tables = Some([[if i == 0 { 7 } else { 11 }; 64]; 2]);
                    let reference = gray.encode_gray(plane, uid).unwrap();
                    let expected = read_coefficients(&reference).unwrap();
                    assert_eq!(
                        blocks[i].blocks, expected[0].blocks,
                        "{uid} {color:?} component {i}"
                    );
                    assert_eq!(decoded[i], decode_native_planes(&reference).unwrap()[0]);
                }
            }
        }
    }
}
#[test]
fn rejects_invalid_native_inputs() {
    let y = GrayImage::new(3, 3, 128);
    let c = GrayImage::new(2, 2, 128);
    let bad = GrayImage::new(2, 2, 256);
    let mut opts = DctOptions::new(8, 90);
    for planes in [[&y, &y, &c], [&y, &c, &y], [&y, &bad, &c]] {
        assert!(opts
            .encode_ycbcr_planes(planes, JPEG_BASELINE, Color::Ycbcr420)
            .is_err());
    }
    assert!(opts
        .encode_ycbcr_planes([&y; 3], JPEG_BASELINE, Color::Rgb)
        .is_err());
    opts.smoothing = 1;
    assert!(opts
        .encode_ycbcr_planes([&y, &c, &c], JPEG_BASELINE, Color::Ycbcr420)
        .is_err());
}
