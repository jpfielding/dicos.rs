#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions, PacketHeaders, ProgressionOrder,
};
use std::{fs, num::NonZeroU16, process::Command};

#[test]
fn openjpeg_reads_part1_resolution_layers_with_packed_headers() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("part1-resolution-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let samples: Vec<u64> = (0..45 * 39).map(|i| (i * 37 + i * i) % 256).collect();
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.set_resolution_layers(&[2, 1]).unwrap();
    assert!(!opts.high_throughput);
    for (headers, progression) in [
        (PacketHeaders::Main, ProgressionOrder::Lrcp),
        (PacketHeaders::TilePart, ProgressionOrder::Cprl),
    ] {
        opts.packet_headers = headers;
        opts.progression = progression;
        let mut stream = Vec::new();
        encode_gray64(&samples, 45, 39, &opts, &mut stream).unwrap();
        fs::write(dir.join("input.j2k"), &stream).unwrap();
        let mut previous = Vec::new();
        for layer in 1..=3 {
            let output = Command::new("opj_decompress")
                .current_dir(&dir)
                .args([
                    "-i",
                    "input.j2k",
                    "-o",
                    "output.raw",
                    "-l",
                    &layer.to_string(),
                ])
                .output()
                .expect("DICOS_INTEROP requires opj_decompress");
            assert!(
                output.status.success(),
                "{headers:?} layer {layer}: {output:?}"
            );
            let peer: Vec<_> = fs::read(dir.join("output.raw"))
                .unwrap()
                .into_iter()
                .map(u64::from)
                .collect();
            fs::remove_file(dir.join("output.raw")).unwrap();
            let mut decode = DecodeOptions::default();
            decode.max_layers = NonZeroU16::new(layer);
            let ours = decode_planar64(&stream, decode).unwrap();
            assert_eq!(
                peer, ours.components[0].samples,
                "{headers:?} layer {layer}"
            );
            assert_ne!(peer, previous);
            assert_eq!(peer == samples, layer == 3);
            previous = peer;
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
