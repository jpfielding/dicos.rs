use super::coefficient_writer::{factors, max_factors};
use super::{validate_planes, DctPlane};
use crate::{jpeg_markers::Header, CodecError};

/// Shift JPEG components with wraparound, like jpegtran's `-roll`.
///
/// Positive offsets move right and down. Both magnitudes must be smaller
/// than the corresponding image dimensions. Negative offsets wrap into
/// positive coordinates before rounding down to whole iMCUs.
/// Partial right columns skip horizontal movement but still move vertically.
/// Partial bottom rows skip vertical movement but still move horizontally.
/// Coefficients, quantizers and frame dimensions remain unchanged.
pub fn roll_coefficients(
    header: &Header,
    planes: &mut [DctPlane],
    x: i32,
    y: i32,
) -> Result<(), CodecError> {
    validate_planes(header, planes)?;
    if x.unsigned_abs() >= u32::from(header.width) || y.unsigned_abs() >= u32::from(header.height) {
        return Err(CodecError::InvalidData(
            "JPEG roll offset outside image".into(),
        ));
    }
    let (max_h, max_v) = max_factors(header);
    let axis = |length: u16, offset: i32, maximum: usize| {
        let unit = maximum * 8;
        let whole = usize::from(length) / unit;
        let shift = offset.rem_euclid(i32::from(length)) as usize / unit;
        (whole, shift)
    };
    let (columns, dx) = axis(header.width, x, max_h);
    let (rows, dy) = axis(header.height, y, max_v);
    for (plane, component) in planes.iter_mut().zip(&header.components) {
        let (h, v) = factors(header, component);
        let stride = plane.width.div_ceil(8);
        if dx != 0 {
            for row in plane.blocks.chunks_exact_mut(stride) {
                row[..columns * h].rotate_right(dx * h);
            }
        }
        if dy != 0 {
            plane.blocks[..rows * v * stride].rotate_right(dy * v * stride);
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "jpeg-extended"))]
mod tests {
    use super::*;
    use crate::{
        jpeg_extended::{read_coefficients, Color, DctOptions},
        jpeg_markers::read_header,
        transfer::JPEG_EXTENDED,
        RgbImage,
    };

    fn image(width: u32, height: u32) -> Vec<u8> {
        let pixels = (0..width * height)
            .map(|i| {
                [
                    (i * 17 % 256) as u16,
                    (i * 67 % 256) as u16,
                    (i * 83 % 256) as u16,
                ]
            })
            .collect();
        let image = RgbImage::from_data(width, height, pixels).unwrap();
        DctOptions::new(8, 91)
            .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap()
    }

    #[test]
    fn shifts_are_aligned_and_reversible() {
        let bytes = image(57, 43);
        let header = read_header(&bytes).unwrap();
        let original = read_coefficients(&bytes).unwrap();
        let mut planes = read_coefficients(&bytes).unwrap();
        for (x, y) in [(57, 0), (-57, 0), (0, 43), (i32::MIN, i32::MAX)] {
            assert!(roll_coefficients(&header, &mut planes, x, y).is_err());
        }
        for (x, y) in [(-9, 15), (48, -32)] {
            roll_coefficients(&header, &mut planes, x, y).unwrap();
            assert_eq!(planes, original);
        }
        roll_coefficients(&header, &mut planes, 17, -19).unwrap();
        assert_eq!(planes[1].blocks[0], original[1].blocks[6]);
        assert_eq!(planes[1].blocks[3], original[1].blocks[7]);
        assert_eq!(planes[1].blocks[8], original[1].blocks[10]);
        assert_eq!(planes[1].blocks[11], original[1].blocks[11]);
        roll_coefficients(&header, &mut planes, -16, 16).unwrap();
        assert_eq!(planes, original);
    }

    #[test]
    fn matches_jpegtran_roll() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        if std::env::var_os("DICOS_INTEROP").is_none() {
            return;
        }
        for (w, h) in [(57, 43), (48, 32), (7, 3)] {
            let bytes = image(w, h);
            let header = read_header(&bytes).unwrap();
            for (x, y) in [
                (1, -1),
                (16, 16),
                (-16, -16),
                (-19, 23),
                (-1, -1),
                (35, -17),
                (w as i32 - 1, h as i32 - 1),
            ] {
                if x.unsigned_abs() >= w || y.unsigned_abs() >= h {
                    continue;
                }
                let mut child = Command::new("jpegtran")
                    .args(["-roll", &format!("{x:+}{y:+}")])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&bytes).unwrap();
                let result = child.wait_with_output().unwrap();
                assert!(result.status.success());
                let mut planes = read_coefficients(&bytes).unwrap();
                roll_coefficients(&header, &mut planes, x, y).unwrap();
                assert_eq!(
                    planes,
                    read_coefficients(&result.stdout).unwrap(),
                    "{w}x{h} shift {x},{y}"
                );
            }
        }
    }
}
