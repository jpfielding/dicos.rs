#![cfg(feature = "jpeg-extended")]
use dicos::jpeg_extended::{DctDecodeOptions, DctRegion};

// This integration binary has just one test, so the high-water mark cannot
// include allocations from other decodes. Linux reports it in KiB.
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

fn check_interior_skip(data: &[u8]) {
    // Keep three rows at the top and ten at the bottom. Only the final
    // eight rows contain the nonzero DC block at the right edge.
    let kept = DctDecodeOptions::default()
        .decode_gray_skip_rows(data, 4096, 4096, 3..4086)
        .unwrap();
    assert_eq!((kept.width(), kept.height()), (4096, 13));
    for y in 0..13 {
        let row = kept.row(y);
        assert!(row[..4088].iter().all(|&v| v == 128));
        assert_eq!(row[4088..], [if y < 5 { 128 } else { 129 }; 8]);
    }
    // Also catch a truncated full-size allocation on platforms without VmHWM.
    assert!(kept.into_data().capacity() <= 4096 * 64);
}

#[test]
fn tiny_crop_at_end_of_large_frames() {
    // Build a 4096-square grayscale JPEG directly, without allocating pixels.
    let mut data = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    data.extend([1; 64]);
    let sof = data.len() + 1;
    data.extend([0xff, 0xc0, 0, 11, 8, 16, 0, 16, 0, 1, 1, 0x11, 0]);
    // DC category zero = 0, category four = 10. AC end of block = 0.
    data.extend([0xff, 0xc4, 0, 39, 0, 1, 1]);
    data.extend([0; 14]);
    data.extend([0, 4, 0x10, 1]);
    data.extend([0; 15]);
    data.push(0);
    let sos = data.len();
    data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    data.resize(data.len() + 512 * 512 / 4 - 1, 0);
    // Three zero blocks, then DC +8, EOB and three one bits of fill.
    data.extend([0b00000010, 0b10000111, 0xff, 0xd9]);

    #[cfg(target_os = "linux")]
    let before = peak_kib();
    let region = DctRegion {
        x: 4087,
        y: 4095,
        width: 9,
        height: 1,
    };
    let image = DctDecodeOptions::default()
        .decode_gray_region(&data, 4096, 4096, region)
        .unwrap();
    assert_eq!(image.data(), &[128, 129, 129, 129, 129, 129, 129, 129, 129]);
    check_interior_skip(&data);
    // Encode the same image with separate DC, AC and AC refinement scans.
    data.truncate(sos);
    data[sof] = 0xc2;
    data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 0, 0]);
    data.resize(data.len() + 512 * 512 / 8 - 1, 0);
    data.extend([0b00000001, 0b01000111]);
    for approximation in [1, 0x10] {
        data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 1, 63, approximation]);
        data.resize(data.len() + 512 * 512 / 8, 0);
    }
    data.extend([0xff, 0xd9]);
    let progressive = DctDecodeOptions::default()
        .decode_gray_region(&data, 4096, 4096, region)
        .unwrap();
    assert_eq!(progressive.data(), image.data());
    check_interior_skip(&data);
    // A full i32 coefficient grid touches 64 MiB, a u16 image 32 MiB.
    #[cfg(target_os = "linux")]
    assert!(peak_kib().saturating_sub(before) < 16 * 1024);
}
