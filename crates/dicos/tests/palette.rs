use dicos::{
    parse_dataset, tag, transfer, write_dataset, AlphaLut, Dataset, Element, Palette,
    PaletteTransform, RgbLut, Value, Vr,
};

fn transform() -> PaletteTransform {
    PaletteTransform {
        rgb: RgbLut::Table(Palette {
            first: 0,
            bits: 16,
            entries: (0..7).map(|n| [n * 10000, 65535 - n, n % 2]).collect(),
        }),
        alpha: Some(AlphaLut::Table(vec![0, 40, 80, 120, 160, 200, 240])),
    }
}

#[test]
fn nested_transfer_tables_round_trip() {
    for segmented in [false, true] {
        let mut item = Dataset::new();
        let t = transform();
        let (seq, key, expected) = if segmented {
            item.put_string(tag::COMPONENT_TYPE, Vr::CS, "ONE_TO_RGBA");
            item.set_segmented_palette_transform(&t).unwrap();
            (
                tag::PRESENTATION_STATE_CLASSIFICATION_COMPONENT_SEQUENCE,
                tag::SEGMENTED_ALPHA_PALETTE_COLOR_LUT_DATA,
                vec![0, 1, 0, 1, 6, 240],
            )
        } else {
            item.put_string(tag::DATA_PATH_ID, Vr::CS, "PRIMARY");
            item.set_palette_transform(&t).unwrap();
            (
                tag::ENHANCED_PALETTE_COLOR_LUT_SEQUENCE,
                tag::ALPHA_PALETTE_COLOR_LUT_DATA,
                vec![0, 40, 80, 120, 160, 200, 240, 0],
            )
        };
        assert_eq!(item.get(key).unwrap().value, Value::Bytes(expected));
        let mut ds = Dataset::new();
        ds.put_sequence(seq, vec![item]);
        for uid in [
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
            transfer::EXPLICIT_VR_BIG_ENDIAN,
            transfer::DEFLATED_EXPLICIT_VR,
        ] {
            let mut buf = Vec::new();
            write_dataset(&mut buf, &ds, uid).unwrap();
            let decoded = parse_dataset(buf.as_slice(), uid).unwrap();
            let item = &decoded.get_sequence(seq).unwrap()[0];
            assert_eq!(item.palette_transform().unwrap(), t);
            assert_eq!(
                item.get(tag::ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR)
                    .unwrap()
                    .vr,
                Vr::US
            );
            assert_eq!(item.get(key).unwrap().vr, Vr::OW);
        }
    }
}

#[test]
fn transfer_function_changes_remove_stale_data() {
    let mut item = Dataset::new();
    item.put_string(tag::COMPONENT_TYPE, Vr::CS, "ONE_TO_RGBA");
    for alpha in [Some(AlphaLut::Identity), Some(AlphaLut::Opaque), None] {
        item.set_segmented_palette_transform(&transform()).unwrap();
        let t = PaletteTransform {
            rgb: RgbLut::EqualRgb,
            alpha,
        };
        item.set_palette_transform(&t).unwrap();
        assert_eq!(item.palette_transform().unwrap(), t);
        assert_eq!(item.get_string(tag::COMPONENT_TYPE), Some("ONE_TO_RGBA"));
        assert!(!item.contains(tag::SEGMENTED_ALPHA_PALETTE_COLOR_LUT_DATA));
        assert!(!item.contains(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR));
    }
    item.set_palette_transform(&transform()).unwrap();
    item.set_gray_frames(
        &[dicos::GrayImage::new(1, 1, 0)],
        8,
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
    )
    .unwrap();
    for key in [
        tag::RGB_LUT_TRANSFER_FUNCTION,
        tag::ALPHA_LUT_TRANSFER_FUNCTION,
        tag::ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR,
        tag::ALPHA_PALETTE_COLOR_LUT_DATA,
    ] {
        assert!(!item.contains(key));
    }
}

