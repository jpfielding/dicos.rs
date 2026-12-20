#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{
        read_coefficients, transform_jpeg, Color, DctCrop, DctEdge, DctOptions,
        DctTransform::{self, *},
        DctTransformOptions,
    },
    jpeg_markers::read_header,
    transfer::JPEG_EXTENDED,
    GrayImage, RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn jpegtran(bytes: &[u8], op: DctTransform, extra: &[&str]) -> Option<Vec<u8>> {
    let args: &[&str] = match op {
        Identity => &[],
        FlipHorizontal => &["-flip", "horizontal"],
        FlipVertical => &["-flip", "vertical"],
        Rotate90 => &["-rotate", "90"],
        Rotate180 => &["-rotate", "180"],
        Rotate270 => &["-rotate", "270"],
        Transpose => &["-transpose"],
        Transverse => &["-transverse"],
    };
    let mut child = Command::new("jpegtran")
        .args(args)
        .args(extra)
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    if !out.status.success() {
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("not perfect"),
            "{:?}",
            out.stderr
        );
        return None;
    }
    Some(out.stdout)
}

#[test]
fn transforms_preserve_quantized_blocks_and_partial_mcus() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    for bits in [8, 12] {
        let mut opts = DctOptions::new(bits, 90);
        opts.quant_tables = Some([
            std::array::from_fn(|i| i as u16 + 1),
            std::array::from_fn(|i| 71 - i as u16),
        ]);
        opts.restart_interval = 2;
        let max = (1u16 << bits) - 1;
        for (w, h) in [(35, 25), (32, 16)] {
            let samples = (0..w * h).map(|i| {
                [
                    (i * 113) as u16 & max,
                    (i * 327) as u16 & max,
                    (i * i * 13) as u16 & max,
                ]
            });
            let gray = GrayImage::from_data(w, h, samples.clone().map(|p| p[0]).collect()).unwrap();
            let rgb = RgbImage::from_data(w, h, samples.collect()).unwrap();
            for bytes in [
                opts.encode_gray(&gray, JPEG_EXTENDED).unwrap(),
                opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
                    .unwrap(),
                opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr422)
                    .unwrap(),
            ] {
                let original = read_coefficients(&bytes).unwrap();
                for op in [
                    Identity,
                    FlipHorizontal,
                    FlipVertical,
                    Rotate90,
                    Rotate180,
                    Rotate270,
                    Transpose,
                    Transverse,
                ] {
                    let case = format!("{bits} bits {w}x{h} {} planes {op:?}", original.len());
                    let transformed =
                        transform_jpeg(&bytes, op).unwrap_or_else(|e| panic!("{case}: {e}"));
                    let header = read_header(&transformed).unwrap();
                    let dims = if matches!(op, Rotate90 | Rotate270 | Transpose | Transverse) {
                        (h, w)
                    } else {
                        (w, h)
                    };
                    assert_eq!(
                        (u32::from(header.width), u32::from(header.height)),
                        dims,
                        "{case}"
                    );
                    assert_eq!(header.precision, bits);
                    let inverse = match op {
                        Rotate90 => Rotate270,
                        Rotate270 => Rotate90,
                        _ => op,
                    };
                    let restored = transform_jpeg(&transformed, inverse).unwrap();
                    assert!(
                        read_coefficients(&restored).unwrap() == original,
                        "{case} inverse"
                    );
                    if interop {
                        let reference = jpegtran(&bytes, op, &[]).unwrap();
                        assert!(
                            read_coefficients(&transformed).unwrap()
                                == read_coefficients(&reference).unwrap(),
                            "{case} differs from jpegtran"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn crop_and_edge_policies_match_jpegtran() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    let region = DctCrop {
        x: 11,
        y: 18,
        width: 18,
        height: 12,
    };
    for (w, h) in [(51, 41), (48, 32)] {
        let image = RgbImage::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| {
                    [
                        ((i * 37) & 255) as u16,
                        ((i * 3) & 255) as u16,
                        ((i * 79) & 255) as u16,
                    ]
                })
                .collect(),
        )
        .unwrap();
        let bytes = DctOptions::new(8, 93)
            .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr422)
            .unwrap();
        // Crops start at the preceding MCU boundary in transformed space.
        // 4:2:2 has 16x8 MCUs, exchanged for a quarter-turn.
        for (op, edge, crop, args, dims) in [
            (
                Identity,
                DctEdge::Preserve,
                Some(region),
                &["-crop", "18x12+11+18"][..],
                Some((29, 14)),
            ),
            (
                Rotate90,
                DctEdge::Preserve,
                Some(region),
                &["-crop", "18x12+11+18"][..],
                Some((21, 14)),
            ),
            (
                Rotate90,
                DctEdge::Trim,
                None,
                &["-trim"][..],
                Some((h / 8 * 8, w)),
            ),
            (
                Rotate270,
                DctEdge::Trim,
                None,
                &["-trim"][..],
                Some((h, w / 16 * 16)),
            ),
            (
                Rotate180,
                DctEdge::Trim,
                None,
                &["-trim"][..],
                Some((w / 16 * 16, h / 8 * 8)),
            ),
            (
                Rotate90,
                DctEdge::Perfect,
                None,
                &["-perfect"][..],
                (h % 8 == 0).then_some((h, w)),
            ),
            (
                Transpose,
                DctEdge::Perfect,
                None,
                &["-perfect"][..],
                Some((h, w)),
            ),
        ] {
            let case = format!("{w}x{h} {op:?} {args:?}");
            let opts = DctTransformOptions {
                transform: op,
                edge,
                crop,
                ..Default::default()
            };
            let result = opts.apply(&bytes);
            let actual = result.as_ref().ok().map(|data| {
                let header = read_header(data).unwrap();
                (u32::from(header.width), u32::from(header.height))
            });
            assert_eq!(actual, dims, "{case}");
            if interop {
                let expected = jpegtran(&bytes, op, args);
                assert_eq!(result.is_ok(), expected.is_some(), "{case}");
                if let Some(reference) = expected {
                    assert!(
                        read_coefficients(&result.unwrap()).unwrap()
                            == read_coefficients(&reference).unwrap(),
                        "{case} differs from jpegtran"
                    );
                }
            }
        }
    }
}
