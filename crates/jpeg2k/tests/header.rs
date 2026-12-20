#![cfg(feature = "encode")]
use jpeg2k::{
    encode_jp2_planar, encode_planar, read_header, ComponentPlane, Jp2ColorSpace, Jpeg2kOptions,
    PlanarImage, ProgressionOrder,
};

fn gray() -> PlanarImage {
    PlanarImage {
        origin: (3, 1),
        width: 9,
        height: 7,
        components: vec![ComponentPlane {
            width: 9,
            height: 7,
            sampling: (1, 1),
            precision: 12,
            signed: false,
            samples: vec![321; 63],
        }],
    }
}

fn options() -> Jpeg2kOptions {
    let mut opts = Jpeg2kOptions::default();
    opts.tile_origin = (1, 0);
    opts.tile_width = 5;
    opts.tile_height = 5;
    opts.num_decomp_levels = 0;
    opts.cb_width_exp = 4;
    opts.cb_height_exp = 5;
    opts.progression = ProgressionOrder::Rpcl;
    opts
}

#[test]
fn raw_prefix_requires_first_sot_but_no_tile_data() {
    let mut image = gray();
    image.components.push(ComponentPlane {
        width: 4,
        height: 3,
        sampling: (2, 2),
        precision: 10,
        signed: true,
        samples: vec![0xffff; 12],
    });
    let mut data = Vec::new();
    let mut opts = options();
    opts.preview_layers = vec![2];
    encode_planar(&image, &opts, &mut data).unwrap();
    let end = data.windows(2).position(|m| m == [0xff, 0x90]).unwrap() + 2;
    for n in 0..end {
        assert!(read_header(&data[..n]).is_err(), "accepted {n} bytes");
    }
    for stream in [&data[..end], &data[..]] {
        let h = read_header(stream).unwrap();
        assert_eq!((h.width, h.height, h.origin), (9, 7, (3, 1)));
        assert_eq!((h.tile_width, h.tile_height, h.tile_origin), (5, 5, (1, 0)));
        assert_eq!((h.tiles_x, h.tiles_y), (3, 2));
        assert_eq!(h.progression, ProgressionOrder::Rpcl);
        assert_eq!(h.layers, 2);
        assert_eq!(h.num_decomp_levels, 0);
        assert_eq!(h.code_block_size, (16, 32));
        assert!(!h.high_throughput);
        assert_eq!(h.components.len(), 2);
        for (actual, expected) in h.components.iter().zip(&image.components) {
            assert_eq!((actual.x_rsiz, actual.y_rsiz), expected.sampling);
            assert_eq!(actual.precision, expected.precision);
            assert_eq!(actual.signed, expected.signed);
        }
    }
    // XTOsiz greater than XOsiz violates the tile grid constraints.
    data[30..34].copy_from_slice(&4u32.to_be_bytes());
    assert!(read_header(&data[..end]).is_err());
}

#[test]
fn boxed_headers_report_block_coding() {
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = options();
        opts.high_throughput = ht;
        let mut bytes = Vec::new();
        encode_jp2_planar(&gray(), Jp2ColorSpace::Gray, &opts, &mut bytes).unwrap();
        let h = read_header(&bytes).unwrap();
        assert_eq!(h.high_throughput, ht);
        assert_eq!(h.capabilities & 0x4000 != 0, ht);
        assert_eq!(h.origin, (3, 1));
        assert_eq!((h.width, h.height), (9, 7));
        assert_eq!(h.components.len(), 1);
        assert_eq!(h.components[0].precision, 12);
    }
}
