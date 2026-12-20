#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_partial_planar64, decode_planar64, encode_jp2_planar, packet_index, ComponentPlane,
    DecodeOptions, Jp2ColorSpace, Jpeg2kOptions, PlanarImage,
};

fn jph() -> (Vec<u8>, DecodeOptions) {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 2;
    let image = PlanarImage {
        width: 64,
        height: 64,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 64,
            height: 64,
            sampling: (1, 1),
            precision: 12,
            signed: false,
            samples: (0..4096u32)
                .map(|x| ((x * x + 91 * x) % 4096) as u16)
                .collect(),
        }],
    };
    let mut data = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Gray, &opts, &mut data).unwrap();
    assert_eq!(&data[16..32], b"ftypjph \0\0\0\0jph ");
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    (data, decode)
}

#[test]
fn partial_jph_requires_requested_resolution() {
    let (data, full) = jph();
    let mut reduced = full;
    reduced.reduce = 1;
    let end = packet_index(&data, full)
        .unwrap()
        .iter()
        .filter(|p| p.resolution < 2)
        .map(|p| p.range.end)
        .max()
        .unwrap();
    assert!(end < data.len() - 2);
    let expected = decode_planar64(&data, reduced).unwrap();
    for cut in [end, end + 1] {
        let prefix = &data[..cut];
        assert!(decode_planar64(prefix, reduced).is_err());
        assert!(decode_partial_planar64(prefix, full).is_err());
        assert_eq!(decode_partial_planar64(prefix, reduced).unwrap(), expected);
    }
    assert!(decode_partial_planar64(&data[..end - 1], reduced).is_err());
}

#[test]
fn partial_jph_preserves_brand_and_header_checks() {
    let (data, opts) = jph();
    let prefix = &data[..data.len() - 2];
    let ihdr = data.windows(4).position(|x| x == b"ihdr").unwrap() + 4;
    for index in [20, 27, 28, ihdr + 3, ihdr + 7, ihdr + 10] {
        let mut bad = prefix.to_vec();
        bad[index] ^= 1;
        assert!(
            decode_partial_planar64(&bad, opts).is_err(),
            "offset {index}"
        );
    }
    assert!(decode_partial_planar64(prefix, DecodeOptions::default()).is_err());
    assert_eq!(
        decode_partial_planar64(prefix, opts).unwrap(),
        decode_planar64(&data, opts).unwrap()
    );
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_jph_prefixes_with_open_ended_codestream_boxes() {
    let dir = std::path::PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap())
        .join("testfiles_jph");
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    for id in 1..=10 {
        let data = std::fs::read(dir.join(format!("file{id}_b11.jph"))).unwrap();
        let prefix = data.strip_suffix(&[255, 217]).unwrap();
        let actual =
            decode_partial_planar64(prefix, opts).unwrap_or_else(|e| panic!("file {id}: {e}"));
        assert!(actual == decode_planar64(&data, opts).unwrap(), "file {id}");
        let tile = jpeg2k::decode_partial_tile64(prefix, opts, 0).unwrap();
        assert!(
            tile == jpeg2k::decode_tile64(&data, opts, 0).unwrap(),
            "tile 0 of file {id}"
        );
    }
}
