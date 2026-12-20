#![cfg(feature = "encode")]
use jpeg2k::{
    ComponentPlane, DecodeOptions, Jpeg2kOptions, PlanarImage, Quantization, VisualComponent,
};
use std::{fs, process::Command};

fn component(sampling: (u8, u8), seed: u32) -> ComponentPlane {
    let width = 65u32.div_ceil(sampling.0.into());
    let height = 49u32.div_ceil(sampling.1.into());
    ComponentPlane {
        width,
        height,
        sampling,
        precision: 8,
        signed: false,
        samples: (0..width * height)
            .map(|i| ((i % width * seed + i / width * 7 + seed * 5) % 256) as u16)
            .collect(),
    }
}

fn compare(data: &[u8], decoded: &PlanarImage) {
    let dir = std::env::temp_dir().join(format!("jpeg2k-ycbcr-quality-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("image.j2k"), data).unwrap();
    for (c, plane) in decoded.components.iter().enumerate() {
        // Select one component at a time to prevent automatic conversion to RGB.
        let output = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "image.j2k", "-o", "plane.pgx", "-c", &c.to_string()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let path = dir.join("plane_0.pgx");
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(path).unwrap();
        let header = format!("PG ML + 8 {} {}\n", plane.width, plane.height);
        let pixels = bytes.strip_prefix(header.as_bytes()).unwrap();
        assert_eq!(pixels.len(), plane.samples.len());
        let peak = pixels
            .iter()
            .zip(&plane.samples)
            .map(|(&a, &b)| b.abs_diff(u16::from(a)))
            .max()
            .unwrap();
        assert!(peak <= 1, "component {c}, peak {peak}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_planes_use_their_own_visual_weights() {
    for chroma in [(1, 1), (2, 1), (2, 2)] {
        let image = PlanarImage {
            width: 65,
            height: 49,
            origin: (0, 0),
            components: vec![
                component((1, 1), 3),
                component(chroma, 11),
                component(chroma, 17),
            ],
        };
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = 3;
        opts.multi_component_transform = true;
        opts.set_ycbcr_quality_factor(85., &image).unwrap();
        assert!(!opts.multi_component_transform);
        for (i, role) in [
            VisualComponent::Luma,
            VisualComponent::Cb,
            VisualComponent::Cr,
        ]
        .into_iter()
        .enumerate()
        {
            let expected =
                Quantization::from_quality_factor(85., 8, role, image.components[i].sampling, 3)
                    .unwrap();
            let actual = opts.component_quantization[i]
                .clone()
                .map(Quantization::ScalarExpounded)
                .unwrap_or_else(|| opts.quantization.clone());
            assert_eq!(actual, expected);
        }
        for ht in [false, true] {
            if ht && !cfg!(feature = "htj2k") {
                continue;
            }
            opts.high_throughput = ht;
            let mut bytes = Vec::new();
            jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
            let mut decode = DecodeOptions::default();
            decode.high_throughput = ht;
            let decoded = jpeg2k::decode_planar(&bytes, decode).unwrap();
            assert_eq!(decoded.components.len(), 3);
            for (p, q) in image.components.iter().zip(&decoded.components) {
                assert_eq!(
                    (p.width, p.height, p.sampling),
                    (q.width, q.height, q.sampling)
                );
                assert!(q.samples.windows(2).any(|x| x[0] != x[1]));
            }
            if std::env::var_os("DICOS_INTEROP").is_some() {
                compare(&bytes, &decoded);
            }
        }
    }
}

#[cfg(feature = "htj2k")]
#[test]
fn openjph_native_pixels_in_both_directions() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    for dy in [1, 2] {
        let image = PlanarImage {
            width: 65,
            height: 49,
            origin: (0, 0),
            components: vec![
                component((1, 1), 3),
                component((2, dy), 11),
                component((2, dy), 17),
            ],
        };
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = 3;
        opts.high_throughput = true;
        opts.set_ycbcr_quality_factor(85., &image).unwrap();
        let mut stream = Vec::new();
        jpeg2k::encode_planar(&image, &opts, &mut stream).unwrap();
        let dir = std::env::temp_dir().join(format!("jpeg2k-ojph-yuv-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("rust.j2c"), stream).unwrap();
        let samples: Vec<u8> = image
            .components
            .iter()
            .flat_map(|c| c.samples.iter().map(|&x| x as u8))
            .collect();
        fs::write(dir.join("input.yuv"), samples).unwrap();
        let peer = Command::new("ojph_compress")
            .current_dir(&dir)
            .args([
                "-i",
                "input.yuv",
                "-o",
                "peer.j2c",
                "-dims",
                "{65,49}",
                "-num_comps",
                "3",
                "-signed",
                "false,false,false",
                "-bit_depth",
                "8,8,8",
                "-qfactor",
                "85",
                "-num_decomps",
                "3",
                "-downsamp",
            ])
            .arg(format!("{{1,1}},{{2,{dy}}},{{2,{dy}}}"))
            .output()
            .unwrap();
        assert!(peer.status.success(), "{peer:?}");
        for source in ["rust.j2c", "peer.j2c"] {
            let peer = Command::new("ojph_expand")
                .current_dir(&dir)
                .args(["-i", source, "-o", "decoded.yuv"])
                .output()
                .unwrap();
            assert!(peer.status.success(), "{peer:?}");
            let reference = fs::read(dir.join("decoded.yuv")).unwrap();
            fs::remove_file(dir.join("decoded.yuv")).unwrap();
            let mut decode = DecodeOptions::default();
            decode.high_throughput = true;
            let decoded =
                jpeg2k::decode_planar(&fs::read(dir.join(source)).unwrap(), decode).unwrap();
            let actual = decoded.components.iter().flat_map(|c| &c.samples);
            assert_eq!(actual.clone().count(), reference.len());
            let peak = actual
                .zip(reference)
                .map(|(a, b)| a.abs_diff(u16::from(b)))
                .max()
                .unwrap();
            assert!(peak <= 1, "{source}, dy={dy}, peak={peak}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
