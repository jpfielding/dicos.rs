use super::{dataset, transcode};
use dicos::{tag, transfer, GrayImage};

#[test]
#[ignore = "requires DCMTK RLE, JPEG and JPEG-LS tools"]
fn signed_extrema_both_directions() {
    for bits in [8, 12, 16] {
        let half = 1i32 << (bits - 1);
        let frames = [0, 1].map(|frame| {
            let samples = (0..23 * 13)
                .map(|i| {
                    let value = match (i + frame) % 11 {
                        0 => -half,
                        1 => half - 1,
                        2 => -1,
                        3 => 0,
                        _ => (i * 40503 + frame * 31) % (2 * half) - half,
                    };
                    value as i16
                })
                .collect();
            GrayImage::from_data(23, 13, samples).unwrap()
        });
        let mut native = dataset();
        native
            .set_signed_gray_frames(&frames, bits, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        for (uid, encoder, args, decoder) in [
            (
                transfer::JPEG_LOSSLESS_FIRST_ORDER,
                "dcmcjpeg",
                &["+e1"][..],
                "dcmdjpeg",
            ),
            (
                transfer::JPEG_LOSSLESS,
                "dcmcjpeg",
                &["+el", "+sv", "6"][..],
                "dcmdjpeg",
            ),
            (transfer::JPEG_LS_LOSSLESS, "dcmcjpls", &[][..], "dcmdjpls"),
            (transfer::RLE_LOSSLESS, "dcmcrle", &[][..], "dcmdrle"),
        ] {
            let compressed = transcode(encoder, args, &native);
            assert_eq!(compressed.get_string(tag::TRANSFER_SYNTAX_UID), Some(uid));
            let mut rust = dataset();
            rust.set_signed_gray_frames(&frames, bits, uid).unwrap();
            assert_eq!(rust.get_string(tag::TRANSFER_SYNTAX_UID), Some(uid));
            let decoded = transcode(decoder, &[], &rust);
            assert!(!decoded.is_encapsulated());
            for (tool, ds) in [(encoder, compressed), (decoder, decoded)] {
                assert_eq!(ds.pixel_representation(), Some(1), "{tool} {bits}");
                assert_eq!(ds.get_u16(tag::BITS_STORED), Some(bits), "{tool} {bits}");
                for (index, expected) in frames.iter().enumerate() {
                    let actual = ds.gray_frame(index).unwrap();
                    assert_eq!(actual.data().len(), expected.data().len());
                    for (pixel, (&v, &wanted)) in
                        actual.data().iter().zip(expected.data()).enumerate()
                    {
                        assert_eq!(
                            v as i16, wanted,
                            "{tool} {bits} frame {index} UID {uid} pixel {pixel}"
                        );
                    }
                }
            }
        }
    }
}