#[test]
fn invalid_tables_do_not_replace_valid_item() {
    let mut item = Dataset::new();
    item.set_palette_transform(&transform()).unwrap();
    let original = item.clone();
    for len in [0, 1, 8, 65537] {
        let mut t = transform();
        t.alpha = Some(AlphaLut::Table(vec![0; len]));
        assert!(item.set_segmented_palette_transform(&t).is_err());
        assert_eq!(item, original);
    }
    let mut t = transform();
    let RgbLut::Table(ref mut p) = t.rgb else {
        unreachable!()
    };
    p.first = 1;
    assert!(item.set_palette_transform(&t).is_err());
    assert_eq!(item, original);
    let desc = tag::ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR;
    for values in [[7, 1, 8], [7, 0, 16], [6, 0, 8], [8, 0, 8]] {
        let mut bad = item.clone();
        bad.insert(Element::new(desc, Vr::US, Value::U16s(values.to_vec())));
        assert!(bad.palette_transform().is_err());
    }
    for key in [
        tag::ALPHA_LUT_TRANSFER_FUNCTION,
        desc,
        tag::ALPHA_PALETTE_COLOR_LUT_DATA,
        tag::GREEN_PALETTE_COLOR_LUT_DATA,
    ] {
        let mut bad = item.clone();
        bad.remove(key);
        assert!(bad.palette_transform().is_err());
    }
    for key in [
        tag::ALPHA_LUT_TRANSFER_FUNCTION,
        tag::RGB_LUT_TRANSFER_FUNCTION,
    ] {
        let mut bad = item.clone();
        bad.put_string(key, Vr::CS, "UNKNOWN");
        assert!(bad.palette_transform().is_err());
    }
    item.insert(Element::new(
        tag::SEGMENTED_ALPHA_PALETTE_COLOR_LUT_DATA,
        Vr::OW,
        Value::Bytes(vec![0, 1, 0, 1, 6, 240]),
    ));
    assert!(item.palette_transform().is_err());
}

#[test]
fn independent_alpha_uses_unsigned_descriptor_even_under_signed_parent() {
    let mut ds = Dataset::new();
    ds.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, 1);
    let t = PaletteTransform {
        rgb: RgbLut::EqualRgb,
        alpha: Some(AlphaLut::Table(
            (0..=u16::MAX).map(|i| (i >> 8) as u8).collect(),
        )),
    };
    let mut item = Dataset::new();
    item.set_segmented_palette_transform(&t).unwrap();
    assert_eq!(
        item.get(tag::ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR)
            .unwrap()
            .value,
        Value::U16s(vec![0, 0, 8])
    );
    let seq = tag::PRESENTATION_STATE_CLASSIFICATION_COMPONENT_SEQUENCE;
    ds.put_sequence(seq, vec![item]);
    let mut buf = Vec::new();
    let uid = transfer::IMPLICIT_VR_LITTLE_ENDIAN;
    write_dataset(&mut buf, &ds, uid).unwrap();
    let decoded = parse_dataset(buf.as_slice(), uid).unwrap();
    assert!(
        decoded.get_sequence(seq).unwrap()[0]
            .palette_transform()
            .unwrap()
            == t
    );
}

#[test]
fn enhanced_paths_use_identifiers_and_require_alpha() {
    use dicos::EnhancedPalettes;
    let mut ds = Dataset::new();
    let seq = tag::ENHANCED_PALETTE_COLOR_LUT_SEQUENCE;
    let paths = EnhancedPalettes {
        primary: Some(transform()),
        secondary: Some(PaletteTransform {
            rgb: RgbLut::EqualRgb,
            alpha: Some(AlphaLut::Identity),
        }),
    };
    assert_eq!(ds.enhanced_palettes().unwrap(), None);
    ds.set_enhanced_palettes(&paths).unwrap();
    let original = ds.clone();
    let mut missing = paths.clone();
    missing.secondary.as_mut().unwrap().alpha = None;
    assert!(ds.set_enhanced_palettes(&missing).is_err());
    assert!(ds
        .set_enhanced_palettes(&EnhancedPalettes {
            primary: None,
            secondary: None
        })
        .is_err());
    assert_eq!(ds, original);
    let mut items = ds.get_sequence(seq).unwrap().to_vec();
    items.reverse();
    ds.put_sequence(seq, items.clone());
    assert_eq!(ds.enhanced_palettes().unwrap(), Some(paths.clone()));
    ds.put_sequence(seq, vec![items[0].clone()]);
    assert_eq!(
        ds.enhanced_palettes().unwrap().unwrap().secondary,
        paths.secondary
    );
    for bad in [vec![], vec![items[0].clone(); 2], vec![items[0].clone(); 3]] {
        ds.put_sequence(seq, bad);
        assert!(ds.enhanced_palettes().is_err());
    }
    let mut item = items.remove(0);
    assert!(item.set_segmented_palette_transform(&transform()).is_err());
    item.remove(tag::ALPHA_LUT_TRANSFER_FUNCTION);
    ds.put_sequence(seq, vec![item]);
    assert!(ds.enhanced_palettes().is_err());
    let mut item = Dataset::new();
    item.set_segmented_palette_transform(&transform()).unwrap();
    item.put_string(tag::DATA_PATH_ID, Vr::CS, "PRIMARY");
    ds.put_sequence(seq, vec![item]);
    assert!(ds.enhanced_palettes().is_err());
}

