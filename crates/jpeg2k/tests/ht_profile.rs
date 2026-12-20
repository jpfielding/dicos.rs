#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar,
    profile::HtProfile::{Broadcast, Imf},
    read_header, tile_part_index, ComponentPlane, DecodeOptions, PlanarImage, ProgressionOrder,
    Quantization, QuantizationStep,
};

fn image(width: u32, height: u32, sampling: &[(u8, u8)]) -> PlanarImage {
    let components = sampling
        .iter()
        .enumerate()
        .map(|(c, &(dx, dy))| {
            let w = width.div_ceil(dx.into());
            let h = height.div_ceil(dy.into());
            ComponentPlane {
                width: w,
                height: h,
                sampling: (dx, dy),
                precision: 10,
                signed: false,
                samples: (0..w * h)
                    .map(|i| ((i * 13 + c as u32 * 157) % 1024) as u16)
                    .collect(),
            }
        })
        .collect();
    PlanarImage {
        width,
        height,
        origin: (0, 0),
        components,
    }
}

fn check(data: &[u8], input: &PlanarImage, tiles: usize, lossy: bool) {
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    let header = read_header(data).unwrap();
    assert!(header.high_throughput);
    assert_ne!(header.capabilities & 0x4000, 0);
    assert_eq!(header.progression, ProgressionOrder::Cprl);
    let parts = tile_part_index(data, opts).unwrap();
    let n = input.components.len();
    assert_eq!(parts.len(), tiles * n);
    let main = &data[..parts[0].range.start];
    assert!(main.windows(8).any(|v| v == [0xff, 0x50, 0, 8, 0, 2, 0, 0]));
    let tlm = main.windows(2).position(|v| v == [0xff, 0x55]).unwrap();
    let len = u16::from_be_bytes([main[tlm + 2], main[tlm + 3]]) as usize;
    assert_eq!(len, 4 + 5 * parts.len());
    assert_eq!(&main[tlm + 4..tlm + 6], &[0, 0x50]);
    for (i, part) in parts.iter().enumerate() {
        let pos = tlm + 6 + i * 5;
        assert_eq!((part.tile as usize, part.part as usize), (i / n, i % n));
        assert_eq!(main[pos] as u16, part.tile);
        assert_eq!(
            &main[pos + 1..pos + 5],
            &(part.range.len() as u32).to_be_bytes()
        );
    }
    let output = decode_planar(data, opts).unwrap();
    if !lossy {
        assert!(output == *input);
    } else {
        assert_eq!(output.components.len(), n);
        for (actual, expected) in output.components.iter().zip(&input.components) {
            assert_eq!(actual.sampling, expected.sampling);
            assert_eq!(actual.samples.len(), expected.samples.len());
            assert!(actual
                .samples
                .iter()
                .zip(&expected.samples)
                .all(|(&a, &b)| a.abs_diff(b) < 32));
        }
    }
}

#[test]
fn component_parts_and_tile_lengths() {
    for profile in [Broadcast, Imf] {
        for sampling in [[(1, 1); 3], [(1, 1), (2, 1), (2, 1)]] {
            let input = image(67, 35, &sampling);
            let mut opts = profile.options(2).unwrap();
            check(&profile.encode(&input, &opts).unwrap(), &input, 1, false);
            opts.quantization = Quantization::ScalarExpounded(vec![QuantizationStep {
                exponent: 10,
                mantissa: 0,
            }]);
            check(&profile.encode(&input, &opts).unwrap(), &input, 1, true);
        }
    }
}

#[test]
fn tile_geometry_and_reversibility() {
    let input = image(64, 64, &[(1, 1), (2, 1), (2, 1), (1, 1)]);
    let mut opts = Broadcast.options(2).unwrap();
    opts.tile_width = 32;
    opts.tile_height = 64;
    assert!(Broadcast.encode(&input, &opts).is_err());
    opts.tile_height = 32;
    check(&Broadcast.encode(&input, &opts).unwrap(), &input, 4, false);

    let input = image(1056, 32, &[(1, 1)]);
    let mut opts = Imf.options(4).unwrap();
    opts.tile_width = 1024;
    opts.tile_height = 1024;
    check(&Imf.encode(&input, &opts).unwrap(), &input, 2, false);
    opts.num_decomp_levels = 5;
    opts.precinct_exponents.push((8, 8));
    assert!(Imf.encode(&input, &opts).is_err());
    opts.num_decomp_levels = 4;
    opts.precinct_exponents.pop();
    opts.quantization = Quantization::ScalarExpounded(vec![QuantizationStep {
        exponent: 10,
        mantissa: 0,
    }]);
    assert!(Imf.encode(&input, &opts).is_err());
}

