#![cfg(feature = "encode")]
//! Compare native resolution previews across Cinema 4K's progression change
//! and across differently sampled IMF component grids.
use jpeg2k::{decode_planar, profile::Profile, ComponentPlane, DecodeOptions, PlanarImage};
use std::{fs, path::Path, process::Command};

fn compare(dir: &Path, data: &[u8], cinema: bool, tolerance: u16) {
    fs::write(dir.join("frame.j2k"), data).unwrap();
    for reduce in 0..=5 {
        let mut options = DecodeOptions::default();
        options.reduce = reduce;
        let decoded = decode_planar(data, options).unwrap();
        assert_eq!(decoded.components.len(), 3);
        for (index, plane) in decoded.components.iter().enumerate() {
            // Cinema requires joint inverse MCT. Select IMF planes separately
            // so the command-line decoder cannot apply sYCC conversion.
            if index == 0 || !cinema {
                let mut cmd = Command::new("opj_decompress");
                cmd.current_dir(dir).args([
                    "-i",
                    "frame.j2k",
                    "-o",
                    "out.pgx",
                    "-r",
                    &reduce.to_string(),
                ]);
                if !cinema {
                    cmd.args(["-c", &index.to_string()]);
                }
                let out = cmd.output().unwrap();
                assert!(out.status.success(), "{out:?}");
            }
            let id = if cinema { index } else { 0 };
            let path = dir.join(format!("out_{id}.pgx"));
            let bytes = fs::read(&path).unwrap();
            fs::remove_file(path).unwrap();
            let header = format!(
                "PG ML + {} {} {}\n",
                plane.precision, plane.width, plane.height
            );
            let raw = bytes.strip_prefix(header.as_bytes()).unwrap();
            assert_eq!(raw.len(), plane.samples.len() * 2);
            let error = raw
                .chunks_exact(2)
                .zip(&plane.samples)
                .map(|(b, &v)| u16::from_be_bytes([b[0], b[1]]).abs_diff(v))
                .max()
                .unwrap();
            assert!(
                error <= tolerance,
                "cinema={cinema} reduce={reduce} plane={index} error={error}"
            );
        }
    }
}

#[test]
fn openjpeg_reads_all_profile_resolutions() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("profile_resolution_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (width, height) = (513u32, 65);
    let pixels: Vec<_> = (0..width * height)
        .map(|i| {
            let x = i % width;
            let y = i / width;
            [(7 * x) as u16, (61 * y) as u16, ((x * y) % 4096) as u16]
        })
        .collect();
    let cinema = Profile::Cinema4K24.encode(&pixels, width, height).unwrap();
    compare(&dir, &cinema, true, 2);
    let limit = cinema.len() / 2;
    let reduced = Profile::Cinema4K24
        .encode_cinema(&pixels, width, height, limit)
        .unwrap();
    assert!(reduced.len() <= limit);
    compare(&dir, &reduced, true, 2);
    let components = (0..3)
        .map(|c| {
            let step = if c == 0 { 1 } else { 2 };
            ComponentPlane {
                width: width.div_ceil(step),
                height,
                precision: 12,
                signed: false,
                sampling: (step as u8, 1),
                samples: pixels
                    .chunks_exact(width as usize)
                    .flat_map(|row| row.iter().step_by(step as usize).map(|p| p[c]))
                    .collect(),
            }
        })
        .collect();
    let im = PlanarImage {
        width,
        height,
        origin: (0, 0),
        components,
    };
    for reversible in [true, false] {
        let bytes = Profile::Imf2K { reversible }
            .encode_imf_planar(&im, 4, 2, 24)
            .unwrap();
        compare(&dir, &bytes, false, if reversible { 0 } else { 2 });
    }
    fs::remove_dir_all(dir).unwrap();
}
