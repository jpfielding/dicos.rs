#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
mod annex_i;
use jpegls::{decode_image, encode_image, EncodeOptions};

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn itu_visual_quantization() {
    let path = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let data = std::fs::read(path.join("T8IVQ.JLS")).unwrap();
    let pgm = std::fs::read(path.join("TEST8G.PGM")).unwrap();
    let samples: Vec<_> = pgm
        .strip_prefix(b"P5\n256 256\n255\n")
        .unwrap()
        .iter()
        .copied()
        .map(u16::from)
        .collect();
    let mut opts = EncodeOptions::default();
    opts.near = 3;
    opts.visual_threshold = Some(7);
    let mut out = vec![];
    encode_image(&samples, 256, 256, 1, &opts, &mut out).unwrap();
    annex_i::check_incremental(&samples, &opts, &out);
    assert!(
        out == data,
        "first difference {:?}",
        out.iter().zip(&data).position(|(a, b)| a != b)
    );
    let decoded = decode_image(&data).unwrap();
    assert_eq!(decoded.samples.len(), samples.len());
    assert!(samples
        .iter()
        .zip(&decoded.samples)
        .all(|(a, b)| a.abs_diff(*b) <= 4));
}

#[test]
fn visual_bound_across_precisions() {
    for bits in 2..=16 {
        let max = u16::MAX >> (16 - bits);
        let samples: Vec<_> = (0..17 * 17)
            .map(|i| match i % 7 {
                0 => 0,
                1 => max,
                _ => (i * 7907) as u16 & max,
            })
            .collect();
        for arithmetic in [false, true] {
            let mut opts = EncodeOptions::default();
            opts.precision = Some(bits);
            opts.arithmetic = arithmetic;
            opts.restart_interval_rows = 6;
            for threshold in [0, 7, 13] {
                opts.visual_threshold = Some(threshold);
                for near in [0, (max / 2).min(3) as u8] {
                    opts.near = near;
                    let mut encoded = vec![];
                    encode_image(&samples, 17, 17, 1, &opts, &mut encoded).unwrap();
                    let decoded = decode_image(&encoded).unwrap();
                    assert_eq!(decoded.near, opts.max_near());
                    assert_eq!(
                        jpegls::decode_lossless(&encoded, 17, 17).is_ok(),
                        opts.is_lossless()
                    );
                    assert!(
                        samples
                            .iter()
                            .zip(decoded.samples)
                            .all(|(a, b)| a.abs_diff(b) <= u16::from(opts.max_near())),
                        "{bits} {arithmetic} {threshold} {near}"
                    );
                }
            }
        }
    }
}

#[test]
fn visual_scan_overrides() {
    use jpegls::{EntropyCoding::*, NearChange, ScanExtensions};
    let plane: Vec<_> = (0..256).map(|i| ((i * 79 + i / 3) % 256) as u16).collect();
    let mut opts = EncodeOptions::default();
    opts.visual_threshold = Some(0);
    opts.scan_coding = vec![Arithmetic, Golomb, ExtendedGolomb, Arithmetic];
    opts.scan_extensions = vec![ScanExtensions::default(); 4];
    opts.scan_extensions[1].visual_threshold = Some(13);
    opts.scan_extensions[2].visual_threshold = Some(13);
    opts.scan_extensions[2].near_changes.push(NearChange {
        row: 3,
        near: 5,
        near_run: 0,
        presets: None,
    });
    assert_eq!(opts.max_near(), 5);
    let mut encoded = Vec::new();
    encode_image(&plane.repeat(4), 16, 16, 4, &opts, &mut encoded).unwrap();
    let thresholds: Vec<_> = encoded
        .windows(6)
        .filter(|s| s[..5] == [255, 248, 0, 4, 7])
        .map(|s| s[5])
        .collect();
    assert_eq!(thresholds, [0, 13, 0]);
    let image = decode_image(&encoded).unwrap();
    assert_eq!(image.near, 5);
    assert_eq!(&image.samples[256..512], plane);
    assert_eq!(&image.samples[..256], &image.samples[768..]);
    assert_ne!(&image.samples[..256], plane);
    encoded.clear();
    opts.scan_extensions[3].visual_threshold = Some(14);
    assert!(encode_image(&plane.repeat(4), 16, 16, 4, &opts, &mut encoded).is_err());
    assert!(encoded.is_empty());
}

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn visual_scan_annex_i_reset() {
    use jpegls::{EntropyCoding::*, InterleaveMode, ScanExtensions, ScanSpec};
    let path = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let pgm = std::fs::read(path.join("TEST8G.PGM")).unwrap();
    let plane = pgm.strip_prefix(b"P5\n256 256\n255\n").unwrap();
    let samples: Vec<_> = plane.repeat(3).into_iter().map(u16::from).collect();
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Golomb, Arithmetic, Arithmetic];
    opts.scan_extensions = vec![ScanExtensions::default(); 3];
    opts.scan_extensions[0].visual_threshold = Some(7);
    opts.scan_extensions[1].visual_threshold = Some(7);
    let mut expected = Vec::new();
    let mut payloads = Vec::new();
    for (i, name) in ["T8IVQ.JLS", "T8AVQ.JLS", "T8A.JLS"]
        .into_iter()
        .enumerate()
    {
        let data = std::fs::read(path.join(name)).unwrap();
        expected.extend(decode_image(&data).unwrap().samples);
        let sos = data.windows(2).position(|s| s == [255, 218]).unwrap();
        payloads.push(data[sos + 10..data.len() - 2].to_vec());
        opts.scans.push(ScanSpec {
            components: vec![i],
            near: if i == 2 { 0 } else { 3 },
            point_transform: 0,
            interleave_mode: InterleaveMode::Planar,
        });
    }
    let mut encoded = Vec::new();
    encode_image(&samples, 256, 256, 3, &opts, &mut encoded).unwrap();
    annex_i::check_incremental(&samples, &opts, &encoded);
    let mut rest = &encoded[..];
    for payload in payloads {
        let start = rest.windows(2).position(|s| s == [255, 218]).unwrap() + 10;
        rest = rest[start..]
            .strip_prefix(payload.as_slice())
            .expect("Annex I entropy bytes");
        assert_eq!(rest[0], 255);
    }
    assert_eq!(rest, [255, 217]);
    let decoded = jpegls::decode_sampled_image(&encoded).unwrap();
    assert!(decoded.samples == expected);
    opts.scan_extensions[2].visual_threshold = Some(13);
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
}
