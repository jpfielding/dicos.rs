#![cfg(feature = "jpeg-extended")]

use dicos::jpeg_extended::{decode_native_planes_with_method, DctMethod};

#[cfg(target_os = "linux")]
fn peak_kib() -> usize {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn native_sequential_above_coefficient_limit() {
    // 2048 × 1025 blocks. The final block is beyond the old 2^21 limit.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    jpeg.extend([1; 64]);
    jpeg.extend([0xff, 0xc0, 0, 11, 8, 0x20, 8, 0x40, 0, 1, 1, 0x11, 0]);
    // DC categories 0 and 4 use codes 0 and 10. AC EOB uses code 0.
    jpeg.extend([0xff, 0xc4, 0, 39, 0, 1, 1]);
    jpeg.extend([0; 14]);
    jpeg.extend([0, 4, 0x10, 1]);
    jpeg.extend([0; 16]);
    jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    jpeg.resize(jpeg.len() + 2048 * 1025 / 4 - 1, 0);
    // Three zero blocks, then DC +8, EOB and three pad bits.
    jpeg.extend([0b00000010, 0b10000111, 0xff, 0xd9]);

    #[cfg(target_os = "linux")]
    let before = peak_kib();
    for method in [DctMethod::Integer, DctMethod::Fast, DctMethod::Float] {
        let planes = decode_native_planes_with_method(&jpeg, method, 64).unwrap();
        assert_eq!(planes.len(), 1);
        let image = &planes[0];
        assert_eq!((image.width(), image.height()), (16384, 8200));
        assert!(image.data()[..8192 * 16384].iter().all(|&v| v == 128));
        for y in 8192..8200 {
            let (gray, last) = image.row(y).split_at(16384 - 8);
            assert!(gray.iter().all(|&v| v == 128));
            assert_eq!(last, &[129; 8]);
        }
    }
    // One 256.25 MiB plane plus headroom, excluding a full coefficient raster.
    #[cfg(target_os = "linux")]
    assert!(peak_kib().saturating_sub(before) < 384 * 1024);
}
