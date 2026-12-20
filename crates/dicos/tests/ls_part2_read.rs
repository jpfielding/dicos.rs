#![cfg(feature = "jpegls-decode")]

use dicos::codec_registry::{decode_frame_sniffed, sniff_codec};

#[test]
fn sniff_extended_golomb_scan() {
    // Isolate the second scan of pure_jpegls/tests/part2_feature.rs,
    // removing the external mapping selector to expose the stored samples.
    let frame = [
        255, 216, 255, 249, 0, 11, 8, 0, 1, 0, 2, 1, 2, 17, 0, 255, 248, 0, 4, 5, 1, 255, 218, 0,
        8, 1, 2, 0, 0, 0, 0, 45, 255, 217,
    ];
    // Cargo may enable Part 2 on the backend through a different dependency.
    // The standalone registry still follows the feature requested on dicos.
    if cfg!(feature = "jpegls-part2") {
        assert_eq!(decode_frame_sniffed(&frame, 2, 1).unwrap(), [3, 4]);
    } else {
        assert!(sniff_codec(&frame).is_none());
    }
}
