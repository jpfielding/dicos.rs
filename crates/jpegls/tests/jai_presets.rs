#![cfg(feature = "encode")]
use jpegls::{
    decode_image, encode_image, EncodeOptions, InterleaveMode, PresetParameters, ScanSpec,
};

#[test]
fn jai_preserves_overrides_and_updates_default_thresholds_per_scan() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(16);
    opts.jai_presets = true;
    opts.presets = Some(PresetParameters {
        max_value: 5000,
        thresholds: [10, 0, 0],
        reset: 96,
    });
    opts.scans = [0, 2, 2]
        .into_iter()
        .enumerate()
        .map(|(index, near)| ScanSpec {
            components: vec![index],
            interleave_mode: InterleaveMode::Planar,
            near,
            point_transform: 0,
        })
        .collect();
    let samples = [0, 20, 150, 4000].repeat(3);
    let mut bytes = Vec::new();
    encode_image(&samples, 4, 1, 3, &opts, &mut bytes).unwrap();
    let markers: Vec<_> = bytes
        .windows(15)
        .filter(|m| m.starts_with(&[0xff, 0xf8, 0, 13, 1]))
        .map(|m| {
            m[5..]
                .chunks_exact(2)
                .map(|v| u16::from_be_bytes([v[0], v[1]]))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        markers,
        [vec![5000, 10, 67, 276, 96], vec![5000, 10, 77, 290, 96]]
    );
    let decoded = decode_image(&bytes).unwrap();
    opts.jai_presets = false;
    bytes.clear();
    encode_image(&samples, 4, 1, 3, &opts, &mut bytes).unwrap();
    assert_eq!(decoded.samples, decode_image(&bytes).unwrap().samples);
}
