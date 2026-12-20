#![cfg(feature = "encode")]
//! Check cumulative packet budgets and independently decode each LRCP layer.
use jpeg2k::{rate, Jpeg2kOptions, ProgressionOrder};
use std::{fs, process::Command};

// One tile-part, one component and one precinct per resolution. All
// structural bytes (including the final EOC) count against every budget.
fn cumulative_sizes(stream: &[u8], layers: usize) -> Vec<usize> {
    let plt = stream.windows(2).position(|m| m == [0xff, 0x58]).unwrap();
    let size = usize::from(u16::from_be_bytes([stream[plt + 2], stream[plt + 3]]));
    assert_eq!(stream[plt + 4], 0);
    let sod = plt + 2 + size;
    assert_eq!(&stream[sod..sod + 2], &[0xff, 0x93]);
    assert_eq!(&stream[stream.len() - 2..], &[0xff, 0xd9]);
    let mut total = sod + 4;
    let mut sizes = Vec::new();
    let mut packets = 0;
    let mut length = 0;
    for &b in &stream[plt + 5..sod] {
        length = length * 128 + usize::from(b & 127);
        if b < 128 {
            total += length;
            length = 0;
            packets += 1;
            if packets % 4 == 0 {
                sizes.push(total);
            }
        }
    }
    assert!(stream[sod - 1] < 128);
    assert_eq!(packets, 4 * layers);
    assert_eq!(total, stream.len());
    sizes
}

#[test]
fn openjpeg_ratio_layers() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_ratio_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let pixels: Vec<u16> = (0..128 * 128u32)
        .map(|i| ((i * 37 + i * i / 7 + 17 * (i / 128)) % 256) as u16)
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 3;
    opts.progression = ProgressionOrder::Lrcp;
    opts.plt = true;
    for ratios in [&[8., 4., 1.][..], &[8., 3.]] {
        let result = rate::encode_ratios(&pixels, 128, 128, &opts, ratios).unwrap();
        let sizes = cumulative_sizes(&result.bytes, ratios.len());
        assert_eq!(sizes, result.layer_bytes);
        fs::write(dir.join("image.j2k"), result.bytes).unwrap();
        // The first preview must improve over an empty midpoint image.
        let mut previous: u64 = pixels
            .iter()
            .map(|p| u64::from(p.abs_diff(128)).pow(2))
            .sum();
        for (i, &ratio) in ratios.iter().enumerate() {
            let layer = i + 1;
            if ratio > 1. {
                assert!(sizes[i] <= (pixels.len() as f64 / ratio) as usize);
            }
            let output = Command::new("opj_decompress")
                .current_dir(&dir)
                .args([
                    "-i",
                    "image.j2k",
                    "-o",
                    "layer.raw",
                    "-l",
                    &layer.to_string(),
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let decoded = fs::read(dir.join("layer.raw")).unwrap();
            assert_eq!(decoded.len(), pixels.len());
            let error: u64 = decoded
                .iter()
                .zip(&pixels)
                .map(|(&v, &p)| u64::from(p.abs_diff(u16::from(v))).pow(2))
                .sum();
            assert!(error < previous, "layer {layer} did not improve quality");
            previous = error;
            assert_eq!(error == 0, ratio == 1.);
            eprintln!(
                "OpenJPEG layer {layer}, ratio {ratio}, {} bytes, SSE {error}",
                sizes[i]
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
