#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{
        decode_hierarchical_planes, decode_rgb, encode_hierarchical_lossless_ybr, Color,
    },
    transfer::*,
    Dataset, RgbImage,
};
use std::{fs, process::Command};

const MODES: [(Color, u32, u32); 8] = [
    (Color::Ycbcr444, 1, 1),
    (Color::Ycbcr422, 2, 1),
    (Color::Ycbcr420, 2, 2),
    (Color::Ycbcr440, 1, 2),
    (Color::Ycbcr411, 4, 1),
    (Color::Ycbcr441, 1, 4),
    (Color::Ycbcr410, 4, 2),
    (Color::Ycbcr24, 2, 4),
];

fn check_reference(frame: &[u8], planes: &[dicos::GrayImage<u16>], bits: u8, tolerance: u16) {
    let Some(path) = std::env::var_os("DICOS_JPEG_XT") else {
        return;
    };
    if !matches!(bits, 8 | 12) {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-xt-{}-{tolerance}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("rust.jpg"), frame).unwrap();
    let result = Command::new(path)
        .current_dir(&dir)
        .args(["-U", "-c", "rust.jpg", "out"])
        .output()
        .unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{bits} {result:?}"
    );
    let stride = if bits == 8 { 1 } else { 2 };
    for (i, p) in planes.iter().enumerate() {
        let raw = fs::read(dir.join(format!("out_{i}.raw"))).unwrap();
        assert_eq!(raw.len(), p.data().len() * stride);
        let delta = p
            .data()
            .iter()
            .zip(raw.chunks_exact(stride))
            .map(|(a, b)| {
                a.abs_diff(if bits == 8 {
                    b[0].into()
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                })
            })
            .max()
            .unwrap();
        assert!(delta <= tolerance, "{bits} plane {i} delta {delta}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jpeg_xt_native_planes() {
    let Some(jpeg) = std::env::var_os("DICOS_JPEG_XT") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("dicos-sampling-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(&jpeg)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{args:?} {output:?}"
        );
    };
    let (w, h) = (65u32, 37u32);
    let mut input = format!("P6\n{w} {h}\n255\n").into_bytes();
    input.extend((0..w * h * 3).map(|i| ((i * 17) ^ (i / 5)) as u8));
    fs::write(dir.join("src.ppm"), input).unwrap();
    for sub in ["2x1", "2x2", "1x2", "4x1"] {
        for mode in [
            "-h",
            "-a",
            "-h -v",
            "-a -v",
            "-p -h -q 85",
            "-p -a -q 85",
            "-p -h",
            "-p -a",
        ] {
            let factors = format!("1x1,{sub},{sub}");
            let mut args = vec!["-c", "-s", &factors, "-y", "2"];
            if !mode.starts_with("-p") {
                args.extend(["-q", "85"]);
            }
            args.extend(mode.split_whitespace());
            args.extend(["src.ppm", "x.jpg"]);
            run(&args);
            run(&["-U", "-c", "x.jpg", "out"]);
            let encoded = fs::read(dir.join("x.jpg")).unwrap();
            let planes = decode_hierarchical_planes(&encoded, w, h).unwrap();
            assert_eq!(planes.len(), 3);
            for (i, p) in planes.iter().enumerate() {
                let file = dir.join(format!("out_{i}.raw"));
                let raw = fs::read(&file).unwrap();
                fs::remove_file(file).unwrap();
                assert_eq!(p.data().len(), raw.len());
                let delta = p
                    .data()
                    .iter()
                    .zip(&raw)
                    .map(|(a, b)| a.abs_diff(u16::from(*b)))
                    .max()
                    .unwrap();
                assert!(delta <= 2, "{sub} {mode} plane {i} delta {delta}");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sampled_dct() {
    let (w, h) = (33, 19);
    for bits in [8, 12] {
        let scale = 1u16 << (bits - 8);
        let rgb = RgbImage::from_data(
            w,
            h,
            (0..w * h)
                .map(|k| {
                    [
                        (k % w * 5) as u16 * scale,
                        (k / w * 8) as u16 * scale,
                        120 * scale,
                    ]
                })
                .collect(),
        )
        .unwrap();
        for uid in [
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
            JPEG_EXTENDED_HIERARCHICAL,
            JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
            JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
            JPEG_FULL_PROGRESSION_HIERARCHICAL,
            JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
        ] {
            for (color, sx, sy) in MODES {
                let mut ds = Dataset::new();
                ds.set_legacy_jpeg_rgb_frames_with_color(
                    std::slice::from_ref(&rgb),
                    bits,
                    95,
                    uid,
                    color,
                )
                .unwrap();
                let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
                let decoded = decode_rgb(frame, w, h).unwrap();
                let mut bytes = Vec::new();
                dicos::write_fragmented(&mut bytes, &ds, 14).unwrap();
                let stored = dicos::parse(bytes.as_slice())
                    .unwrap()
                    .rgb_frame(0)
                    .unwrap();
                let diff = stored
                    .data()
                    .iter()
                    .flatten()
                    .zip(decoded.data().iter().flatten())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                // Standalone non-hierarchical JPEG uses the backend's color
                // conversion. The dataset rounds after applying its YBR matrix.
                assert!(diff <= 1, "{uid} {bits} {color:?} delta {diff}");
                for (a, b) in decoded
                    .data()
                    .iter()
                    .flatten()
                    .zip(rgb.data().iter().flatten())
                {
                    assert!(
                        a.abs_diff(*b) < 20 * scale,
                        "{uid} {bits} {color:?} {a} {b}"
                    );
                }
                if matches!(
                    uid,
                    JPEG_EXTENDED_HIERARCHICAL
                        | JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC
                        | JPEG_SPECTRAL_SELECTION_HIERARCHICAL
                        | JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC
                        | JPEG_FULL_PROGRESSION_HIERARCHICAL
                        | JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC
                ) {
                    assert_eq!(diff, 0);
                    let planes = decode_hierarchical_planes(frame, w, h).unwrap();
                    assert_eq!(planes.len(), 3);
                    for p in &planes[1..] {
                        assert_eq!((p.width(), p.height()), (w.div_ceil(sx), h.div_ceil(sy)));
                    }
                    check_reference(frame, &planes, bits, 3);
                }
            }
        }
    }
}

#[test]
fn native_lossless() {
    for bits in [2, 8, 12, 16] {
        let plane = |w, h| {
            dicos::GrayImage::from_data(
                w,
                h,
                (0..w * h)
                    .map(|i| ((i * 7919) % (1 << bits)) as u16)
                    .collect(),
            )
            .unwrap()
        };
        let y = plane(33, 19);
        for uid in [
            JPEG_LOSSLESS_HIERARCHICAL,
            JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
        ] {
            for (color, sx, sy) in MODES {
                let cb = plane(33u32.div_ceil(sx), 19u32.div_ceil(sy));
                let mut cr = cb.clone();
                cr.data_mut().reverse();
                let frame =
                    encode_hierarchical_lossless_ybr([&y, &cb, &cr], bits, color, uid).unwrap();
                let decoded = decode_hierarchical_planes(&frame, 33, 19).unwrap();
                assert_eq!(decoded.len(), 3);
                check_reference(&frame, &decoded, bits, 0);
                for (a, b) in decoded.iter().zip([&y, &cb, &cr]) {
                    assert!(a.data() == b.data(), "{uid} {bits} {color:?}");
                }
            }
        }
    }
}

#[test]
fn invalid_sampling() {
    let y = dicos::GrayImage::from_data(3, 3, vec![42; 9]).unwrap();
    let c = dicos::GrayImage::from_data(2, 2, vec![120; 4]).unwrap();
    let encode = |cb, bits, mode| {
        encode_hierarchical_lossless_ybr([&y, cb, &c], bits, mode, JPEG_LOSSLESS_HIERARCHICAL)
    };
    assert!(encode(&y, 8, Color::Ycbcr420).is_err());
    assert!(encode(&c, 6, Color::Ycbcr420).is_err());
    assert!(encode(&c, 8, Color::Rgb).is_err());
    let frame = encode(&c, 8, Color::Ycbcr420).unwrap();
    assert_eq!(&frame[..4], &[255, 216, 255, 222]);
    for factor in [0x00, 0x01, 0x10, 0x51, 0x15, 0x11] {
        let mut bad = frame.clone();
        bad[13] = factor;
        assert!(decode_hierarchical_planes(&bad, 3, 3).is_err());
    }
}
