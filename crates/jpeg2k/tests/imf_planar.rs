#![cfg(feature = "encode")]
use jpeg2k::{decode_planar, profile::Profile, ComponentPlane, PlanarImage};
use std::{fs, process::Command};

fn image(bits: &[u8], step: u8) -> PlanarImage {
    let components = bits
        .iter()
        .enumerate()
        .map(|(i, &precision)| {
            let dx = if i == 0 { 1 } else { step };
            let width = 65u32.div_ceil(dx.into());
            let max = (1u32 << precision) - 1;
            let samples = (0..width * 64)
                .map(|n| ((n * 137 + i as u32 * 91) & max) as u16)
                .collect();
            ComponentPlane {
                width,
                height: 64,
                precision,
                signed: false,
                sampling: (dx, 1),
                samples,
            }
        })
        .collect();
    PlanarImage {
        width: 65,
        height: 64,
        origin: (0, 0),
        components,
    }
}

#[test]
fn planar_precision_and_sampling() {
    let profile = Profile::Imf2K { reversible: true };
    for bits in 8..=16 {
        for image in [
            image(&[bits], 1),
            image(&[bits, bits], 2),
            image(&[bits, bits, bits], 1),
            image(&[bits, 12, 16], 2),
        ] {
            let encoded = profile.encode_imf_planar(&image, 4, 2, 24).unwrap();
            assert_eq!(&encoded[6..8], &[7, 0x24]);
            assert_eq!(decode_planar(&encoded, Default::default()).unwrap(), image);
        }
    }
}

#[test]
fn rejects_non_imf_grids_and_samples() {
    let reject = |im: &PlanarImage| {
        assert!(Profile::Imf4K { reversible: true }
            .encode_imf_planar(im, 0, 0, 24)
            .is_err())
    };
    reject(&image(&[], 1));
    reject(&image(&[8; 4], 1));
    reject(&image(&[7], 1));
    reject(&image(&[17], 1));
    reject(&image(&[8; 3], 3));
    let mut im = image(&[8; 3], 2);
    assert!(Profile::Cinema2K24
        .encode_imf_planar(&im, 0, 0, 24)
        .is_err());
    im.components[2] = image(&[8], 1).components.remove(0);
    reject(&im);
    im.components.swap(0, 1);
    reject(&im);
    let mut im = image(&[8], 1);
    im.origin = (1, 0);
    reject(&im);
    im.origin = (0, 0);
    im.components[0].signed = true;
    reject(&im);
    im.components[0].signed = false;
    im.components[0].samples[0] = 256;
    reject(&im);
}

#[test]
fn openjpeg_reads_native_imf_components() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("imf_planar_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for reversible in [true, false] {
        let profile = Profile::Imf4K { reversible };
        for im in [
            image(&[8], 1),
            image(&[12; 2], 2),
            image(&[16; 3], 1),
            image(&[8, 12, 16], 2),
        ] {
            let bytes = profile.encode_imf_planar(&im, 4, 2, 24).unwrap();
            let decoded = decode_planar(&bytes, Default::default()).unwrap();
            fs::write(dir.join("frame.j2k"), bytes).unwrap();
            for (index, p) in decoded.components.iter().enumerate() {
                // Decode each component alone to bypass automatic sYCC conversion.
                let out = Command::new("opj_decompress")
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
                assert!(out.status.success(), "{out:?}");
                let path = dir.join("plane_0.pgx");
                let pgx = fs::read(&path).unwrap();
                fs::remove_file(path).unwrap();
                let header = format!("PG ML + {} {} {}\n", p.precision, p.width, p.height);
                let raw = pgx.strip_prefix(header.as_bytes()).unwrap();
                let size = if p.precision == 8 { 1 } else { 2 };
                assert_eq!(raw.len(), p.samples.len() * size);
                let max = raw
                    .chunks_exact(size)
                    .zip(&p.samples)
                    .map(|(b, &v)| {
                        let peer = if size == 1 {
                            u16::from(b[0])
                        } else {
                            u16::from_be_bytes([b[0], b[1]])
                        };
                        peer.abs_diff(v)
                    })
                    .max()
                    .unwrap();
                assert!(
                    max <= if reversible { 0 } else { 2 },
                    "{profile:?} plane {index}, {} bits, max difference {max}",
                    p.precision
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn main_level_counts_odd_width_chroma_samples() {
    let im = image(&[10; 3], 2);
    let profile = Profile::Imf2K { reversible: true };
    let fps = 65_000_000 / ((65 + 33 + 33) * 64);
    assert!(profile.encode_imf_planar(&im, 1, 0, fps).is_ok());
    assert!(profile.encode_imf_planar(&im, 1, 0, fps + 1).is_err());
}
