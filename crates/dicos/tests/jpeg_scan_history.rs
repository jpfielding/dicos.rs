#![cfg(feature = "jpeg-extended")]
use dicos::{
    codec_registry::{codec_for_transfer_syntax, decode_frame, sniff_codec},
    transfer::*,
    GrayImage,
};

fn encoded(uid: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    codec_for_transfer_syntax(uid)
        .unwrap()
        .encode(&GrayImage::new(8, 8, 17), &mut bytes)
        .unwrap();
    bytes
}

#[test]
fn progressive_history_and_uid_must_agree_through_eoi() {
    for (full, spectral) in [
        (JPEG_FULL_PROGRESSION, JPEG_SPECTRAL_SELECTION),
        (
            JPEG_FULL_PROGRESSION_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        ),
    ] {
        let bytes = encoded(spectral);
        assert!(decode_frame(&bytes, 8, 8, full).is_err());
        let bytes = encoded(full);
        assert!(sniff_codec(&bytes[..bytes.len() - 2]).is_none());
        let first = bytes.windows(2).position(|w| w == [255, 218]).unwrap();
        for (start, end, shift) in [(0, 0, 0x10), (1, 5, 0), (0, 1, 0), (0, 0, 14)] {
            let mut bad = bytes.clone();
            bad[first + 7..first + 10].copy_from_slice(&[start, end, shift]);
            assert!(sniff_codec(&bad).is_none());
            assert!(decode_frame(&bad, 8, 8, full).is_err());
        }
        let mut repeated = bytes.clone();
        repeated.splice(
            bytes.len() - 2..bytes.len() - 2,
            bytes[first..first + 10].iter().copied().chain([0]),
        );
        assert!(sniff_codec(&repeated).is_none());
        assert!(decode_frame(&repeated, 8, 8, full).is_err());
    }
}

#[test]
fn lossless_rejects_reserved_sos_fields() {
    let uid = JPEG_LOSSLESS_ARITHMETIC;
    let bytes = encoded(uid);
    let sos = bytes.windows(2).position(|w| w == [255, 218]).unwrap();
    for (offset, value) in [
        (6, 1),
        (6, 0x40),
        (7, 0),
        (7, 8),
        (8, 1),
        (9, 0x10),
        (
            9,
            bytes[bytes.windows(2).position(|w| w == [255, 203]).unwrap() + 4],
        ),
    ] {
        let mut bad = bytes.clone();
        bad[sos + offset] = value;
        assert!(sniff_codec(&bad).is_none());
        assert!(decode_frame(&bad, 8, 8, uid).is_err());
    }
}

#[test]
fn merged_refinement_requires_matching_history_across_the_entire_band() {
    // Header-only sniffing. The two initial AC bands meet at coefficients 5/6.
    for second_low in [1, 2] {
        let mut bytes = vec![255, 216, 255, 194, 0, 11, 8, 0, 8, 0, 8, 1, 7, 17, 0];
        for (start, end, shift) in [(0, 0, 0), (1, 5, 1), (6, 63, second_low), (3, 9, 0x10)] {
            bytes.extend([255, 218, 0, 8, 1, 7, 0, start, end, shift, 0]);
        }
        bytes.extend([255, 217]);
        assert_eq!(sniff_codec(&bytes).is_some(), second_low == 1);
    }
}
