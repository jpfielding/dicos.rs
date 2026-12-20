#![cfg(feature = "encode")]
use jpegli::{decode, decode_rgb, encode_rgb, encode_with_options, EncodeOptions};

fn marker(data: &[u8], code: u8) -> usize {
    data.windows(2).position(|m| m == [0xff, code]).unwrap()
}

#[test]
fn deferred_height_follows_first_rgb_scan() {
    let pixels: Vec<_> = (0..91u16).map(|i| [i * 627, i, !i]).collect();
    for separate in [false, true] {
        let mut opts = EncodeOptions::default();
        opts.defer_height = true;
        opts.separate_scans = separate;
        opts.restart_interval_rows = 2;
        let mut data = Vec::new();
        encode_rgb(&pixels, 13, 7, &opts, &mut data).unwrap();
        let sof = marker(&data, 0xc3);
        assert_eq!(&data[sof + 5..sof + 7], &[0, 0]);
        let pos = marker(&data, 0xdc);
        assert_eq!(&data[pos..pos + 6], &[0xff, 0xdc, 0, 4, 0, 7]);
        assert_eq!(data[pos + 7], if separate { 0xda } else { 0xd9 });
        assert_eq!(decode_rgb(&data, 13, 7).unwrap(), pixels);
        data[sof + 6] = 9;
        assert_eq!(decode_rgb(&data, 13, 7).unwrap(), pixels);
        assert!(decode_rgb(&data, 13, 9).is_err());
        if separate {
            let dnl: Vec<_> = data.drain(pos..pos + 6).collect();
            data[sof + 6] = 7;
            data.splice(data.len() - 2..data.len() - 2, dnl);
            assert!(decode_rgb(&data, 13, 7).is_err());
        }
    }
}

#[test]
fn grayscale_requires_valid_dnl_at_scan_boundary() {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    let mut data = Vec::new();
    let pixels = [1, 2, 3, 4, 5, 65535];
    encode_with_options(&pixels, 2, 3, &opts, &mut data).unwrap();
    assert_eq!(decode(&data, 2, 3).unwrap().0, pixels);
    let pos = marker(&data, 0xdc);
    for end in pos..pos + 6 {
        assert!(decode(&data[..end], 2, 3).is_err());
    }
    let mut longer = data.clone();
    longer[pos + 3] = 7;
    longer.splice(pos + 6..pos + 6, [0xff, 0xdc, 0]);
    assert_eq!(decode(&longer, 2, 3).unwrap().0, pixels);
    for (offset, value) in [(1, 0xd9), (3, 5), (5, 0), (5, 2)] {
        let mut bad = data.clone();
        bad[pos + offset] = value;
        assert!(decode(&bad, 2, 3).is_err());
    }
    for extra in [&data[pos..pos + 6], &[0], &[0xff, 0xfe, 0, 2]] {
        let mut bad = data.clone();
        bad.splice(pos..pos, extra.iter().copied());
        assert!(decode(&bad, 2, 3).is_err(), "{extra:?}");
    }
    data.insert(pos, 0xff);
    assert_eq!(decode(&data, 2, 3).unwrap().0, pixels);
}

#[test]
fn complete_dnl_at_eof() {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    let mut gray = Vec::new();
    encode_with_options(&[1, 2, 3, 4], 2, 2, &opts, &mut gray).unwrap();
    gray.truncate(marker(&gray, 0xdc) + 6);
    assert_eq!(decode(&gray, 2, 2).unwrap().0, [1, 2, 3, 4]);

    opts.separate_scans = true;
    let mut rgb = Vec::new();
    encode_rgb(&[[7, 8, 9]; 4], 2, 2, &opts, &mut rgb).unwrap();
    rgb.truncate(marker(&rgb, 0xdc) + 6);
    let decoder = jpegli::DecodeOptions::default();
    assert!(decoder.decode_image(&rgb, 2, 2).is_err());
    assert!(decoder.decode_preview(&rgb[..rgb.len() - 1], 2, 2).is_err());
    let preview = decoder.decode_preview_sv1(&rgb, 2, 2).unwrap();
    assert!(preview.incomplete);
    assert_eq!(preview.image.planes[0].samples, [7; 4]);
    assert_eq!(
        preview.valid,
        [vec![true; 4], vec![false; 4], vec![false; 4]]
    );
}
