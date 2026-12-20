#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, encode_planar64, rate, ComponentPlane, DecodeOptions, Jpeg2kOptions,
    PlanarImage,
};
use std::num::NonZeroU16;

fn image() -> PlanarImage<u64> {
    PlanarImage {
        width: 65,
        height: 49,
        origin: (0, 0),
        components: (0..2)
            .map(|c| ComponentPlane {
                width: 65,
                height: 49,
                precision: 10,
                signed: false,
                sampling: (1, 1),
                samples: (0..65 * 49u64)
                    .map(|i| (i * i + (17 + c * 32) * i) % 1024)
                    .collect(),
            })
            .collect(),
    }
}

#[test]
fn part1_rate_targets_keep_each_components_resolution() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 3;
    let mut second = opts.default_coding();
    second.num_decomp_levels = 2;
    opts.set_component_coding(1, Some(second)).unwrap();
    let mut baseline = vec![];
    encode_planar64(&image, &opts, &mut baseline).unwrap();
    opts.set_resolution_layers(&[2, 1]).unwrap();
    assert!(!opts.high_throughput);
    let limits = [2000, 5000, 0];
    let capped = rate::encode_planar_layer_bytes(&image, &opts, &limits).unwrap();
    assert_eq!(capped.preview_layers, [2, 1]);
    assert!(capped.layer_bytes[0] <= limits[0]);
    assert!(capped.layer_bytes[1] <= limits[1]);
    let quality = rate::encode_planar_psnr(&image, &opts, &[3., 5., 0.]).unwrap();
    assert_eq!(quality.bytes, capped.bytes);
    for (layer, reduction) in [(1, 2), (2, 1), (3, 0)] {
        let mut decode = DecodeOptions::default();
        decode.reduce = reduction;
        let expected = decode_planar64(&baseline, decode).unwrap();
        decode.max_layers = NonZeroU16::new(layer);
        assert_eq!(decode_planar64(&capped.bytes, decode).unwrap(), expected);
        if layer > 1 {
            decode.max_layers = NonZeroU16::new(layer - 1);
            let earlier = decode_planar64(&capped.bytes, decode).unwrap();
            for (a, b) in earlier.components.iter().zip(&expected.components) {
                assert_ne!(a.samples, b.samples);
            }
        }
    }
    assert_eq!(
        decode_planar64(&capped.bytes, Default::default()).unwrap(),
        image
    );
}

#[test]
fn undecomposed_component_is_complete_in_first_layer() {
    let image = image();
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    let mut second = opts.default_coding();
    second.num_decomp_levels = 0;
    opts.set_component_coding(1, Some(second)).unwrap();
    opts.set_resolution_layers(&[2, 1]).unwrap();
    let mut stream = vec![];
    encode_planar64(&image, &opts, &mut stream).unwrap();
    let mut decode = DecodeOptions::default();
    decode.max_layers = NonZeroU16::new(1);
    let preview = decode_planar64(&stream, decode).unwrap();
    assert_eq!(preview.components[1], image.components[1]);
    assert_ne!(preview.components[0], image.components[0]);
}
