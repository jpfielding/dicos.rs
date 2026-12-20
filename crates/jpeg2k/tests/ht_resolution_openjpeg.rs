#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};
use std::{fs, num::NonZeroU16, process::Command};

#[test]
fn openjpeg_reads_each_ht_resolution_layer() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ht-resolution-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("input.j2k");
    let output = dir.join("output.raw");

    let samples: Vec<u64> = (0..27)
        .flat_map(|y| (0..33).map(move |x| 32 + 3 * x + 2 * y + (x * y + x + y) % 61))
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 2;
    opts.precision = 8;
    opts.set_ht_resolution_layers(&[2, 1]).unwrap();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    for refine in [false, true] {
        opts.ht_single_layer_refinement = refine;
        let mut bytes = Vec::new();
        encode_gray64(&samples, 33, 27, &opts, &mut bytes).unwrap();
        fs::write(&input, &bytes).unwrap();

        let mut previous = Vec::new();
        for layer in 1..=3 {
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
            decode.max_layers = NonZeroU16::new(layer);
            let ours = decode_planar64(&bytes, decode).unwrap();
            let pixels = &ours.components[0].samples;
            assert_eq!(actual.len(), samples.len());
            assert_eq!(pixels.len(), samples.len());
            for (i, &value) in actual.iter().enumerate() {
                assert_eq!(
                    u64::from(value),
                    pixels[i],
                    "layer {layer}, refine {refine}, pixel {i}"
                );
            }
            assert!(actual.windows(2).any(|pair| pair[0] != pair[1]));
            assert_ne!(actual, previous);
            assert_eq!(pixels == &samples, layer == 3);
            previous = actual;
        }
    }
    fs::remove_file(input).unwrap();
    fs::remove_dir(dir).unwrap();
}
