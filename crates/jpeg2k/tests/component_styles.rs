#![cfg(feature = "encode")]
use jpeg2k::{
    decode_planar, encode_planar, packet_index, read_header, ComponentPlane, Jpeg2kOptions,
    PlanarImage,
};

fn image(count: usize) -> PlanarImage {
    PlanarImage {
        width: 9,
        height: 7,
        origin: (0, 0),
        components: (0..count)
            .map(|c| ComponentPlane {
                width: 9,
                height: 7,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: (0..63).map(|i| ((c * 17 + i * 37) % 256) as u16).collect(),
            })
            .collect(),
    }
}

#[test]
fn extra_components_use_their_own_coding_and_quantization() {
    for count in [4, 256, 257, 300] {
        let input = image(count);
        let last = count - 1;
        let mut options = Jpeg2kOptions::default();
        options.num_decomp_levels = 0;
        let mut coding = options.default_coding();
        coding.num_decomp_levels = 1;
        coding.cb_width_exp = 3;
        coding.cb_height_exp = 3;
        coding.precinct_exponents = vec![(2, 2), (3, 3)];
        options.set_component_coding(last, Some(coding)).unwrap();
        let mut data = vec![];
        encode_planar(&input, &options, &mut data).unwrap();
        assert_eq!(read_header(&data).unwrap().components.len(), count);
        // Ccoc and Cqcc widen together when Csiz exceeds 256.
        let index = (last as u16).to_be_bytes();
        let id = &index[usize::from(count <= 256)..];
        for marker in [0x53, 0x5d] {
            let pos = data.windows(2).position(|m| m == [0xff, marker]).unwrap();
            assert_eq!(&data[pos + 4..pos + 4 + id.len()], id);
            if marker == 0x53 {
                let start = pos + 4 + id.len();
                assert_eq!(&data[start..start + 4], &[1, 1, 1, 1]);
                assert_eq!(&data[start + 6..start + 8], &[0x22, 0x33]);
            }
        }
        let packets = packet_index(&data, Default::default()).unwrap();
        let fine: Vec<_> = packets.iter().filter(|p| p.resolution == 1).collect();
        assert_eq!(fine.len(), 2);
        assert!(fine.iter().all(|p| usize::from(p.component) == last));
        assert_eq!(decode_planar(&data, Default::default()).unwrap(), input);
    }
}

#[test]
fn absent_component_fails_before_output_and_can_be_cleared() {
    let input = image(4);
    let mut options = Jpeg2kOptions::default();
    let mut coding = options.default_coding();
    coding.num_decomp_levels = 1;
    assert!(options
        .set_component_coding(usize::MAX, Some(coding.clone()))
        .is_err());
    options.set_component_coding(256, Some(coding)).unwrap();
    let mut data = vec![0xab];
    assert!(encode_planar(&input, &options, &mut data).is_err());
    assert_eq!(data, [0xab]);
    options.set_component_coding(256, None).unwrap();
    encode_planar(&input, &options, &mut data).unwrap();
    assert_eq!(
        decode_planar(&data[1..], Default::default()).unwrap(),
        input
    );
}

#[test]
fn openjpeg_reads_late_component_styles() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for index in [3, 255, 256] {
        let input = image(index + 1);
        let mut options = Jpeg2kOptions::default();
        options.num_decomp_levels = 0;
        let mut coding = options.default_coding();
        coding.num_decomp_levels = 1;
        coding.cb_width_exp = 3;
        options.set_component_coding(index, Some(coding)).unwrap();
        let mut data = Vec::new();
        encode_planar(&input, &options, &mut data).unwrap();
        let base = std::env::temp_dir().join(format!("j2k_styles_{}", std::process::id()));
        let source = base.with_extension("j2k");
        let dest = base.with_extension("pgm");
        std::fs::write(&source, data).unwrap();
        let result = std::process::Command::new("opj_decompress")
            .arg("-i")
            .arg(&source)
            .arg("-o")
            .arg(&dest)
            .arg("-c")
            .arg(index.to_string())
            .output()
            .unwrap();
        std::fs::remove_file(source).unwrap();
        assert!(
            result.status.success(),
            "{index}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = std::fs::read(&dest).unwrap();
        std::fs::remove_file(dest).unwrap();
        let expected: Vec<_> = input.components[index]
            .samples
            .iter()
            .map(|&v| v as u8)
            .collect();
        assert!(
            bytes.starts_with(b"P5") && bytes.ends_with(&expected),
            "component {index}"
        );
    }
}

#[cfg(feature = "htj2k")]
#[test]
fn ht_late_override_round_trips() {
    let input = image(257);
    let mut opts = Jpeg2kOptions::default();
    opts.high_throughput = true;
    opts.num_decomp_levels = 0;
    let mut coding = opts.default_coding();
    coding.num_decomp_levels = 1;
    opts.set_component_coding(256, Some(coding)).unwrap();
    opts.limit_ht_block_sizes();
    let mut bytes = Vec::new();
    encode_planar(&input, &opts, &mut bytes).unwrap();
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = true;
    assert_eq!(decode_planar(&bytes, decode).unwrap(), input);
}

#[test]
fn indexed_overrides_share_rgb_slots_and_validate_before_replacement() {
    let mut opts = Jpeg2kOptions::default();
    let coding = opts.default_coding();
    opts.set_component_coding(1, Some(coding.clone())).unwrap();
    assert_eq!(opts.component_coding[1].as_ref(), Some(&coding));
    opts.component_coding[1] = None;
    assert!(opts.component_style(1).is_none());
    opts.set_component_coding(16_383, Some(coding.clone()))
        .unwrap();
    let mut invalid = coding.clone();
    invalid.cb_width_exp = 0;
    assert!(opts.set_component_coding(16_383, Some(invalid)).is_err());
    assert_eq!(opts.component_style(16_383), Some(&coding));
    assert!(opts.set_component_coding(16_384, Some(coding)).is_err());
    assert!(opts.component_style(usize::MAX).is_none());
}
