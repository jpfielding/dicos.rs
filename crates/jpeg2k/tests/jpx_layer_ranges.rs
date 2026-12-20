#![cfg(feature = "encode")]
use jpeg2k::{
    encode_gray64, encode_jpx, error::CodecError, externalize_jpx, Jpeg2kOptions, JpxFile,
    JpxFragment, JpxFragmentStorage, JpxLayer,
};
use std::io;

fn plane(samples: [u64; 2]) -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    options.precision = 8;
    let mut stream = Vec::new();
    encode_gray64(&samples, 2, 1, &options, &mut stream).unwrap();
    stream
}

fn fixture() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let gray = plane([17, 235]);
    let alpha = plane([55, 160]);
    let mut layer = JpxLayer::new(&gray);
    layer.alpha_codestream = Some(&alpha);
    let mut inline = Vec::new();
    encode_jpx(&[layer], 2, 1, None, &mut inline).unwrap();
    let index = externalize_jpx(
        &inline,
        &[
            &[JpxFragment {
                url: "gray",
                offset: 0,
                length: gray.len() as u32,
            }],
            &[JpxFragment {
                url: "alpha",
                offset: 91,
                length: alpha.len() as u32,
            }],
        ],
        JpxFragmentStorage::Local,
    )
    .unwrap();
    (index, gray, alpha)
}

#[test]
fn bound_gray_and_ranged_opacity_share_the_layer_budget() {
    let (index, gray, alpha) = fixture();
    let mut file = JpxFile::parse(&index).unwrap();
    file.resolve_references(|name| (name == "gray").then_some(gray.as_slice()));
    let budget = gray.len() + alpha.len();
    assert!(file
        .decode_layer_rgba_with_ranges(0, budget - 1, Default::default(), |_, _, _| unreachable!())
        .is_err());
    let mut reads = 0;
    let mut read = |name: &str, offset: u64, dst: &mut [u8]| {
        assert_eq!((name, offset), ("alpha", 91));
        reads += 1;
        dst.copy_from_slice(&alpha);
        Ok(())
    };
    let expected = [[17, 17, 17, 55], [235, 235, 235, 160]];
    let rgba = file
        .decode_layer_rgba_with_ranges(0, budget, Default::default(), &mut read)
        .unwrap();
    assert_eq!(rgba, expected);
    let normalized = file
        .decode_layer_rgba_f32_with_ranges(0, budget, Default::default(), &mut read)
        .unwrap();
    assert_eq!(normalized, expected.map(|p| p.map(|v| f32::from(v) / 255.)));
    assert_eq!(reads, 2);
    assert!(file
        .decode_layer_rgba(0, budget, Default::default())
        .is_err());
}

#[test]
fn second_source_read_failure_preserves_io_error() {
    let (index, gray, alpha) = fixture();
    let file = JpxFile::parse(&index).unwrap();
    let mut reads = Vec::new();
    let result = file.decode_layer_rgba_f32_with_ranges(
        0,
        gray.len() + alpha.len(),
        Default::default(),
        |name, _, dst| {
            reads.push(name.to_owned());
            if name == "alpha" {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            dst.copy_from_slice(&gray);
            Ok(())
        },
    );
    assert!(matches!(result, Err(CodecError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof));
    assert_eq!(reads, ["gray", "alpha"]);
}
