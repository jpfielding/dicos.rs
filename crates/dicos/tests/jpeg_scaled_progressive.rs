#![cfg(feature = "jpeg-extended")]

use dicos::jpeg_extended::DctDecodeOptions;

#[test]
fn scaled_progressive_strips_keep_both_sides_of_boundary() {
    // SOF2, 2048 by 1025 blocks. The first strip ends after 513 block rows.
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    jpeg.extend([1; 64]);
    jpeg.extend([0xff, 0xc2, 0, 11, 8, 0x20, 8, 0x40, 0, 1, 1, 0x11, 0]);
    jpeg.extend([0xff, 0xc4, 0, 39, 0, 1]);
    jpeg.extend([0; 15]);
    jpeg.extend([0, 0x10, 1, 1]);
    jpeg.extend([0; 14]);
    jpeg.extend([0, 10]);
    // Zero DC differences in the first scan.
    jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 0, 0]);
    jpeg.resize(jpeg.len() + 2048 * 1025 / 8, 0);
    jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 1, 63, 0]);
    // Each block uses a one-bit EOB. Add the 12-bit code 10 + 663
    // before the EOB of the first block on either side of the boundary.
    let mut ac = vec![0; 2048 * 1025 / 8 + 3];
    for bit in [2048 * 512, 2048 * 513 + 12] {
        for i in 0..12 {
            if (0x800 | 663) & (1 << (11 - i)) != 0 {
                ac[(bit + i) / 8] |= 128 >> ((bit + i) % 8);
            }
        }
    }
    jpeg.extend(ac);
    jpeg.extend([0xff, 0xd9]);
    let image = DctDecodeOptions {
        scale_eighths: 3,
        ..Default::default()
    }
    .decode_gray(&jpeg, 16384, 8200)
    .unwrap();
    assert_eq!((image.width(), image.height()), (6144, 3075));
    for y in 0..image.height() {
        let row = image.row(y);
        if (512..=513).contains(&(y / 3)) {
            assert_eq!(&row[..3], &[229, 128, 27]);
            assert!(row[3..].iter().all(|&v| v == 128));
        } else {
            assert!(row.iter().all(|&v| v == 128));
        }
    }
}