#[test]
fn reject_invalid_profile_geometry() {
    for (profile, levels, channels, precision) in [(Broadcast, 5, 4, 12), (Imf, 7, 3, 16)] {
        assert!(profile.options(0).is_err());
        assert!(profile.options(levels).is_ok());
        assert!(profile.options(levels + 1).is_err());
        let opts = profile.options(2).unwrap();
        let reject = |input: &PlanarImage| assert!(profile.encode(input, &opts).is_err());
        reject(&image(64, 32, &vec![(1, 1); channels + 1]));
        reject(&image(64, 32, &[(1, 1), (2, 1), (1, 1)]));
        reject(&image(64, 32, &[(1, 1), (2, 2), (2, 2)]));
        reject(&image(64, 32, &[(2, 1)]));
        let mut input = image(64, 32, &[(1, 1)]);
        input.origin = (1, 0);
        reject(&input);
        input.origin = (0, 0);
        input.components[0].signed = true;
        input.components[0].samples.fill(42);
        reject(&input);
        input.components[0].signed = false;
        input.components[0].precision = 7;
        reject(&input);
        input.components[0].precision = precision;
        assert!(profile.encode(&input, &opts).is_ok());
        input.components[0].precision += 1;
        reject(&input);
    }
    let opts = Imf.options(2).unwrap();
    for (w, h) in [(8193, 16), (16, 6225)] {
        assert!(Imf.encode(&image(w, h, &[(1, 1)]), &opts).is_err());
    }
}

#[test]
fn incompatible_coding_overrides_are_rejected() {
    let input = image(64, 32, &[(1, 1)]);
    for profile in [Broadcast, Imf] {
        let preset = profile.options(2).unwrap();
        let reject = |change: fn(&mut jpeg2k::Jpeg2kOptions)| {
            let mut opts = preset.clone();
            change(&mut opts);
            assert!(profile.encode(&input, &opts).is_err());
        };
        reject(|o| o.tlm = false);
        reject(|o| o.tile_parts = jpeg2k::TileParts::Single);
        reject(|o| o.high_throughput = false);
        reject(|o| o.progression = ProgressionOrder::Lrcp);
        reject(|o| o.precinct_exponents[0] = (8, 8));
        reject(|o| o.precinct_exponents[1] = (7, 7));
        reject(|o| o.cb_height_exp = 4);
        reject(|o| o.tile_origin = (1, 0));
        let mut wider = preset;
        wider.cb_width_exp = 6;
        assert_eq!(profile.encode(&input, &wider).is_ok(), profile == Broadcast);
    }
}

#[test]
fn openjpeg_reads_subsampled_component_parts() {
    use std::{fs, process::Command};
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ht-profile-pgx-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for profile in [Broadcast, Imf] {
        let mut options = profile.options(3).unwrap();
        let mut sampling = vec![(1, 1), (2, 1), (2, 1)];
        if profile == Broadcast {
            sampling.push((1, 1));
            options.tile_width = 64;
            options.tile_height = 32;
        }
        let input = image(113, 57, &sampling);
        let encoded = profile.encode(&input, &options).unwrap();
        fs::write(dir.join("frame.j2k"), encoded).unwrap();
        for (index, component) in input.components.iter().enumerate() {
            let output = Command::new("opj_decompress")
                .current_dir(&dir)
                .args([
                    "-i",
                    "frame.j2k",
                    "-o",
                    "plane.pgx",
                    "-c",
                    &index.to_string(),
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{profile:?} plane {index}: {output:?}"
            );
            let file = dir.join("plane_0.pgx");
            let bytes = fs::read(&file).unwrap();
            fs::remove_file(file).unwrap();
            let header = format!("PG ML + 10 {} {}\n", component.width, component.height);
            let data = bytes.strip_prefix(header.as_bytes()).unwrap();
            assert!(
                data.iter()
                    .copied()
                    .eq(component.samples.iter().flat_map(|v| v.to_be_bytes())),
                "{profile:?} plane {index}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
