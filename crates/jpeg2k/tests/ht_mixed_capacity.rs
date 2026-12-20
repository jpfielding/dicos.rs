#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar64, encode_planar64, ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage,
    RegionOfInterest,
};

#[test]
fn default_block_retry_preserves_sparse_rectangular_shift() {
    let dense = ComponentPlane {
        width: 64,
        height: 128,
        precision: 27,
        signed: false,
        sampling: (1, 1),
        samples: vec![0; 64 * 128],
    };
    let mut sparse = dense.clone();
    sparse.samples.fill(1 << 26);
    sparse.samples[0] = 0;
    let image = PlanarImage {
        width: 64,
        height: 128,
        origin: (0, 0),
        components: vec![dense, sparse],
    };

    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..64,
        y: 0..128,
        component: None,
    });
    let mut style = opts.default_coding();
    style.cb_width_exp = 5;
    style.cb_height_exp = 7;
    opts.component_coding[1] = Some(style);

    let encode = |opts: &Jpeg2kOptions| {
        let mut stream = Vec::new();
        encode_planar64(&image, opts, &mut stream).unwrap();
        stream
    };
    let automatic = encode(&opts);
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    assert_eq!(decode_planar64(&automatic, decode).unwrap(), image);

    // Only the first component needs smaller blocks. The sparse second
    // component should retain its original RGN marker and encoded samples.
    opts.cb_width_exp = 5;
    opts.cb_height_exp = 5;
    let manual = encode(&opts);
    let shift = |stream: &[u8]| {
        let marker = stream
            .windows(5)
            .position(|w| w == [255, 94, 0, 5, 1])
            .unwrap();
        stream[marker + 6]
    };
    assert_eq!(shift(&automatic), shift(&manual));
    assert!(automatic == manual);
}

#[test]
fn mixed_retries_leave_unaffected_rectangular_component_alone() {
    let dense = ComponentPlane {
        width: 128,
        height: 128,
        precision: 27,
        signed: false,
        sampling: (1, 1),
        samples: vec![0; 128 * 128],
    };
    let mut sparse = dense.clone();
    sparse.samples.fill(1 << 26);
    sparse.samples[3] = 1;
    let image = PlanarImage {
        width: 128,
        height: 128,
        origin: (0, 0),
        components: vec![dense.clone(), dense, sparse],
    };
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..128,
        y: 0..128,
        component: None,
    });
    for (c, w, h) in [(1, 5, 7), (2, 7, 5)] {
        let mut style = opts.default_coding();
        style.cb_width_exp = w;
        style.cb_height_exp = h;
        opts.set_component_coding(c, Some(style)).unwrap();
    }
    let mut stream = Vec::new();
    encode_planar64(&image, &opts, &mut stream).unwrap();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    assert_eq!(decode_planar64(&stream, decode).unwrap(), image);
    let shift = |c| {
        let offset = stream
            .windows(5)
            .position(|w| w == [255, 94, 0, 5, c])
            .unwrap();
        stream[offset + 6]
    };
    assert_eq!(shift(1), 1);
    assert_eq!(shift(2), shift(0));
    assert!(shift(2) > 1);
}
