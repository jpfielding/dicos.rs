#[cfg(feature = "color-jpeg")]
#[test]
fn baseline_clamps_and_preserves_settings() {
    let mut options = dicos::JpegBaselineOptions::new(90);
    options.restart_interval = 17;
    options.set_qualities(0, 100).unwrap();
    assert_eq!(options.quality, 1);
    assert_eq!(options.restart_interval, 17);
    assert_eq!(options.quant_tables.unwrap(), [[255; 64], [1; 64]]);
    let before = options;
    assert!(options.set_qualities(100, 101).is_err());
    assert_eq!(options, before);
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn independent_quantizers() {
    use dicos::{
        jpeg_extended::{read_coefficients, Color, DctOptions},
        transfer::JPEG_EXTENDED,
        RgbImage,
    };
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    for bits in [8, 12] {
        for (luma, chroma) in [(0, 100), (100, 1), (39, 91), (90, 52)] {
            for baseline in [true, false] {
                let mut options = DctOptions::new(bits, 80);
                options.set_qualities(luma, chroma, baseline).unwrap();
                let tables = options.quant_tables.unwrap();
                if baseline {
                    assert!(tables.iter().flatten().all(|&v| v <= 255));
                    #[cfg(feature = "color-jpeg")]
                    {
                        let mut b = dicos::JpegBaselineOptions::default();
                        b.set_qualities(luma, chroma).unwrap();
                        assert_eq!(b.quant_tables.unwrap().map(|t| t.map(u16::from)), tables);
                    }
                }
                let before = options.clone();
                assert!(options.set_qualities(101, 1, false).is_err());
                assert_eq!(options, before);
                let jpeg = options
                    .encode_rgb(
                        &RgbImage::new(8, 8, [100, 20, 120]),
                        JPEG_EXTENDED,
                        Color::Ycbcr444,
                    )
                    .unwrap();
                let quantizers = |stream: &[u8]| {
                    read_coefficients(stream)
                        .unwrap()
                        .into_iter()
                        .map(|p| p.quantization)
                        .collect::<Vec<_>>()
                };
                let actual = quantizers(&jpeg);
                assert_eq!(actual, [tables[0], tables[1], tables[1]]);
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let mut cmd = Command::new("cjpeg");
                    if baseline {
                        cmd.arg("-baseline");
                    }
                    let mut child = cmd
                        .args([
                            "-precision",
                            &bits.to_string(),
                            "-quality",
                            &format!("{luma},{chroma}"),
                            "-sample",
                            "1x1",
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut ppm = b"P6\n8 8\n255\n".to_vec();
                    ppm.extend([100, 20, 120].repeat(64));
                    child.stdin.take().unwrap().write_all(&ppm).unwrap();
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success());
                    assert_eq!(actual, quantizers(&out.stdout));
                }
            }
        }
    }
}
