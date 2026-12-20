#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{
        encode_rgb, extend_coefficients, extend_jpeg, read_coefficients, write_coefficients, Color,
        DctCrop, DctFill,
    },
    jpeg_markers::read_header,
    RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(tool: &str, args: &[&str], bytes: &[u8]) -> Vec<u8> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let r = child.wait_with_output().unwrap();
    assert!(r.status.success(), "{tool} {args:?}");
    r.stdout
}

#[test]
fn canvas() {
    let image = RgbImage::from_data(
        35,
        37,
        (0..35 * 37u16)
            .map(|x| [x % 256, x * 7 % 256, x * 13 % 256])
            .collect(),
    )
    .unwrap();
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    let external = interop.then(|| {
        let mut ppm = b"P6\n35 37\n255\n".to_vec();
        ppm.extend(image.data().iter().flatten().map(|&v| v as u8));
        run("cjpeg", &["-sample", "2x2", "-quality", "90"], &ppm)
    });
    for trim in [true, false] {
        for color in [Color::Ycbcr420, Color::Ycbcr444] {
            let bytes = encode_rgb(&image, 8, 90, color).unwrap();
            for (width, height, x, y) in [(147, 77, 51, 17), (57, 22, 16, 11), (19, 75, 10, 18)] {
                for (fill, suffix) in [
                    (DctFill::Zero, ""),
                    (DctFill::Flat, "f"),
                    (DctFill::Reflect, "r"),
                ] {
                    if width < 35 && fill != DctFill::Zero {
                        continue;
                    }
                    let mut header = read_header(&bytes).unwrap();
                    let mut planes = read_coefficients(&bytes).unwrap();
                    let canvas = DctCrop {
                        x,
                        y,
                        width,
                        height,
                    };
                    extend_coefficients(&mut header, &mut planes, canvas, fill, trim).unwrap();
                    let extended =
                        read_coefficients(&extend_jpeg(&bytes, canvas, fill, trim).unwrap())
                            .unwrap();
                    let partial = !trim && matches!(color, Color::Ycbcr420);
                    if !partial {
                        assert!(extended == planes);
                    }
                    assert_eq!(
                        planes,
                        read_coefficients(&write_coefficients(&header, &planes).unwrap()).unwrap()
                    );
                    if width == 147 {
                        let p = &planes[0];
                        assert_eq!(p.blocks[0], [0; 64]);
                        let row = &p.blocks[2 * p.width.div_ceil(8)..];
                        match fill {
                            DctFill::Zero => assert_eq!(row[5], [0; 64]),
                            DctFill::Flat => {
                                assert_eq!(row[5][0], row[6][0]);
                                assert_eq!(row[5][1..], [0; 63]);
                            }
                            DctFill::Reflect => {
                                assert_eq!(row[5][1], -row[6][1]);
                                assert_eq!(row[5][2], row[6][2]);
                            }
                        }
                    }
                    if interop {
                        let arg = format!("{width}{suffix}x{height}+{x}+{y}");
                        let args = if trim {
                            vec!["-trim", "-crop", &arg]
                        } else {
                            vec!["-crop", &arg]
                        };
                        let expected = read_coefficients(&run("jpegtran", &args, &bytes)).unwrap();
                        assert!(extended == expected, "Rust {color:?} {args:?}");
                        if partial {
                            let input = external.as_ref().unwrap();
                            let expected =
                                read_coefficients(&run("jpegtran", &args, input)).unwrap();
                            let actual = read_coefficients(
                                &extend_jpeg(input, canvas, fill, false).unwrap(),
                            )
                            .unwrap();
                            assert!(actual == expected, "cjpeg {args:?}");
                            if width == 147 && fill == DctFill::Zero {
                                // The last luma block of the source iMCU was outside the visible image.
                                let p = &actual[0];
                                let stride = p.width.div_ceil(8);
                                assert_ne!(p.blocks[2 * stride + 11], [0; 64]);
                                assert_ne!(p.blocks[7 * stride + 6], [0; 64]);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn padded_canvas_preserves_comments_and_rejects_invalid_input() {
    use dicos::jpeg_markers::{visit_markers, write_marker};
    let image = RgbImage::from_data(17, 19, vec![[1024u16, 200, 300]; 17 * 19]).unwrap();
    let bytes = encode_rgb(&image, 12, 90, Color::Ycbcr420).unwrap();
    let bytes = write_marker(&bytes, 0xfe, b"edge").unwrap();
    let canvas = DctCrop {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    };
    let output = extend_jpeg(&bytes, canvas, DctFill::Zero, false).unwrap();
    let header = read_header(&output).unwrap();
    assert_eq!(
        (header.width, header.height, header.precision),
        (32, 32, 12)
    );
    let mut comments = Vec::new();
    visit_markers(&output, |code, body| {
        if code == 0xfe {
            comments.push(body);
        }
    })
    .unwrap();
    assert_eq!(comments, [b"edge"]);
    for end in 0..bytes.len() {
        assert!(extend_jpeg(&bytes[..end], canvas, DctFill::Zero, false).is_err());
    }
    for invalid in [
        DctCrop { x: 16, ..canvas },
        DctCrop {
            height: 0,
            ..canvas
        },
        DctCrop {
            width: u16::MAX,
            height: u16::MAX,
            ..canvas
        },
    ] {
        assert!(extend_jpeg(&bytes, invalid, DctFill::Reflect, false).is_err());
    }
}
