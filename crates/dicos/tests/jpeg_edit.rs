#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{
        insert_coefficients, read_coefficients, roll_coefficients, wipe_coefficients, Color,
        DctCrop, DctOptions, DctTransformOptions, InsertMode,
    },
    jpeg_markers::{read_header, visit_markers, write_marker},
    transfer::JPEG_EXTENDED,
    GrayImage, RgbImage,
};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn image(bits: u8, quality: u8, w: u32, h: u32, color: bool) -> Vec<u8> {
    let opts = DctOptions::new(bits, quality);
    let mask = (1u32 << bits) - 1;
    let pixels = (0..w * h).map(|i| [13, 71, 43].map(|v| ((v * i + i * i + 7) & mask) as u16));
    if color {
        let image = RgbImage::from_data(w, h, pixels.collect()).unwrap();
        opts.encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap()
    } else {
        let image = GrayImage::from_data(w, h, pixels.map(|p| p[0]).collect()).unwrap();
        opts.encode_gray(&image, JPEG_EXTENDED).unwrap()
    }
}

fn compare(input: &[u8], args: &[&str], ours: &[u8]) {
    let mut proc = Command::new("jpegtran")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    proc.stdin.take().unwrap().write_all(input).unwrap();
    let reference = proc.wait_with_output().unwrap();
    assert!(reference.status.success(), "{args:?}");
    let expected = read_coefficients(&reference.stdout).unwrap();
    let actual = read_coefficients(ours).unwrap();
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(a.quantization, b.quantization, "{args:?} plane {i}");
        assert_eq!(a.blocks.len(), b.blocks.len());
        for (j, (x, y)) in a.blocks.iter().zip(&b.blocks).enumerate() {
            assert_eq!(x, y, "{args:?} plane {i} block {j}");
        }
    }
}

#[test]
fn insertion_and_table_conversion() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    let dir = std::env::temp_dir().join(format!("dicos-insert-{}", std::process::id()));
    let file = dir.join("patch.jpg");
    if interop {
        fs::create_dir(&dir).unwrap();
    }
    for bits in [8, 12] {
        for color in [false, true] {
            let base = image(bits, 90, 64, 48, color);
            for quality in [90, 85] {
                let patch = image(bits, quality, 32, 32, color);
                let source = read_header(&patch).unwrap();
                let src = read_coefficients(&patch).unwrap();
                if interop {
                    fs::write(&file, &patch).unwrap();
                }
                for (origin, offset) in [((16, 16), "+16+16"), ((9, 10), "+9+10")] {
                    for mode in [InsertMode::Exact, InsertMode::Requantize] {
                        let out = DctTransformOptions::default()
                            .apply_with(&base, |header, planes| {
                                insert_coefficients(header, planes, &source, &src, origin, mode)
                            })
                            .unwrap();
                        let planes = read_coefficients(&out).unwrap();
                        if quality == 90 && origin == (16, 16) {
                            assert_eq!(planes[0].blocks[18], src[0].blocks[0]);
                        }
                        if interop {
                            let mut args = vec![];
                            if matches!(mode, InsertMode::Requantize) {
                                args.push("-trim");
                            }
                            args.extend(["-drop", offset, file.to_str().unwrap()]);
                            compare(&base, &args, &out);
                        }
                    }
                }
            }
        }
    }
    if interop {
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

#[test]
fn editing_preserves_comments_and_revalidates_planes() {
    let data = write_marker(&image(8, 85, 48, 32, true), 0xfe, b"image").unwrap();
    let opts = DctTransformOptions::default();
    let rolled = opts
        .apply_with(&data, |h, p| roll_coefficients(h, p, 16, 16))
        .unwrap();
    let wiped = opts
        .apply_with(&rolled, |h, p| {
            wipe_coefficients(
                h,
                p,
                DctCrop {
                    x: 17,
                    y: 2,
                    width: 3,
                    height: 6,
                },
            )
        })
        .unwrap();
    let mut found = false;
    visit_markers(&wiped, |code, body| {
        found |= code == 0xfe && body == b"image"
    })
    .unwrap();
    assert!(found);
    assert_eq!(read_coefficients(&wiped).unwrap()[0].blocks[2], [0; 64]);
    assert!(opts
        .apply_with(&data, |_, p| {
            p[0].blocks.clear();
            Ok(())
        })
        .is_err());
    if std::env::var_os("DICOS_INTEROP").is_some() {
        compare(&data, &["-roll", "+16+16"], &rolled);
        compare(&rolled, &["-wipe", "3x6+17+2"], &wiped);
    }
}
