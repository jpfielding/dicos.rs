#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
use jpegls::{
    encode_image, EncodeOptions, MappingTable, NearChange, PlanarEncoder, PresetParameters,
};

#[test]
fn changing_mapped_strips_allow_correction_before_output() {
    for external in [false, true] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.external_mapping_tables = external;
        opts.mapping_tables = vec![Some(MappingTable::new(1, 1, (0..=128).collect()).unwrap()); 2];
        opts.presets = Some(PresetParameters {
            max_value: 128,
            ..Default::default()
        });
        opts.near_changes = vec![NearChange {
            row: 2,
            near: 2,
            near_run: 2,
            presets: Some((
                PresetParameters {
                    max_value: 255,
                    ..Default::default()
                },
                0,
            )),
        }];
        let mut expected = Vec::new();
        encode_image(&[1, 0, 125, 0, 0, 125], 1, 3, 2, &opts, &mut expected).unwrap();
        let mut bytes = Vec::new();
        let mut enc = PlanarEncoder::new(1, 3, 2, &opts, &mut bytes).unwrap();
        assert!(matches!(
            enc.encode_plane(&[256, 0, 125]),
            Err(jpegls::CodecError::InvalidParameter {
                name: "precision",
                ..
            })
        ));
        assert!(enc.encode_plane(&[129, 0, 125]).is_err());
        assert!(enc.encode_plane(&[1, 0, 129]).is_err());
        enc.encode_plane(&[1, 0, 125]).unwrap();
        // Near-lossless reconstruction rounds 128 to an unmapped 130.
        assert!(enc.encode_plane(&[0, 0, 128]).is_err());
        assert_eq!(enc.bytes_written(), 0);
        enc.encode_plane(&[0, 0, 125]).unwrap();
        enc.finish().unwrap();
        assert_eq!(bytes, expected);
    }
}
