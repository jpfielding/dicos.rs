#![cfg(feature = "encode")]
use jpegli::{encode_planes, split_jpeg_tables, Component, EncodeOptions, HuffmanTables};

#[test]
fn split_keeps_fill_metadata_and_later_redefinitions() {
    let planes: Vec<_> = [0u16, 32768]
        .into_iter()
        .enumerate()
        .map(|(id, step)| Component {
            id: id as u8,
            sampling: (1, 1),
            samples: (0..4096u16)
                .map(|i| 32768u16.wrapping_add(step.wrapping_mul(i)))
                .collect(),
        })
        .collect();
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.separate_scans = true;
    opts.optimize_huffman = true;
    opts.restart_interval_rows = 3;
    let mut data = vec![];
    encode_planes(&planes, 64, 64, &opts, &mut data).unwrap();
    let mut data = jpegli::write_marker(&data, 0xfe, b"hello").unwrap();
    let start = data.windows(2).position(|w| w == [255, 196]).unwrap();
    data.insert(start, 255);
    let end = start + 3 + u16::from_be_bytes([data[start + 3], data[start + 4]]) as usize;
    assert!(data[end..].windows(2).any(|w| w == [255, 196]));
    data.push(0);
    let (tables, image) = split_jpeg_tables(&data).unwrap();
    assert_eq!(&tables[2..tables.len() - 2], &data[start..end]);
    assert_eq!(image, [&data[..start], &data[end..]].concat());
    assert!(split_jpeg_tables(&image).is_err());
    let mut installed = HuffmanTables::default();
    installed.install(&tables).unwrap();
    let joined = installed.join_image(&image, 64, 64).unwrap();
    assert_eq!(
        jpegli::decode_image(&joined, 64, 64).unwrap().planes,
        planes
    );
    assert_eq!(
        installed.decode_image(&image, 64, 64).unwrap().planes,
        planes
    );
    assert!(split_jpeg_tables(&data[..data.len() - 2]).is_err());
    data[start + 5] = 0x0f;
    assert!(split_jpeg_tables(&data).is_err());
}

#[test]
fn abbreviated_limits_preserve_installed_tables() {
    let mut settings = EncodeOptions::default();
    settings.defer_height = true;
    settings.optimize_huffman = true;
    let mut installed = HuffmanTables::default();
    let mut options = jpegli::DecodeOptions::default();
    options.max_pixels = 15;
    options.max_samples = 16;
    for value in [32768, 0] {
        let pixels = [value; 16];
        let mut full = Vec::new();
        jpegli::encode_with_options(&pixels, 4, 4, &settings, &mut full).unwrap();
        let (tables, image) = split_jpeg_tables(&full).unwrap();
        let previous = installed.clone();
        assert!(installed
            .decode_image_with_options(&full, 4, 4, options)
            .is_err());
        assert_eq!(installed, previous);
        installed.install(&tables).unwrap();
        let previous = installed.clone();
        assert!(installed
            .decode_image_sv1_with_options(&image, 4, 4, options)
            .is_err());
        assert_eq!(installed, previous);
        options.max_pixels = 16;
        let decoded = installed
            .decode_image_sv1_with_options(&image, 4, 4, options)
            .unwrap();
        assert_eq!(decoded.planes[0].samples, pixels);
        options.max_pixels = 15;
    }
}
