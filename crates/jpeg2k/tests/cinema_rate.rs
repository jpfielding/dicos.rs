#![cfg(feature = "encode")]
use jpeg2k::profile::Profile::*;

#[test]
fn cinema_ceiling_and_preset_identity() {
    let pixels: Vec<_> = (0..4096u32)
        .map(|i| [79, 123, 131].map(|k| ((i * k) % 4096) as u16))
        .collect();
    for profile in [Cinema2K24, Cinema2K48, Cinema4K24] {
        let original = profile.encode(&pixels, 64, 64).unwrap();
        assert!(
            original
                == profile
                    .encode_cinema(&pixels, 64, 64, original.len())
                    .unwrap()
        );
        let limit = original.len() / 2;
        let stream = profile.encode_cinema(&pixels, 64, 64, limit).unwrap();
        assert!(stream.len() <= limit);
        assert_eq!(&original[..8], &stream[..8]);
        let decoded = jpeg2k::decode_rgb(&stream, 64, 64, Default::default()).unwrap();
        assert_eq!(decoded.len(), pixels.len());
        assert!(decoded.iter().any(|pixel| pixel != &decoded[0]));
    }
    assert!(Cinema2K24.encode_cinema(&pixels, 64, 64, 1).is_err());
    assert!(Imf2K { reversible: false }
        .encode_cinema(&pixels, 64, 64, usize::MAX)
        .is_err());
}
