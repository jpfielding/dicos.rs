#![cfg(feature = "encode")]
//! Verify weighted, budget-constrained RGB output using OpenJPEG.
use jpeg2k::{rate, DecodeOptions, Jpeg2kOptions};
use std::{fs, process::Command};

#[test]
fn openjpeg_decodes_adjusted_component_tables() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let pixels: Vec<[u16; 3]> = (0..65 * 49u32)
        .map(|i| {
            let (x, y) = (i % 65, i / 65);
            [x * 3 + y, x + y * 4, x * y + i * 17].map(|v| (v % 256) as u16)
        })
        .collect();
    for ht in [false, true] {
        if ht && !cfg!(feature = "htj2k") {
            continue;
        }
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 3;
        opts.high_throughput = ht;
        opts.set_rgb_quality_factor(95.).unwrap();
        let mut original = Vec::new();
        jpeg2k::encode_rgb(&pixels, 65, 49, &opts, &mut original).unwrap();
        let budget = original.len() * 2 / 3;
        let result = rate::encode_rgb(&pixels, 65, 49, &opts, budget).unwrap();
        assert!(result.bytes.len() <= budget);
        assert_ne!(result.component_quantization, opts.component_quantization);
        assert_ne!(
            result.component_quantization[1],
            result.component_quantization[2]
        );

        let mut decode = DecodeOptions::default();
        decode.high_throughput = ht;
        let decoded = jpeg2k::decode_rgb(&result.bytes, 65, 49, decode).unwrap();
        let dir = std::env::temp_dir().join(format!("dicos-rate-rgb-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("input.j2k"), result.bytes).unwrap();
        let peer = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "input.j2k", "-o", "output.ppm"])
            .output();
        let output = fs::read(dir.join("output.ppm"));
        fs::remove_dir_all(dir).unwrap();
        let peer = peer.unwrap();
        assert!(peer.status.success(), "{peer:?}");
        let output = output.unwrap();
        let (header, rgb) = output.split_at(output.len() - pixels.len() * 3);
        assert!(header.starts_with(b"P6") && header.ends_with(b"65 49\n255\n"));
        for (i, (actual, expected)) in decoded.iter().flatten().zip(rgb).enumerate() {
            assert!(
                actual.abs_diff(u16::from(*expected)) <= 1,
                "HT={ht} sample {i}: {actual} vs {expected}"
            );
        }
    }
}

#[cfg(feature = "htj2k")]
#[test]
fn openjpeg_reads_budgeted_rgb_at_fixed_resolutions() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let pixels: Vec<_> = (0..65 * 49u32)
        .map(|i| [i * 13, i * i, i * 7 + i / 65].map(|v| (v % 256) as u16))
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 3;
    opts.set_ht_resolution_layers(&[3, 1]).unwrap();
    let limits = [900, 3100, 5000];
    let result = rate::encode_rgb_layer_bytes(&pixels, 65, 49, &opts, &limits).unwrap();
    assert_eq!(result.preview_layers, [3, 1]);
    assert_eq!(result.layer_bytes.len(), 3);
    assert!(result
        .layer_bytes
        .iter()
        .zip(limits)
        .all(|(&size, limit)| size <= limit));
    let dir = std::env::temp_dir().join(format!("ht-rate-rgb-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input.j2k"), &result.bytes).unwrap();
    for layer in 1..=3 {
        let mut decode = DecodeOptions::default();
        decode.high_throughput = true;
        decode.max_layers = std::num::NonZeroU16::new(layer);
        let ours = jpeg2k::decode_rgb(&result.bytes, 65, 49, decode).unwrap();
        let peer = Command::new("opj_decompress")
            .current_dir(&dir)
            .args([
                "-i",
                "input.j2k",
                "-o",
                "output.ppm",
                "-l",
                &layer.to_string(),
            ])
            .output()
            .unwrap();
        assert!(peer.status.success(), "{peer:?}");
        let output = fs::read(dir.join("output.ppm")).unwrap();
        fs::remove_file(dir.join("output.ppm")).unwrap();
        let (header, rgb) = output.split_at(output.len() - pixels.len() * 3);
        assert!(header.starts_with(b"P6") && header.ends_with(b"65 49\n255\n"));
        for (i, (&a, &b)) in ours.iter().flatten().zip(rgb).enumerate() {
            assert!(
                a.abs_diff(u16::from(b)) <= 1,
                "layer {layer}, sample {i}: {a} vs {b}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
