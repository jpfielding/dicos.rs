#![cfg(feature = "encode")]
use jpegls::{
    decode_indices, encode_image, EncodeOptions, InterleaveMode, MappingTable, PlanarEncoder,
    ScanSpec,
};

const PIXELS: [u16; 12] = [0, 1, 127, 255, 64, 3, 0, 7, 128, 9, 34, 61];

fn table(id: u8) -> MappingTable {
    MappingTable::new(id, 1, (0..=255u8).map(|i| i ^ id).collect()).unwrap()
}

fn encode(opts: &EncodeOptions) -> Vec<u8> {
    let mut bytes = vec![];
    encode_image(&PIXELS, 2, 2, 3, opts, &mut bytes).unwrap();
    bytes
}

#[test]
fn shared_external_id_without_definitions_matches_supplied_tables() {
    for layout in [
        InterleaveMode::Planar,
        InterleaveMode::Line,
        InterleaveMode::Sample,
    ] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.interleave_mode = layout;
        let plain = encode(&opts);
        opts.external_mapping_selectors = vec![0; 3];
        assert_eq!(encode(&opts), plain);
        opts.external_mapping_selectors = vec![255, 0, 255];
        let data = encode(&opts);
        let mut incremental = Vec::new();
        let mut writer = PlanarEncoder::new(2, 2, 3, &opts, &mut incremental).unwrap();
        if layout == InterleaveMode::Planar {
            for plane in PIXELS.chunks_exact(4) {
                writer.encode_plane(plane).unwrap();
            }
        } else {
            writer.encode_scan(&PIXELS).unwrap();
        }
        writer.finish().unwrap();
        assert_eq!(incremental, data);
        let raw = decode_indices(&data).unwrap();
        assert_eq!(raw.image().samples, PIXELS);
        assert_eq!(raw.selectors(), [255, 0, 255]);
        assert!(decode_indices(&data).unwrap().resolve(&[]).is_err());

        opts.external_mapping_selectors.clear();
        opts.mapping_tables = vec![Some(table(255)), None, Some(table(255))];
        opts.external_mapping_tables = true;
        assert_eq!(data, encode(&opts));
        assert_eq!(
            raw.resolve(&[table(255)]).unwrap().tables(),
            opts.mapping_tables
        );
    }
}

#[test]
fn selectors_follow_frame_order_with_mixed_tables_and_reordered_scans() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.component_ids = vec![8, 3, 21];
    let order = [2, 0, 1];
    opts.scans = order
        .map(|c| ScanSpec {
            components: vec![c],
            interleave_mode: InterleaveMode::Planar,
            near: 0,
            point_transform: 0,
        })
        .to_vec();
    opts.mapping_tables = vec![Some(table(5)), Some(table(6)), None];
    opts.external_mapping_table_ids = vec![6];
    opts.external_mapping_selectors = vec![0, 0, 7];
    let data = encode(&opts);
    let mut incremental = vec![];
    let mut writer = PlanarEncoder::new(2, 2, 3, &opts, &mut incremental).unwrap();
    for c in order {
        writer.encode_plane(&PIXELS[c * 4..c * 4 + 4]).unwrap();
    }
    writer.finish().unwrap();
    assert_eq!(data, incremental);
    let raw = decode_indices(&data).unwrap();
    assert_eq!(raw.selectors(), [5, 6, 7]);
    assert_eq!(raw.image().samples, PIXELS);
    opts.external_mapping_selectors.clear();
    opts.mapping_tables[2] = Some(table(7));
    opts.external_mapping_table_ids.push(7);
    assert_eq!(data, encode(&opts));
    assert_eq!(
        raw.resolve(&[table(6), table(7)]).unwrap().tables(),
        opts.mapping_tables
    );
}

#[test]
fn invalid_selectors_fail_before_output() {
    let reject = |opts: &EncodeOptions| {
        let mut out = Vec::new();
        assert!(PlanarEncoder::new(2, 2, 3, opts, &mut out).is_err());
        assert!(out.is_empty());
        assert!(encode_image(&PIXELS, 2, 2, 3, opts, &mut out).is_err());
        assert!(out.is_empty());
    };
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.external_mapping_selectors = vec![0; 2];
    reject(&opts);
    opts.external_mapping_selectors = vec![7; 4];
    reject(&opts);
    opts.external_mapping_selectors = vec![7, 0, 0];
    opts.mapping_tables = vec![Some(table(9)), None, None];
    reject(&opts);
    opts.mapping_tables = vec![None, Some(table(7)), None];
    reject(&opts);
    opts.mapping_tables.clear();
    opts.extra_mapping_tables = vec![table(7)];
    reject(&opts);
}

#[test]
fn one_external_id_requires_one_table_size_across_scans() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.scan_parameters = [255, 127, 255]
        .map(|max_value| jpegls::ScanParameters {
            presets: jpegls::PresetParameters {
                max_value,
                ..Default::default()
            },
            restart_interval_rows: 0,
        })
        .to_vec();
    opts.external_mapping_selectors = vec![7, 8, 7];
    let data = encode(&opts);
    let small = MappingTable::new(8, 1, vec![0; 128]).unwrap();
    let decoded = decode_indices(&data)
        .unwrap()
        .resolve(&[table(7), small])
        .unwrap();
    assert_eq!(decoded.image().samples, PIXELS);

    opts.external_mapping_selectors[1] = 7;
    let mut out = Vec::new();
    assert!(PlanarEncoder::new(2, 2, 3, &opts, &mut out).is_err());
    assert!(encode_image(&PIXELS, 2, 2, 3, &opts, &mut out).is_err());
    assert!(out.is_empty());
}
