use super::{dataset, transcode};
use dicos::{tag, transfer, GrayImage, JpegLsEncodeOptions};

#[test]
#[ignore = "requires dcmcjpls and dcmdjpls"]
fn near_lossless_both_directions() {
    for bits in [8, 12, 16] {
        let frames = [0, 1].map(|frame| {
            let mask = (1u32 << bits) - 1;
            let pixels = (0..37 * 19u32)
                .map(|i| match i % 37 {
                    0..=5 => 0,
                    6..=9 => mask as u16,
                    _ => ((i * 40503 + frame * 251) & mask) as u16,
                })
                .collect();
            GrayImage::from_data(37, 19, pixels).unwrap()
        });
        let mut native = dataset();
        native
            .set_gray_frames(&frames, bits, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        let mut rust = dataset();
        let mut options = JpegLsEncodeOptions::default();
        options.precision = Some(bits as u8);
        options.near = 3;
        rust.set_jpegls_gray_frames(&frames, &options).unwrap();
        let dcmtk = transcode("dcmcjpls", &["+en", "+md", "3"], &native);
        for (encoder, compressed) in [("Rust", rust), ("DCMTK", dcmtk)] {
            assert_eq!(
                compressed.get_string(tag::TRANSFER_SYNTAX_UID),
                Some(transfer::JPEG_LS_NEAR_LOSSLESS)
            );
            let reference = transcode("dcmdjpls", &[], &compressed);
            assert!(!reference.is_encapsulated());
            for (index, original) in frames.iter().enumerate() {
                let decoded = compressed.gray_frame(index).unwrap();
                assert_eq!(
                    decoded,
                    reference.gray_frame(index).unwrap(),
                    "{encoder} {bits} frame {index}"
                );
                let deviation = decoded
                    .data()
                    .iter()
                    .zip(original.data())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(
                    (1..=3).contains(&deviation),
                    "{encoder} {bits} frame {index} max deviation {deviation}"
                );
            }
        }
    }
}
