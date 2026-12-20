#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jpx, encode_planar32, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, PlanarImage,
};
use std::time::Duration;

fn stream(planes: &[&[u32]], bits: u8) -> Vec<u8> {
    let width = planes[0].len() as u32;
    let image = PlanarImage {
        origin: (0, 0),
        width,
        height: 1,
        components: planes
            .iter()
            .map(|values| ComponentPlane {
                width,
                height: 1,
                signed: false,
                precision: bits,
                sampling: (1, 1),
                samples: values.to_vec(),
            })
            .collect(),
    };
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut bytes = vec![];
    encode_planar32(&image, &options, &mut bytes).unwrap();
    bytes
}

#[test]
fn registered_alpha_reuse_chains_keep_original_crop() {
    let gray = stream(&[&[255, 0]], 8);
    let alpha = stream(&[&[255, 128]], 8);
    let other = stream(&[&[0]], 8);
    let mut a = JpxLayer::new(&gray);
    a.alpha_codestream = Some(&alpha);
    a.crop = Some((0, 0, 1, 1));
    a.duration = Some(Duration::from_millis(2));
    a.persist = false;
    let mut b = JpxLayer::new(&other);
    b.duration = a.duration;
    b.persist = false;
    let mut c = JpxLayer::reuse(0);
    c.duration = a.duration;
    c.persist = false;
    let mut d = JpxLayer::reuse(2);
    d.offset = (1, 0);
    d.duration = None;
    let mut out = vec![];
    encode_jpx(&[a, b, c, d], 2, 1, Some(0), &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(file.layer_count(), 2);
    assert_eq!(file.codestream_count(), 3);
    let frames = file
        .animation_f32(out.len(), 4, Default::default())
        .unwrap()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0].pixels, [[1.; 4], [0.; 4]]);
    assert_eq!(frames[1].pixels, [[0., 0., 0., 1.], [0.; 4]]);
    assert_eq!(frames[2].pixels, [[1.; 4], [0., 0., 0., 128. / 255.]]);
    assert_eq!(frames[3].pixels, [[0.; 4], [1.; 4]]);
}

#[test]
fn invalid_reuse_and_opacity_fail_before_output() {
    let gray = stream(&[&[255, 0]], 8);
    let short = stream(&[&[0]], 8);
    let a = JpxLayer::new(&gray);
    let mut bad = a;
    bad.alpha_codestream = Some(&short);
    for draws in [
        vec![bad],
        vec![JpxLayer::reuse(0)],
        vec![a, JpxLayer::reuse(0), JpxLayer::reuse(0)],
    ] {
        let mut out = vec![];
        assert!(encode_jpx(&draws, 2, 1, None, &mut out).is_err());
        assert!(out.is_empty());
    }
}
