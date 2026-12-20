#![cfg(feature = "encode")]
//! OpenJPEG must skip both XML and XMP UUID boxes without changing pixels.
use jpeg2k::{
    encode_jp2_planar, visit_jp2_metadata, ComponentPlane, Jp2ColorSpace, Jp2Metadata,
    Jpeg2kOptions, PlanarImage,
};
use std::{fs, process::Command};

#[test]
fn openjpeg_decodes_jp2_with_xml_and_xmp() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let pixels: Vec<u8> = (0..31 * 19).map(|i| (37 * i + i / 31) as u8).collect();
    let image = PlanarImage {
        width: 31,
        height: 19,
        origin: (0, 0),
        components: vec![ComponentPlane {
            width: 31,
            height: 19,
            sampling: (1, 1),
            precision: 8,
            signed: false,
            samples: pixels.iter().copied().map(u16::from).collect(),
        }],
    };
    let xml = b"<image id='42'/>";
    let xmp_id = 0xbe7acfcb_97a9_42e8_9c71_999491e3afacu128.to_be_bytes();
    let xmp = br##"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/></x:xmpmeta>"##;
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 2;
    options.jp2_metadata = vec![
        Jp2Metadata::Xml(xml.to_vec()),
        Jp2Metadata::Uuid(xmp_id, xmp.to_vec()),
    ];
    let mut bytes = Vec::new();
    encode_jp2_planar(&image, Jp2ColorSpace::Gray, &options, &mut bytes).unwrap();
    let mut boxes = Vec::new();
    visit_jp2_metadata(&bytes, |item| boxes.push(item)).unwrap();
    assert_eq!(
        boxes,
        [
            Jp2Metadata::Xml(xml.as_slice()),
            Jp2Metadata::Uuid(xmp_id, xmp.as_slice())
        ]
    );

    let dir = std::env::temp_dir().join(format!("dicos_jp2_metadata_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("image.jp2"), bytes).unwrap();
    let output = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "image.jp2", "-o", "image.raw"])
        .output();
    let decoded = fs::read(dir.join("image.raw"));
    fs::remove_dir_all(&dir).unwrap();
    let output = output.expect("run opj_decompress");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(decoded.unwrap(), pixels);
}