#[cfg(feature = "jpegls")]
#[test]
fn jpeg_ls_palette_options_preserve_indices_and_lut() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.88", "2.25.89")
        .unwrap();
    let palette = Palette {
        first: 1,
        bits: 16,
        entries: vec![[1, 2, 3], [3000, 4000, 5000]],
    };
    let frame = dicos::GrayImage::from_data(3, 2, vec![0, 1, 2, 3, 2, 1]).unwrap();
    let frames = [frame.clone(), frame];
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(2);
    opts.restart_interval_rows = 1;
    opts.defer_height = true;
    ds.set_jpegls_palette_frames(&frames, &palette, &opts)
        .unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.palette().unwrap(), palette);
    for (index, expected) in frames.iter().enumerate() {
        assert_eq!(&parsed.palette_indices(index).unwrap(), expected);
        let raw = parsed.jpegls_frame(index).unwrap();
        assert_eq!(raw.image().samples, expected.data());
        assert_eq!(raw.image().scan_parameters[0].restart_interval_rows, 1);
        assert_eq!(raw.tables(), [None]);
        assert_eq!(
            parsed.rgb_frame(index).unwrap().data()[3],
            palette.entries[1]
        );
    }
    let original = ds.clone();
    opts.near = 1;
    assert!(ds
        .set_jpegls_palette_frames(&frames, &palette, &opts)
        .is_err());
    opts.near = 0;
    opts.point_transform = 1;
    assert!(ds
        .set_jpegls_palette_frames(&frames, &palette, &opts)
        .is_err());
    assert_eq!(ds, original);
}

#[cfg(feature = "jpegls")]
#[test]
fn jpeg_ls_native_tables_are_distinct_from_display_values() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
        .unwrap();
    let samples = vec![65535, 1, 2, 0];
    let frame = dicos::GrayImage::from_data(2, 2, samples.clone()).unwrap();
    ds.set_gray_frames(&[frame], 16, transfer::JPEG_LS_LOSSLESS)
        .unwrap();
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(16);
    let table = dicos::JpegLsMappingTable::new(
        7,
        2,
        (0..=u16::MAX).flat_map(|v| (!v).to_be_bytes()).collect(),
    )
    .unwrap();
    opts.mapping_tables = vec![Some(table.clone())];
    for external in [false, true] {
        opts.external_mapping_tables = external;
        let mut data = Vec::new();
        jpegls::encode_image(&samples, 2, 2, 1, &opts, &mut data).unwrap();
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![data], vec![])),
        ));
        let fallback = dicos::JpegLsMappingTable::new(7, 2, vec![42; 131072]).unwrap();
        let supplied = if external { &table } else { &fallback };
        let recovered = ds
            .jpegls_frame_with_tables(0, std::slice::from_ref(supplied))
            .unwrap();
        assert_eq!(recovered.image().samples, samples);
        assert_eq!(recovered.tables()[0].as_ref(), Some(&table));
        assert!(ds
            .jpegls_frame_with_tables(0, &[table.clone(), fallback])
            .is_err());
        assert!(ds
            .jpegls_frame_with_tables(1, std::slice::from_ref(&table))
            .is_err());
        let mut file = vec![];
        if external {
            assert!(dicos::write_dicos(&mut file, &ds).is_err());
            assert!(file.is_empty());
            assert!(ds.jpegls_frame(0).is_err());
            let mut stream = vec![];
            jpegls::encode_mapping_tables(std::slice::from_ref(&table), &mut stream).unwrap();
            ds.embed_jpeg_tables(0, &stream).unwrap();
        }
        dicos::write_dicos(&mut file, &ds).unwrap();
        let parsed = dicos::parse_dicos(file.as_slice()).unwrap();
        let decoded = parsed.jpegls_frame(0).unwrap();
        assert_eq!(decoded.image().samples, samples);
        assert_eq!(decoded.tables()[0].as_ref(), Some(&table));
        assert_eq!(decoded.entries(0).unwrap().next(), Some(&[0, 0][..]));
        assert!(parsed.gray_frame(0).is_err());
        assert!(parsed.jpegls_frame(1).is_err());
        let mut bad = parsed.clone();
        bad.put_u16(tag::BITS_STORED, Vr::US, 15);
        assert!(bad.jpegls_frame(0).is_err());
    }
}

#[cfg(feature = "jpegli")]
#[test]
fn jpeg_lossless_palette_preserves_transformed_indices() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.90", "2.25.91")
        .unwrap();
    let palette = Palette {
        first: 0,
        bits: 16,
        entries: vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]],
    };
    let frames = [dicos::GrayImage::from_data(2, 2, vec![0, 2, 2, 0]).unwrap()];
    let mut opts = dicos::JpegLosslessEncodeOptions::default();
    opts.precision = 8;
    opts.predictor = 5;
    opts.point_transform = 1;
    opts.restart_interval_rows = 1;
    ds.set_jpeg_lossless_palette_frames(&frames, &palette, &opts)
        .unwrap();
    let mut bytes = vec![];
    dicos::write_dicos(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse_dicos(bytes.as_slice()).unwrap();
    assert_eq!(parsed.palette().unwrap(), palette);
    assert_eq!(parsed.palette_indices(0).unwrap(), frames[0]);
    assert_eq!(parsed.rgb_frame(0).unwrap().data()[1], palette.entries[2]);
    let native = parsed.jpeg_lossless_frame(0).unwrap();
    assert_eq!(native.planes[0].samples, frames[0].data());
    assert_eq!(native.scans[0].predictor, 5);
    assert_eq!(native.scans[0].restart_interval_rows, 1);
    let before = ds.clone();
    opts.point_transform = 2;
    assert!(ds
        .set_jpeg_lossless_palette_frames(&frames, &palette, &opts)
        .is_err());
    assert_eq!(ds, before);
}

