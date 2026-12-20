#![cfg(feature = "encode")]
use jpeg2k::{encode_planar, ComponentPlane, Jpeg2kOptions, PlanarImage};
use std::{fs, process::Command};

#[test]
fn openjpeg_upsample_offset() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_up_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for (dx, dy) in [(2u8, 2u8), (3, 2), (1, 3), (3, 1)] {
        let width = 12u32.div_ceil(dx.into()) - 1;
        let height = 10u32.div_ceil(dy.into()) - 1;
        let mut image = PlanarImage {
            origin: (1, 1),
            width: 11,
            height: 9,
            components: vec![
                ComponentPlane {
                    width: 11,
                    height: 9,
                    sampling: (1, 1),
                    precision: 8,
                    signed: false,
                    samples: vec![97; 99],
                },
                ComponentPlane {
                    width,
                    height,
                    sampling: (dx, dy),
                    precision: 8,
                    signed: false,
                    samples: (1..=width as u16 * height as u16).collect(),
                },
            ],
        };
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = 0;
        let mut bytes = vec![];
        encode_planar(&image, &opts, &mut bytes).unwrap();
        fs::write(dir.join("image.j2k"), bytes).unwrap();
        let output = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "image.j2k", "-o", "image.rawl", "-upsample"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let expected = fs::read(dir.join("image.rawl")).unwrap();
        image.upsample(198).unwrap();
        let actual: Vec<_> = image
            .components
            .iter()
            .flat_map(|p| p.samples.iter().map(|&x| x as u8))
            .collect();
        assert_eq!(actual, expected, "{dx}x{dy}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn openjpeg_force_rgb() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_gray_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut image = PlanarImage {
        origin: (0, 0),
        width: 13,
        height: 11,
        components: vec![ComponentPlane {
            width: 13,
            height: 11,
            sampling: (1, 1),
            precision: 8,
            signed: false,
            samples: (0..143u16).map(|x| (x * 17) % 256).collect(),
        }],
    };
    let mut bytes = vec![];
    jpeg2k::encode_jp2_planar(
        &image,
        jpeg2k::Jp2ColorSpace::Gray,
        &Jpeg2kOptions::default(),
        &mut bytes,
    )
    .unwrap();
    fs::write(dir.join("gray.jp2"), bytes).unwrap();
    let output = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "gray.jp2", "-o", "rgb.rawl", "-force-rgb"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let expected = fs::read(dir.join("rgb.rawl")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    image.expand_gray_to_rgb(429).unwrap();
    let actual: Vec<_> = image
        .components
        .iter()
        .flat_map(|p| p.samples.iter().map(|&v| v as u8))
        .collect();
    assert_eq!(actual, expected);
}
