#![cfg(feature = "encode")]
use jpegls::{
    decode_image, decode_indices, decode_indices_with_options, decode_mapped_image,
    decode_mapped_image_with_options, encode_image, encode_mapping_tables, encode_sampled_image,
    DecodeImageOptions, EncodeOptions, InterleaveMode, MappingTable, ScanSpec,
};

fn table(id: u8, shift: u8) -> MappingTable {
    MappingTable::new(id, 1, (0..=255u8).map(|v| v.wrapping_add(shift)).collect()).unwrap()
}

#[test]
fn native_indices_in_frame_order_before_external_tables_arrive() {
    let mut opts = EncodeOptions::default();
    opts.component_ids = vec![40, 7, 90];
    opts.scans = [2, 0, 1]
        .map(|i| ScanSpec {
            components: vec![i],
            interleave_mode: InterleaveMode::Planar,
            point_transform: 0,
            near: 0,
        })
        .to_vec();
    let external = table(1, 10);
    opts.mapping_tables = vec![Some(table(9, 20)), None, Some(external.clone())];
    opts.external_mapping_table_ids = vec![1];
    let pixels = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    let mut data = Vec::new();
    encode_sampled_image(&pixels, 3, 2, &[(2, 2), (1, 2), (1, 1)], &opts, &mut data).unwrap();
    assert!(decode_image(&data).is_err());
    assert!(decode_mapped_image(&data).is_err());
    assert!(decode_indices(&data[..data.len() - 2]).is_err());
    let mut budget = DecodeImageOptions {
        max_decoded_bytes: 23,
    };
    assert!(decode_indices_with_options(&data, &budget).is_err());
    budget.max_decoded_bytes = 24;
    let raw = decode_indices_with_options(&data, &budget).unwrap();
    assert_eq!(raw.image().samples, pixels);
    assert_eq!(raw.image().component_ids, opts.component_ids);
    assert_eq!(raw.selectors(), [9, 0, 1]);
    assert_eq!(raw.image().planes[2].width, 2);
    assert_eq!(raw.image().planes[2].height, 1);
    assert!(decode_indices(&data).unwrap().resolve(&[]).is_err());
    // Enough entries for the indices but not for the declared MAXVAL.
    let short = MappingTable::new(1, 1, vec![0; 13]).unwrap();
    assert!(decode_indices(&data).unwrap().resolve(&[short]).is_err());
    let resolved = raw.resolve(&[external]).unwrap();
    assert_eq!(resolved.tables(), opts.mapping_tables);
    assert!(resolved.entries(1).is_none());
    assert!(resolved.entries(2).unwrap().eq([&[21u8][..], &[22u8][..]]));
}

#[test]
fn later_definition_does_not_resolve_an_earlier_scan() {
    let external = table(7, 1);
    let embedded = table(7, 2);
    let mut opts = EncodeOptions::default();
    opts.external_mapping_tables = true;
    opts.mapping_tables = vec![Some(external.clone()); 2];
    let mut data = vec![];
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut data).unwrap();
    let pos = data.windows(2).rposition(|w| w == [255, 218]).unwrap();
    let mut tables = vec![];
    encode_mapping_tables(std::slice::from_ref(&embedded), &mut tables).unwrap();
    data.splice(pos..pos, tables[2..tables.len() - 2].iter().copied());
    let raw = decode_indices(&data).unwrap();
    assert_eq!(raw.selectors(), [7, 7]);
    assert!(decode_indices(&data).unwrap().resolve(&[]).is_err());
    let one_shot = decode_mapped_image_with_options(
        &data,
        &Default::default(),
        std::slice::from_ref(&external),
    )
    .unwrap();
    let resolved = raw.resolve(std::slice::from_ref(&external)).unwrap();
    assert_eq!(resolved.image(), one_shot.image());
    assert_eq!(resolved.tables(), one_shot.tables());
    assert_eq!(resolved.tables(), [Some(external), Some(embedded)]);
}
