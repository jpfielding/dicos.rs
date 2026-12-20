#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

#[test]
fn refinement_reconstructs_odd_stripes_and_stuffed_bits() {
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.preview_layers = vec![1];
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    for causal in [false, true] {
        opts.code_block_style.vertical_causal = causal;
        for (width, height) in [(1, 31), (31, 1), (4, 4), (7, 5), (63, 61), (64, 64)] {
            for first in [127, 129, 125, 131] {
                let mut samples = vec![first; (width * height) as usize];
                samples[0] = 131;
                let mut stream = Vec::new();
                encode_gray64(&samples, width, height, &opts, &mut stream).unwrap();
                let img = decode_planar64(&stream, decode).unwrap();
                assert_eq!(img.components[0].samples, samples);
            }
        }
    }
}

#[test]
fn openjpeg_checks_preview_and_single_packet_ht_refinement() {
    use std::{fs, process::Command};
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.preview_layers = vec![1];
    opts.sop = true;
    let samples: Vec<u64> = [131, 127, 125, 129]
        .into_iter()
        .cycle()
        .take(7 * 5)
        .collect();
    let mut stream = Vec::new();
    encode_gray64(&samples, 7, 5, &opts, &mut stream).unwrap();
    // One block. After SOP #1, packet present, block included and
    // pass count 10 mean exactly SigProp + MagRef, excluding fallback cleanup.
    let second = stream
        .windows(6)
        .position(|w| w == [0xff, 0x91, 0, 4, 0, 1])
        .unwrap();
    let first = stream
        .windows(6)
        .position(|w| w == [0xff, 0x91, 0, 4, 0, 0])
        .unwrap()
        + 6;
    // Pin the fixture headers and segment lengths before moving any bytes.
    assert_eq!(&stream[first..first + 3], &[0xc0, 0x56, 0x80]);
    assert_eq!(second - first - 3, 13);
    assert_eq!(&stream[second + 6..second + 8], &[0xe2, 0]);
    assert_eq!(stream.len() - second - 8 - 2, 8);
    // OpenJPEG 2.5.4 t2.c:1265-1278 reopens segment zero on the next
    // packet and reads another cleanup length instead of the refinement.
    // To isolate this in the reference decoder, change only the default
    // maxpasses assignment at t2.c:1701 from 109 to
    // (first && (cblksty & J2K_CCP_CBLKSTY_HT)) ? 1 : 109.
    // The same split stream then decodes pixel-exactly with both interop
    // flags enabled. This experiment covers one cleanup plus two refinements.
    opts.preview_layers.clear();
    opts.ht_single_layer_refinement = true;
    let mut combined = Vec::new();
    encode_gray64(&samples, 7, 5, &opts, &mut combined).unwrap();
    assert_eq!(&combined[first..first + 4], &[0xc0, 0x72, 0xd4, 0]);
    assert_eq!(&combined[first + 4..first + 17], &stream[first + 3..second]);
    assert_eq!(&combined[first + 17..], &stream[second + 8..]);
    // Always verify the split packet lengths and both reconstructions,
    // even on hosts without OpenJPEG.
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    let full = decode_planar64(&stream, decode).unwrap();
    assert_eq!(full.components[0].samples, samples);
    let single = decode_planar64(&combined, decode).unwrap();
    assert_eq!(single.components[0].samples, samples);
    decode.max_layers = std::num::NonZeroU16::new(1);
    let preview = decode_planar64(&stream, decode).unwrap();
    assert_ne!(preview.components[0].samples, samples);
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ht-refinement-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("input.j2k");
    let output = dir.join("output.raw");
    let mut cases = vec![(1, &stream), (2, &combined)];
    if std::env::var_os("DICOS_HT_SPLIT_INTEROP").is_some() {
        cases.push((2, &stream));
    }
    for (layer, data) in cases {
        fs::write(&input, data).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .arg("-l")
            .arg(layer.to_string())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let actual = fs::read(&output).unwrap();
        fs::remove_file(&output).unwrap();
        let pixels = if layer == 1 {
            &preview.components[0].samples
        } else {
            &samples
        };
        assert_eq!(actual.len(), pixels.len());
        for (i, (&a, &b)) in actual.iter().zip(pixels).enumerate() {
            assert_eq!(u64::from(a), b, "layer {layer}, pixel {i}");
        }
    }
    fs::remove_file(input).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn single_packet_refinement_and_cleanup_fallback() {
    let mut opts = Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precision = 8;
    opts.ht_single_layer_refinement = true;
    let encode = |opts: &Jpeg2kOptions, samples: &[u64]| {
        let mut stream = Vec::new();
        encode_gray64(samples, 5, 1, opts, &mut stream)?;
        Ok::<_, jpeg2k::error::CodecError>(stream)
    };
    let dense = [131; 5];
    assert!(encode(&opts, &dense).is_err());
    opts.high_throughput = true;
    opts.preview_layers = vec![1];
    assert!(encode(&opts, &dense).is_err());
    opts.preview_layers.clear();
    let mut decode = DecodeOptions::default();
    decode.high_throughput = true;
    for samples in [dense, [131, 128, 128, 128, 129], [129; 5], [128; 5]] {
        let stream = encode(&opts, &samples).unwrap();
        assert_eq!(
            decode_planar64(&stream, decode).unwrap().components[0].samples,
            samples
        );
        let mut plain = opts.clone();
        plain.ht_single_layer_refinement = false;
        assert_eq!(
            stream == encode(&plain, &samples).unwrap(),
            samples != dense
        );
    }
}
