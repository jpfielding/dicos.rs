#![cfg(feature = "jpeg-xl-decode")]

use dicos::{
    codec_registry::{codec_for_transfer_syntax, decode_frame_sniffed},
    transfer,
};

#[test]
fn modular_grayscale_registry() {
    // Raw codestream from the 4.0.2 Modular writer, independent of writer availability.
    let frame = [
        255, 10, 8, 0, 4, 224, 7, 40, 110, 4, 8, 2, 1, 0, 140, 0, 75, 72, 88, 96, 24, 158, 1, 80,
        152, 1, 86, 12, 84, 21, 81, 85, 21, 3, 0, 3, 0, 0, 3, 0, 3, 198, 73, 61, 249, 247, 255, 4,
        128, 252, 255,
    ];
    let expected = [0, 7, 512, 8191, 32768, 65535];
    assert_eq!(decode_frame_sniffed(&frame, 3, 2).unwrap(), expected);
    #[cfg(feature = "jpeg-xl-reference-decode")]
    {
        let image = dicos::decode_jpeg_xl_rgba(&frame, 0).unwrap();
        assert_eq!((image.width(), image.height()), (3, 2));
        for (&[r, g, b, alpha], sample) in image.data().iter().zip(expected) {
            assert_eq!(alpha, 1.0);
            for channel in [r, g, b] {
                assert!((channel * 65535.0 - f32::from(sample)).abs() < 0.5);
            }
        }
    }
    for uid in [transfer::JPEG_XL_LOSSLESS, transfer::JPEG_XL] {
        let codec = codec_for_transfer_syntax(uid).unwrap();
        let image = codec.decode(&frame, 3, 2).unwrap();
        assert_eq!(image.data(), expected);
        let mut out = Vec::new();
        let result = codec.encode(&image, &mut out);
        if cfg!(feature = "jpeg-xl") {
            result.unwrap();
            assert_eq!(codec.decode(&out, 3, 2).unwrap().data(), expected);
        } else {
            assert!(matches!(result, Err(dicos::CodecError::Unsupported(_))));
            assert!(out.is_empty());
        }
    }
}
