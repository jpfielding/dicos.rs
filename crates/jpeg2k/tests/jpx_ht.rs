#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{encode_gray64, encode_jpx, DecodeOptions, Jpeg2kOptions, JpxFile, JpxLayer};

fn gray(ht: bool) -> Vec<u8> {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = ht;
    opts.precision = 8;
    opts.num_decomp_levels = 0;
    let mut out = vec![];
    encode_gray64(&[255, 0], 2, 1, &opts, &mut out).unwrap();
    out
}

fn features(out: &[u8]) -> Vec<u16> {
    let start = out.windows(4).position(|v| v == b"rreq").unwrap() + 4;
    let width = usize::from(out[start]);
    let count = start + 1 + 2 * width;
    let n = usize::from(u16::from_be_bytes(
        out[count..count + 2].try_into().unwrap(),
    ));
    out[count + 2..]
        .chunks_exact(2 + width)
        .take(n)
        .map(|v| u16::from_be_bytes([v[0], v[1]]))
        .collect()
}

#[test]
fn ht_requirements_follow_all_layers() {
    for modes in [&[false][..], &[true], &[true, false], &[false, true]] {
        let streams: Vec<_> = modes.iter().map(|&ht| gray(ht)).collect();
        let layers: Vec<_> = streams.iter().map(|s| JpxLayer::new(s)).collect();
        let mut out = vec![];
        encode_jpx(&layers, 2, 1, None, &mut out).unwrap();
        let flags = features(&out);
        assert_eq!(flags.contains(&86), modes.contains(&true));
        assert!(flags.contains(&5));
        let file = JpxFile::parse(&out).unwrap();
        for (i, &ht) in modes.iter().enumerate() {
            assert_eq!(&*file.codestream(i, out.len()).unwrap(), &streams[i]);
            let mut opts = DecodeOptions::default();
            opts.high_throughput = ht;
            let rgba = file.decode_layer_rgba_f32(i, out.len(), opts).unwrap();
            assert_eq!(rgba, [[1.; 4], [0., 0., 0., 1.]]);
        }
    }
}

#[test]
fn registered_ht_alpha_sets_part_15_flag() {
    let color = gray(false);
    let alpha = gray(true);
    let mut layer = JpxLayer::new(&color);
    layer.alpha_codestream = Some(&alpha);
    let mut out = vec![];
    encode_jpx(&[layer], 2, 1, None, &mut out).unwrap();
    assert!(features(&out).contains(&86));
    let file = JpxFile::parse(&out).unwrap();
    assert_eq!(file.layer_dimensions(0, out.len()).unwrap(), (2, 1));
    assert_eq!(&*file.codestream(0, out.len()).unwrap(), &color);
    assert_eq!(&*file.codestream(1, out.len()).unwrap(), &alpha);
    assert!(file
        .decode_layer_rgba_f32(0, out.len(), Default::default())
        .is_err());
    let auto = file.with_automatic_block_coding();
    let image = auto
        .decode_layer_rgba_f32(0, out.len(), Default::default())
        .unwrap();
    assert_eq!(image, [[1.; 4], [0.; 4]]);
}

#[test]
fn mixed_animation_selects_each_stream_independently() {
    let classic = gray(false);
    let ht = gray(true);
    let mut a = JpxLayer::new(&ht);
    let mut b = JpxLayer::new(&classic);
    a.duration = Some(std::time::Duration::from_millis(1));
    b.duration = None;
    let mut out = vec![];
    encode_jpx(&[a, b], 2, 1, Some(0), &mut out).unwrap();
    let file = JpxFile::parse(&out).unwrap().with_automatic_block_coding();
    let frames = file
        .animation_f32(out.len(), 2, Default::default())
        .unwrap()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 2);
    for f in frames {
        assert_eq!(f.pixels, [[1.; 4], [0., 0., 0., 1.]]);
    }
}
