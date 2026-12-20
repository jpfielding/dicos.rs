#![cfg(feature = "encode")]
use jpeg2k::{rate, ComponentPlane, Jpeg2kOptions, PlanarImage};

#[test]
fn signed_endpoint_needs_an_interior_mantissa() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    // The signed minimum overflows reversible coding. The second sample
    // lands at the midpoint of a 192-unit step, but not a 128-unit step.
    let image = PlanarImage {
        width: 2,
        height: 1,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 2,
            height: 1,
            precision: 38,
            signed: true,
            sampling: (1, 1),
            samples: vec![(-(1i64 << 37)) as u64, 2592],
        }],
    };
    let result = rate::encode_planar_psnr(&image, &opts, &[235.]).unwrap();
    assert!(result.psnr[0].is_infinite());
    assert_eq!(
        jpeg2k::decode_planar64(&result.bytes, Default::default()).unwrap(),
        image
    );
    assert!(rate::encode_planar_psnr(&image, &opts, &[0.]).is_err());
}
