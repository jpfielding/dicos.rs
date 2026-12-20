#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{self as jpeg, CmykColor, Color, DctOptions, ScanSpec},
    jpeg_markers::{read_header, visit_scans},
    transfer::*,
};

fn script(n: usize, refine: bool) -> Vec<ScanSpec> {
    let mut scans = vec![ScanSpec::dc((0..n).collect(), 0, 0)];
    for c in (0..n).rev() {
        scans.push(ScanSpec::ac(c, 1, 9, 0, u8::from(refine)));
        scans.push(ScanSpec::ac(c, 10, 63, 0, 0));
    }
    if refine {
        scans.extend((0..n).map(|c| ScanSpec::ac(c, 1, 9, 1, 0)));
    }
    scans
}

#[test]
fn emitted_scans_follow_custom_order_and_approximation() {
    for bits in [8, 12] {
        let samples: Vec<_> = (0..17 * 13)
            .map(|i| ((i * 73) % (1 << bits)) as u16)
            .collect();
        let gray = Image::from_data(17, 13, samples.clone()).unwrap();
        let pair = Image::from_data(17, 13, samples.iter().map(|&v| [v, 35]).collect()).unwrap();
        let rgb = Image::from_data(17, 13, samples.iter().map(|&v| [v, 65, 12]).collect()).unwrap();
        let cmyk =
            Image::from_data(17, 13, samples.iter().map(|&v| [8, 65, v, 128]).collect()).unwrap();
        for (uid, refine) in [
            (JPEG_SPECTRAL_SELECTION, false),
            (JPEG_SPECTRAL_SELECTION_ARITHMETIC, false),
            (JPEG_FULL_PROGRESSION, true),
            (JPEG_FULL_PROGRESSION_ARITHMETIC, true),
        ] {
            for n in 1..=4 {
                let mut opts = DctOptions::new(bits, 90);
                opts.restart_interval = 2;
                opts.scans = Some(script(n, refine));
                let encode = |o: &DctOptions| {
                    match n {
                        1 => o.encode_gray(&gray, uid),
                        2 => o.encode_pair(&pair, uid),
                        3 => o.encode_rgb(&rgb, uid, Color::Ycbcr420),
                        _ => o.encode_cmyk(&cmyk, uid, CmykColor::Ycck420),
                    }
                    .unwrap()
                };
                let bytes = encode(&opts);
                let expected = opts.scans.take().unwrap();
                let header = read_header(&bytes).unwrap();
                let mut actual = Vec::new();
                visit_scans(&bytes, |scan| {
                    assert_eq!(scan.restart_interval, 2);
                    actual.push(ScanSpec {
                        components: scan
                            .components()
                            .map(|sel| {
                                header
                                    .components
                                    .iter()
                                    .position(|c| c.id == sel.id)
                                    .unwrap()
                            })
                            .collect(),
                        spectral_start: scan.spectral_start,
                        spectral_end: scan.spectral_end,
                        approx_high: scan.approximation_high,
                        approx_low: scan.approximation_low,
                    });
                })
                .unwrap();
                assert_eq!(actual, expected);
                let standard = encode(&opts);
                match n {
                    1 => assert_eq!(
                        dicos::codec_registry::decode_frame(&bytes, 17, 13, uid).unwrap(),
                        dicos::codec_registry::decode_frame(&standard, 17, 13, uid).unwrap()
                    ),
                    2 => assert_eq!(
                        jpeg::decode_pair(&bytes, 17, 13).unwrap(),
                        jpeg::decode_pair(&standard, 17, 13).unwrap()
                    ),
                    3 => assert_eq!(
                        jpeg::decode_rgb(&bytes, 17, 13).unwrap(),
                        jpeg::decode_rgb(&standard, 17, 13).unwrap()
                    ),
                    _ => assert_eq!(
                        jpeg::decode_cmyk(&bytes, 17, 13).unwrap(),
                        jpeg::decode_cmyk(&standard, 17, 13).unwrap()
                    ),
                }
            }
        }
    }
}

#[test]
fn rejects_wrong_process_and_invalid_history() {
    let gray = Image::new(8, 8, 34u16);
    let mut opts = DctOptions::new(8, 90);
    opts.scans = Some(script(1, true));
    for uid in [
        JPEG_BASELINE,
        JPEG_EXTENDED,
        JPEG_SPECTRAL_SELECTION,
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        JPEG_LOSSLESS,
    ] {
        assert!(opts.encode_gray(&gray, uid).is_err(), "{uid}");
    }
    let mut invalid = script(1, true);
    invalid.swap(1, 3);
    for scans in [vec![], script(1, false), script(2, true), invalid] {
        opts.scans = Some(scans);
        assert!(opts.encode_gray(&gray, JPEG_FULL_PROGRESSION).is_err());
    }
}

#[test]
fn rejects_out_of_order_dc_and_ac_before_dc() {
    let rgb = Image::new(8, 8, [5, 11, 97]);
    let mut opts = DctOptions::new(12, 90);
    for components in [vec![1, 0, 2], vec![0, 1, 1]] {
        let mut scans = script(3, true);
        scans[0].components = components;
        opts.scans = Some(scans);
        assert!(opts
            .encode_rgb(&rgb, JPEG_FULL_PROGRESSION, Color::Rgb)
            .is_err());
    }
    let mut scans = script(3, false);
    scans.swap(0, 1);
    opts.scans = Some(scans);
    assert!(opts
        .encode_rgb(&rgb, JPEG_SPECTRAL_SELECTION_ARITHMETIC, Color::Rgb)
        .is_err());
}

#[test]
fn registry_retains_strict_scan_budget_while_standalone_can_opt_in() {
    let gray = Image::new(8, 8, 42u16);
    let mut options = DctOptions::new(8, 90);
    let mut scans = vec![ScanSpec::dc(vec![0], 0, 0)];
    scans.extend((1..=63).map(|k| ScanSpec::ac(0, k, k, 0, 0)));
    options.scans = Some(scans.clone());
    let bytes = options.encode_gray(&gray, JPEG_SPECTRAL_SELECTION).unwrap();
    dicos::codec_registry::decode_frame(&bytes, 8, 8, JPEG_SPECTRAL_SELECTION).unwrap();
    scans[0].approx_low = 1;
    scans.push(ScanSpec::dc(vec![0], 1, 0));
    options.scans = Some(scans);
    let bytes = options.encode_gray(&gray, JPEG_FULL_PROGRESSION).unwrap();
    assert!(dicos::codec_registry::decode_frame(&bytes, 8, 8, JPEG_FULL_PROGRESSION).is_err());
    let decoder = jpeg::DctDecodeOptions {
        max_scans: 65,
        ..Default::default()
    };
    assert_eq!(decoder.decode_gray(&bytes, 8, 8).unwrap(), gray);
}
