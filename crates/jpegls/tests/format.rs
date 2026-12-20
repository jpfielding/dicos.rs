#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_mapping_tables, read_stream_info, EncodeOptions, MappingTable,
    StreamFormat::*,
};

#[test]
fn external_table_in_later_scan() {
    let table = MappingTable::new(19, 1, (0..=255).collect()).unwrap();
    let mut bytes = Vec::new();
    encode_mapping_tables(std::slice::from_ref(&table), &mut bytes).unwrap();
    let info = read_stream_info(&bytes).unwrap();
    assert_eq!(info.format, AbbreviatedTableSpecification);
    assert!(info.component_ids.is_empty() && info.scans.is_empty());
    for external in [true, false] {
        for arithmetic in [true, false] {
            if arithmetic && !cfg!(feature = "part2") {
                continue;
            }
            let mut opts = EncodeOptions::default();
            opts.precision = Some(8);
            opts.defer_height = true;
            opts.arithmetic = arithmetic;
            opts.restart_interval_rows = 2;
            opts.mapping_tables = vec![None, Some(table.clone())];
            opts.external_mapping_tables = external;
            bytes.clear();
            encode_image(&(0..40).collect::<Vec<_>>(), 4, 5, 2, &opts, &mut bytes).unwrap();
            let info = read_stream_info(&bytes).unwrap();
            assert_eq!(
                info.format,
                if external {
                    AbbreviatedImageData
                } else {
                    Interchange
                }
            );
            assert_eq!(info.scans.len(), 2);
            assert_eq!(info.scans[0].mapping_selectors, [0]);
            assert_eq!(info.scans[1].mapping_selectors, [19]);
            assert_eq!(info.scans[1].spec.components, [1]);
            assert_eq!(info.scans[1].parameters.restart_interval_rows, 2);
            assert!(read_stream_info(&bytes[..bytes.len() - 2]).is_err());
        }
    }
}

#[test]
fn skips_entropy_but_checks_component_coverage() {
    let mut bytes = Vec::new();
    encode_image(&[3; 16], 4, 2, 2, &EncodeOptions::default(), &mut bytes).unwrap();
    let scans: Vec<_> = bytes
        .windows(2)
        .enumerate()
        .filter_map(|(i, b)| (b == [255, 218]).then_some(i))
        .collect();
    bytes[scans[0] + 10..scans[1]].fill(0);
    assert_eq!(read_stream_info(&bytes).unwrap().format, Interchange);
    bytes[scans[1] + 5] = bytes[scans[0] + 5];
    assert!(read_stream_info(&bytes).is_err());
}
