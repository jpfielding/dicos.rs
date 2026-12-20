#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        read_coefficients, ComponentConditioning, ComponentHuffman, ComponentQuantization,
        DctMethod, DctOptions, ScanSpec,
    },
    jpeg_markers::{read_arithmetic_tables, read_header, read_huffman_tables},
    transfer::{
        JPEG_EXTENDED, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION, JPEG_SPECTRAL_SELECTION_ARITHMETIC,
    },
    GrayImage,
};

fn check(mut opts: DctOptions, inspect: impl Fn(&[u8])) {
    assert_eq!(opts.method, DctMethod::Integer);
    let mask = (1u16 << opts.precision) - 1;
    let image = GrayImage::from_data(
        21,
        17,
        (0..21 * 17u32)
            .map(|i| ((73 * i + 29 * i * i) as u16) & mask)
            .collect(),
    )
    .unwrap();
    // Use the normal integer encoder as an independent full-band reference.
    let mut reference = DctOptions::new(opts.precision, opts.quality);
    if let Some(layout) = &opts.component_quantization {
        reference.quant_tables = Some([layout.tables[usize::from(layout.slots[0])]; 2]);
    }
    let full = reference.encode_gray(&image, JPEG_EXTENDED).unwrap();
    let mut expected = read_coefficients(&full).unwrap();
    assert!(expected[0].blocks.iter().any(|b| b[1] != 0 && b[8] != 0));
    for block in &mut expected[0].blocks {
        // Keep DC and zigzag positions 1 and 2 only.
        for (i, value) in block.iter_mut().enumerate() {
            if !matches!(i, 0 | 1 | 8) {
                *value = 0;
            }
        }
    }
    for progressive in [false, true] {
        let uid = match (opts.arithmetic_tables.is_some(), progressive) {
            (false, false) => JPEG_SPECTRAL_SELECTION,
            (false, true) => JPEG_FULL_PROGRESSION,
            (true, false) => JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            (true, true) => JPEG_FULL_PROGRESSION_ARITHMETIC,
        };
        let mut scans = vec![
            ScanSpec::dc(vec![0], 0, 0),
            ScanSpec::ac(0, 1, 2, 0, u8::from(progressive)),
        ];
        if progressive {
            scans.push(ScanSpec::ac(0, 1, 2, 1, 0));
        }
        opts.scans = Some(scans.clone());
        let bytes = opts.encode_gray(&image, uid).unwrap();
        inspect(&bytes);
        assert!(read_coefficients(&bytes).unwrap() == expected, "{uid}");
        // Omitted bands are legal, overlapping initial scans are not.
        scans.push(ScanSpec::ac(0, 2, 5, 0, 0));
        opts.scans = Some(scans);
        assert!(opts.encode_gray(&image, uid).is_err());
    }
}

#[test]
fn partial_custom_quantization() {
    for bits in [8, 12] {
        let mut opts = DctOptions::new(bits, 91);
        opts.component_quantization = Some(ComponentQuantization {
            tables: vec![[2; 64], [5; 64], [7; 64]],
            slots: vec![2],
        });
        check(opts, |bytes| {
            assert_eq!(
                read_header(bytes).unwrap().components[0].quantization_table,
                2
            );
        });
    }
}

#[test]
fn partial_custom_huffman_selectors() {
    for bits in [8, 12] {
        let mut opts = DctOptions::new(bits, 91);
        opts.huffman_tables = Some(ComponentHuffman {
            selectors: vec![(3, 2)],
            ..Default::default()
        });
        check(opts, |bytes| {
            let tables = read_huffman_tables(bytes).unwrap();
            assert!(tables.dc[3].is_some() && tables.ac[2].is_some());
        });
    }
}

#[test]
fn partial_custom_arithmetic_conditioning() {
    for bits in [8, 12] {
        let mut opts = DctOptions::new(bits, 91);
        let mut tables = ComponentConditioning {
            selectors: vec![(3, 2)],
            ..Default::default()
        };
        tables.slots[3].dc_upper = 8;
        tables.slots[2].ac_k = 23;
        opts.arithmetic_tables = Some(tables);
        check(opts, |bytes| {
            let tables = read_arithmetic_tables(bytes).unwrap();
            assert_eq!(tables.dc[3], Some((0, 8)));
            assert_eq!(tables.ac[2], Some(23));
        });
    }
}
