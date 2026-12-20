use jpegls::{EncodeOptions, PlanarEncoder};

/// Annex I sources use 256 × 256 full-resolution planes in frame order.
pub fn check_incremental(samples: &[u16], options: &EncodeOptions, expected: &[u8]) {
    let mut opts = options.clone();
    opts.precision = Some(8);
    let mut out = Vec::new();
    let count = u8::try_from(samples.len() / 65536).unwrap();
    jpegls::visit_metadata(expected, |_, segment| {
        panic!("unexpected metadata in Annex I scan: {segment:?}")
    })
    .unwrap();
    let info = jpegls::read_stream_info(expected).unwrap();
    assert_eq!(info.format, jpegls::StreamFormat::Interchange);
    assert_eq!(info.component_ids.len(), usize::from(count));
    let mut encoder = PlanarEncoder::new(256, 256, count, &opts, &mut out).unwrap();
    for plane in samples.chunks_exact(65536) {
        encoder.encode_plane(plane).unwrap();
    }
    encoder.finish().unwrap();
    assert!(out == expected, "incremental Annex I output differs");
}