#[cfg(feature = "jpegls")]
#[test]
fn jpeg_ls_native_lossless_checks_later_strips() {
    let mut ds = Dataset::new();
    let samples = [0, 0, 1, 1, 0, 0, 1, 1];
    let frame = dicos::GrayImage::from_data(4, 2, samples.to_vec()).unwrap();
    ds.set_gray_frames(&[frame], 8, transfer::JPEG_LS_LOSSLESS)
        .unwrap();
    let mut opts = dicos::JpegLsEncodeOptions::default();
    opts.precision = Some(8);
    opts.near_changes.push(jpegls::NearChange {
        row: 1,
        near: 0,
        near_run: 2,
        presets: None,
    });
    let mut data = Vec::new();
    jpegls::encode_image(&samples, 4, 2, 1, &opts, &mut data).unwrap();
    let image = jpegls::decode_sampled_image(&data).unwrap();
    assert_eq!(image.scans[0].near, 0);
    assert_eq!(image.near, 2);
    assert!(dicos::codec_registry::decode_frame(&data, 4, 2, transfer::JPEG_LS_LOSSLESS).is_err());
    assert_eq!(
        dicos::codec_registry::decode_frame(&data, 4, 2, transfer::JPEG_LS_NEAR_LOSSLESS).unwrap(),
        image.samples
    );
    ds.insert(Element::new(
        tag::PIXEL_DATA,
        Vr::OB,
        Value::PixelData(dicos::PixelData::encapsulated(vec![data], vec![])),
    ));
    assert!(ds.gray_frame(0).is_err());
    assert!(ds.jpegls_frame(0).is_err());
}

#[cfg(feature = "jpegls")]
#[test]
fn mixed_jpeg_ls_table_sources() {
    use dicos::{JpegLsEncodeOptions, JpegLsInterleaveMode, JpegLsMappingTable, RgbImage};
    let table = |id, value| JpegLsMappingTable::new(id, 1, vec![value; 256]).unwrap();
    let external = table(7, 37);
    let local = table(3, 12);
    let mut stream = Vec::new();
    jpegls::encode_mapping_tables(&[external.clone(), table(3, 99), table(9, 88)], &mut stream)
        .unwrap();
    let mut minimal = Vec::new();
    jpegls::encode_mapping_tables(std::slice::from_ref(&external), &mut minimal).unwrap();
    for mode in [
        JpegLsInterleaveMode::Planar,
        JpegLsInterleaveMode::Line,
        JpegLsInterleaveMode::Sample,
    ] {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.11", "2.25.12")
            .unwrap();
        ds.set_jpegls_rgb_frames(&[RgbImage::new(4, 2, [0; 3])], 8, mode)
            .unwrap();
        let mut opts = JpegLsEncodeOptions::default();
        opts.precision = Some(8);
        opts.interleave_mode = mode;
        opts.mapping_tables = vec![
            Some(local.clone()),
            Some(external.clone()),
            Some(external.clone()),
        ];
        opts.external_mapping_table_ids = vec![7];
        let samples: Vec<u16> = (0..24).collect();
        let mut data = vec![];
        jpegls::encode_image(&samples, 4, 2, 3, &opts, &mut data).unwrap();
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(dicos::PixelData::encapsulated(vec![data.clone()], vec![])),
        ));
        let original = ds.clone();
        assert!(ds
            .embed_jpeg_tables(0, &stream[..stream.len() - 1])
            .is_err());
        assert_eq!(ds, original);
        ds.embed_jpeg_tables(0, &stream).unwrap();
        let repaired = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert_eq!(repaired.len(), data.len() + minimal.len() - 4);
        assert!(repaired.ends_with(&data[2..]));
        let mut file = vec![];
        dicos::write_dicos(&mut file, &ds).unwrap();
        let parsed = dicos::parse_dicos(file.as_slice()).unwrap();
        let decoded = parsed.jpegls_frame(0).unwrap();
        assert_eq!(decoded.tables(), opts.mapping_tables);
        assert_eq!(decoded.image().samples, samples);
    }
}
