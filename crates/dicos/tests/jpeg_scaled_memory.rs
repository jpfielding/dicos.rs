#![cfg(feature = "jpeg-extended")]

use dicos::jpeg_extended::DctDecodeOptions;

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
fn scale_sequential_above_coefficient_limit() {
    // 2048 × 1025 blocks exceed the 2^21 coefficient reader limit by one row.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    jpeg.extend([1; 64]);
    jpeg.extend([0xff, 0xc0, 0, 11, 8, 0x20, 8, 0x40, 0, 1, 1, 0x11, 0]);
    // DC category zero = 0. AC EOB = 0, category ten = 10.
    jpeg.extend([0xff, 0xc4, 0, 39, 0, 1]);
    jpeg.extend([0; 15]);
    jpeg.extend([0, 0x10, 1, 1]);
    jpeg.extend([0; 14]);
    jpeg.extend([0, 10]);
    jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    // First block has horizontal AC +663. Remaining blocks cost two bits each.
    jpeg.extend([0b01010100, 0b10111000]);
    jpeg.resize(jpeg.len() + 2048 * 1025 / 4 - 1, 0);
    jpeg.extend([0x0f, 0xff, 0xd9]);

    #[cfg(target_os = "linux")]
    let before = peak_kib();
    let image = DctDecodeOptions {
        scale_eighths: 3,
        ..Default::default()
    }
    .decode_gray(&jpeg, 16384, 8200)
    .unwrap();
    assert_eq!((image.width(), image.height()), (6144, 3075));
    // djpeg -dct int -scale 3/8 rounds 663 * 10033 / 65536 to 101.
    // The floating-point cosine basis rounds the same impulse to 102.
    for y in 0..3 {
        assert_eq!(&image.row(y)[..3], &[229, 128, 27]);
        assert!(image.row(y)[3..].iter().all(|&v| v == 128));
    }
    assert!(image.data()[3 * 6144..].iter().all(|&v| v == 128));
    // Allow headroom above the 36 MiB output, excluding a 512 MiB block grid.
    #[cfg(target_os = "linux")]
    assert!(peak_kib().saturating_sub(before) < 96 * 1024);
}
