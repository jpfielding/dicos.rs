#![cfg(feature = "encode")]
use jpeg2k::{profile::Profile, ComponentPlane, PlanarImage};

const IMF: Profile = Profile::Imf2K { reversible: true };

#[test]
fn packed_sample_rate_boundary() {
    let pixels = vec![[0; 3]; 32 * 32];
    let encode = |rate| IMF.encode_imf_rational(&pixels, 32, 32, 1, 0, rate);
    let expected = IMF.encode_imf(&pixels, 32, 32, 1, 0, 30).unwrap();
    assert_eq!(encode((30000, 1001)).unwrap(), expected);
    assert_eq!(encode((65_000_000, 3072)).unwrap(), expected);
    assert!(encode((65_000_001, 3072)).is_err());
    assert!(encode((1, 0)).is_err());
    assert!(encode((0, 1)).is_err());
    let wide = IMF
        .encode_imf_rational(&pixels, 32, 32, 11, 9, (u32::MAX, u32::MAX))
        .unwrap();
    assert_eq!(wide, IMF.encode_imf(&pixels, 32, 32, 11, 9, 1).unwrap());
}

#[test]
fn planar_byte_rate_boundary() {
    let image = PlanarImage {
        width: 32,
        height: 32,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 32,
            height: 32,
            precision: 8,
            signed: false,
            sampling: (1, 1),
            samples: (0..1024).map(|i| i % 256).collect(),
        }],
    };
    let expected = IMF.encode_imf_planar(&image, 0, 1, 24).unwrap();
    let bytes = expected.len() as u32;
    let encode = |rate| IMF.encode_imf_planar_rational(&image, 0, 1, rate);
    assert_eq!(encode((25_000_000, bytes)).unwrap(), expected);
    assert!(encode((25_000_001, bytes)).is_err());
    assert!(encode((24, 0)).is_err());
    assert!(encode((0, 1)).is_err());
}
