#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};
use std::{fs, num::NonZeroU16, process::Command};

#[test]
fn openjpeg_reads_whole_ht_blocks_at_each_layer() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ht-whole-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("input.j2k");
    let output = dir.join("output.raw");

    // No DWT. Each 8x5 block has a known peak after the unsigned level shift.
    // Include weaker neighbors inside each block and a permanently empty block.
    let peaks = [1u64, 16, 0, 15, 2, 31];
    let width = peaks.len() * 8;
    let samples: Vec<_> = (0..width * 5)
        .map(|i| {
            let peak = peaks[(i % width) / 8];
            if i % 2 == 0 {
                128 + peak
            } else {
                128 - peak.saturating_sub(1)
            }
        })
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.ht_whole_block_layers = true;
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.cb_width_exp = 3;
    opts.cb_height_exp = 3;
    opts.preview_layers = vec![4, 1];
    for refine in [false, true] {
        opts.ht_single_layer_refinement = refine;
        let mut bytes = Vec::new();
        encode_gray64(&samples, width as u32, 5, &opts, &mut bytes).unwrap();
        fs::write(&input, &bytes).unwrap();
        for (layer, threshold) in [(1, 16), (2, 2), (3, 0)] {
            let result = Command::new("opj_decompress")
                .arg("-i")
                .arg(&input)
                .arg("-o")
                .arg(&output)
                .arg("-l")
                .arg(layer.to_string())
                .output()
                .expect("DICOS_INTEROP requires opj_decompress");
            assert!(
                result.status.success(),
                "layer {layer}, refine {refine}: {result:?}"
            );
            let actual = fs::read(&output).unwrap();
            fs::remove_file(&output).unwrap();
            let mut decode = DecodeOptions::default();
            decode.high_throughput = true;
            decode.max_layers = NonZeroU16::new(layer);
            let ours = decode_planar64(&bytes, decode).unwrap();
            assert_eq!(actual.len(), samples.len());
            for (i, &value) in samples.iter().enumerate() {
                let expected = if peaks[(i % width) / 8] >= threshold {
                    value
                } else {
                    128
                };
                assert_eq!(
                    ours.components[0].samples[i], expected,
                    "Rust layer {layer}, refine {refine}, pixel {i}"
                );
                assert_eq!(
                    u64::from(actual[i]),
                    expected,
                    "OpenJPEG layer {layer}, refine {refine}, pixel {i}"
                );
            }
        }
    }
    fs::remove_file(input).unwrap();
    fs::remove_dir(dir).unwrap();
}
