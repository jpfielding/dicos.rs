#![cfg(feature = "encode")]
use jpeg2k::{decode_rgb, profile::Profile::*};

#[test]
fn imf_levels_preserve_reversible_frame() {
    let pixels: Vec<_> = (0..1024u16).map(|x| [x, 4095 - x, x / 2]).collect();
    let profile = Imf4K { reversible: true };
    let plain = profile.encode(&pixels, 32, 32).unwrap();
    for (main, sub) in [(0, 0), (0, 9), (1, 1), (4, 2), (11, 9)] {
        let data = profile.encode_imf(&pixels, 32, 32, main, sub, 24).unwrap();
        assert_eq!(data[6..8], [8, sub << 4 | main]);
        assert_eq!(data[8..], plain[8..]);
        assert_eq!(
            decode_rgb(&data, 32, 32, Default::default()).unwrap(),
            pixels
        );
    }
}

#[test]
fn imf_enforces_sample_and_byte_budgets() {
    let profile = Imf2K { reversible: false };
    let pixels = [[0; 3]; 1024];
    let encode = |main, sub, fps| profile.encode_imf(&pixels, 32, 32, main, sub, fps);
    for (main, sub, fps) in [(12, 0, 24), (0, 10, 24), (3, 2, 24), (10, 9, 24), (1, 0, 0)] {
        assert!(encode(main, sub, fps).is_err());
    }
    assert!(Cinema2K24.encode_imf(&pixels, 32, 32, 0, 0, 24).is_err());
    let max_fps = 65_000_000 / (3 * 1024);
    assert!(encode(1, 0, max_fps).is_ok());
    assert!(encode(1, 0, max_fps + 1).is_err());
    let size = encode(0, 0, 24).unwrap().len() as u32;
    let max_fps = 25_000_000 / size;
    assert!(encode(0, 1, max_fps).is_ok());
    assert!(encode(0, 1, max_fps + 1).is_err());
    assert!(encode(0, 2, max_fps + 1).is_ok());
}
