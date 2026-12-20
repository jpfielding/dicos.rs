#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlPerceptual};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires djxl with float NPY output"]
fn djxl_decodes_gray_and_straight_alpha() {
    let pixels = (0..32 * 24)
        .map(|i| {
            let gray = (25 + i % 32 * 5 + i / 32 * 2) as f32 / 255.;
            let alpha = ((i * 1279) % 65536) as f32 / 65535.;
            [gray, alpha]
        })
        .collect();
    let image = Image::from_data(32, 24, pixels).unwrap();
    let encoder = JpegXlPerceptual::new(98)
        .unwrap()
        .with_alpha_distance(0.)
        .unwrap();
    for bits in [16, 32] {
        let bytes = encoder.encode_float(&image, bits).unwrap();
        let mut child = Command::new("djxl")
            .args(["-", "-", "--output_format=npy"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let data = output.stdout.strip_prefix(b"\x93NUMPY\x01\x00").unwrap();
        let len = u16::from_le_bytes([data[0], data[1]]) as usize;
        let (header, raster) = data[2..].split_at(len);
        let header = std::str::from_utf8(header).unwrap();
        assert!(
            header.contains("'<f4'") && header.contains("(1, 24, 32, 2)"),
            "{header}"
        );
        assert_eq!(raster.len(), image.data().len() * 8);
        for (pair, &[gray, alpha]) in raster.chunks_exact(8).zip(image.data()) {
            let luma = f32::from_le_bytes(pair[..4].try_into().unwrap());
            let opacity = f32::from_le_bytes(pair[4..].try_into().unwrap());
            assert!(
                (opacity - alpha).abs() < 0.5 / 65535.,
                "{bits}-bit alpha {opacity} vs {alpha}"
            );
            // The encoder may replace color behind fully transparent samples.
            if alpha != 0. {
                assert!(
                    (luma - gray).abs() < 4. / 255.,
                    "{bits}-bit gray {luma} vs {gray}"
                );
            }
        }
    }
}
