#![cfg(feature = "encode")]
use jpeg2k::{decode_planar64, encode_gray64, DecodeOptions, Jpeg2kOptions};

#[test]
fn openjpeg_quantization_is_explicit() {
    let source: Vec<u64> = (0..256).map(|i| 128 + i % 32).collect();
    for levels in [0, 1] {
        let mut options = Jpeg2kOptions::default();
        options.precision = 8;
        options.num_decomp_levels = levels;
        let mut encoded = Vec::new();
        encode_gray64(&source, 16, 16, &options, &mut encoded).unwrap();
        let marker = |code| encoded.windows(2).position(|w| w == [255, code]).unwrap();
        let cod = marker(0x52);
        let q = marker(0x5c);
        let end = q + 2 + usize::from(u16::from_be_bytes([encoded[q + 2], encoded[q + 3]]));
        for style in [0, 1, 2] {
            let mut data = encoded.clone();
            if style == 0 {
                data[cod + 13] = 0;
            } else {
                // Derived quantization shares one exponent. Allow two
                // extra bit-planes to cover the HH band of the 5/3 source.
                let count = if style == 1 { 1 } else { end - q - 5 };
                let mut steps = vec![0, (3 + 2 * count) as u8, data[q + 4] | style];
                for &exp in &data[q + 5..q + 5 + count] {
                    steps.extend([(exp + if style == 1 { 16 } else { 0 }) | 4, 0]);
                    // nonzero mantissa
                }
                data.splice(q + 2..end, steps);
            }
            let mut opts = DecodeOptions::default();
            assert!(decode_planar64(&data, opts).is_err());
            opts.openjpeg_quantization = true;
            opts.require_reversible = true;
            assert!(decode_planar64(&data, opts).is_err());
            opts.require_reversible = false;
            let actual = decode_planar64(&data, opts)
                .unwrap()
                .components
                .remove(0)
                .samples;
            match style {
                0 => assert_eq!(actual[1], if levels == 0 { 130 } else { 129 }),
                1 => assert_eq!(actual[1], if levels == 0 { 134 } else { 149 }),
                _ => assert_eq!(actual, source),
            }
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let base = std::env::temp_dir().join(format!("opj-quant-{}", std::process::id()));
                let input = base.with_extension("j2k");
                let output = base.with_extension("raw");
                std::fs::write(&input, &data).unwrap();
                let result = std::process::Command::new("opj_decompress")
                    .arg("-i")
                    .arg(&input)
                    .arg("-o")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
                let peer = std::fs::read(&output).unwrap();
                std::fs::remove_file(input).unwrap();
                std::fs::remove_file(output).unwrap();
                assert_eq!(peer.len(), actual.len());
                for (i, (&a, b)) in actual.iter().zip(peer).enumerate() {
                    assert_eq!(a, u64::from(b), "style={style} levels={levels} pixel={i}");
                }
            }
        }
    }
}
