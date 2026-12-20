#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{crop_coefficients, read_coefficients, Color, DctCrop, DctFill, DctOptions},
    jpeg_markers::read_header,
    transfer::JPEG_EXTENDED,
    RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn forced_crop_and_wipe() {
    for color in [Color::Ycbcr420, Color::Ycbcr444] {
        for bits in [8, 12] {
            let data = RgbImage::from_data(
                51,
                45,
                (0..2295u32)
                    .map(|i| [13, 17, 89].map(|c| ((i * c + i / 91) % (1 << bits)) as u16))
                    .collect(),
            )
            .unwrap();
            let bytes = DctOptions::new(bits, 89)
                .encode_rgb(&data, JPEG_EXTENDED, color)
                .unwrap();
            for (x, y, w, h) in [
                (0, 0, 35, 45),
                (16, 0, 35, 45),
                (16, 16, 16, 16),
                (5, 7, 18, 10),
            ] {
                for (op, mode) in [
                    ("-wipe", "f"),
                    ("-wipe", "r"),
                    ("-crop", "f"),
                    ("-crop", "h"),
                    ("-crop", "both"),
                ] {
                    let mut header = read_header(&bytes).unwrap();
                    let mut planes = read_coefficients(&bytes).unwrap();
                    let rect = DctCrop {
                        x,
                        y,
                        width: w,
                        height: h,
                    };
                    if op == "-crop" {
                        let r = rect
                            .with_forced_dimensions(&header, mode != "h", mode != "f")
                            .unwrap();
                        crop_coefficients(&mut header, &mut planes, r).unwrap();
                        if mode != "h" {
                            assert_eq!(header.width, w);
                        }
                        if mode != "f" {
                            assert_eq!(header.height, h);
                        }
                    } else {
                        let fill = if mode == "f" {
                            DctFill::Flat
                        } else {
                            DctFill::Reflect
                        };
                        fill.wipe(&header, &mut planes, rect).unwrap();
                    }
                    if std::env::var_os("DICOS_INTEROP").is_some() {
                        let arg = match mode {
                            "h" => format!("{w}x{h}f+{x}+{y}"),
                            "both" => format!("{w}fx{h}f+{x}+{y}"),
                            _ => format!("{w}{mode}x{h}+{x}+{y}"),
                        };
                        let mut child = Command::new("jpegtran")
                            .args([op, &arg])
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .spawn()
                            .unwrap();
                        child.stdin.take().unwrap().write_all(&bytes).unwrap();
                        let output = child.wait_with_output().unwrap();
                        assert!(output.status.success());
                        let expected = read_coefficients(&output.stdout).unwrap();
                        assert_eq!(planes.len(), expected.len());
                        for (a, b) in planes.iter().zip(expected) {
                            assert_eq!(a.blocks.len(), b.blocks.len());
                            assert_eq!((a.width, a.height), (b.width, b.height));
                            for (i, (u, v)) in a.blocks.iter().zip(b.blocks).enumerate() {
                                assert_eq!(*u, v, "{bits} {color:?} {op} {arg} {} {i}", a.id);
                            }
                        }
                    }
                }
            }
        }
    }
}
