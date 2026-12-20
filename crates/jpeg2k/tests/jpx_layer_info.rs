#![cfg(feature = "encode")]
use jpeg2k::{
    encode_gray64, encode_jpx, externalize_jpx, Jpeg2kOptions, JpxFile, JpxFragment,
    JpxFragmentStorage, JpxLayer, JpxLayerInfo, JpxSource, JpxSourceInfo,
};

fn stream(width: u32, height: u32) -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut bytes = Vec::new();
    let pixels = vec![1; (width * height) as usize];
    encode_gray64(&pixels, width, height, &options, &mut bytes).unwrap();
    bytes
}

#[test]
fn identity_does_not_require_resolving_codestream_fragments() {
    let data = stream(5, 2);
    let mut layer = JpxLayer::new(&data);
    layer.crop = Some((1, 0, 2, 1));
    let mut inline = Vec::new();
    encode_jpx(&[layer], 2, 1, None, &mut inline).unwrap();
    let fragment = JpxFragment {
        url: "pixels.j2k",
        offset: 0,
        length: data.len() as u32,
    };
    let external = externalize_jpx(&inline, &[&[fragment]], JpxFragmentStorage::Local).unwrap();
    let file = JpxFile::parse(&external).unwrap();
    assert!(file.codestream(0, data.len()).is_err());
    assert_eq!(
        file.layer_info(0, 0).unwrap(),
        JpxLayerInfo {
            width: 5,
            height: 2,
            registered: false,
            sources: vec![JpxSourceInfo {
                codestream: 0,
                width: 5,
                height: 2,
                grid: (1, 1),
                step: (1, 1),
                offset: (0, 0)
            }],
        }
    );
    assert!(file.layer_info(1, 0).is_err());
}

#[test]
fn fractional_registration_keeps_both_source_extents_and_resolved_indices() {
    let a = stream(7, 4);
    let b = stream(4, 5);
    let sources = [
        JpxSource {
            codestream: &a,
            step: (3, 3),
            offset: (1, 0),
        },
        JpxSource {
            codestream: &b,
            step: (4, 3),
            offset: (0, 2),
        },
    ];
    let layers = [JpxLayer::new(&a), JpxLayer::registered((4, 5), &sources)];
    let mut bytes = Vec::new();
    encode_jpx(&layers, 7, 4, None, &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    // The writer includes an identity CREG on the first layer, too.
    assert!(file.layer_info(0, 0).unwrap().registered);
    // Horizontal extents ceil(22/4) and ceil(16/4); vertical ceil(12/5) and ceil(17/5).
    let info = file.layer_info(1, 0).unwrap();
    assert!(info.registered);
    assert_eq!((info.width, info.height), (4, 3));
    assert_eq!(
        file.layer_dimensions(1, 0).unwrap(),
        (info.width, info.height)
    );
    assert_eq!(
        info.sources,
        [
            JpxSourceInfo {
                codestream: 1,
                width: 7,
                height: 4,
                grid: (4, 5),
                step: (3, 3),
                offset: (1, 0)
            },
            JpxSourceInfo {
                codestream: 2,
                width: 4,
                height: 5,
                grid: (4, 5),
                step: (4, 3),
                offset: (0, 2)
            },
        ]
    );
}

#[test]
fn referenced_image_header_obeys_byte_budget_without_entropy_data() {
    fn append(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend((8 + body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
    }
    let mut bytes = Vec::new();
    append(&mut bytes, b"jP  ", b"\r\n\x87\n");
    append(&mut bytes, b"ftyp", b"jpx \0\0\0\0jpx ");
    let offset = bytes.len() as u64 + 8;
    let image = [0, 0, 0, 3, 0, 0, 0, 7, 0, 1, 7, 7, 0, 0];
    append(&mut bytes, b"mdat", &image);
    let mut list = 1u16.to_be_bytes().to_vec();
    list.extend(offset.to_be_bytes());
    list.extend((image.len() as u32).to_be_bytes());
    list.extend(0u16.to_be_bytes());
    let mut reference = b"ihdr".to_vec();
    append(&mut reference, b"flst", &list);
    let mut header = Vec::new();
    append(&mut header, b"cref", &reference);
    append(&mut bytes, b"jpch", &header);
    append(&mut bytes, b"jp2c", &[0xff, 0x4f]);
    let file = JpxFile::parse(&bytes).unwrap();
    assert!(file.layer_info(0, image.len() - 1).is_err());
    let info = file.layer_info(0, image.len()).unwrap();
    assert_eq!((info.width, info.height), (7, 3));
}
