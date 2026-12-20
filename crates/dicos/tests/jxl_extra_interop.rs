#![cfg(feature = "jpeg-xl")]

use dicos::{encode_jpeg_xl_rgba, img::Image, JpegXlDecoder, JpegXlRegion};
use std::{
    io::Write,
    process::{Command, Stdio},
};

// PAM stores unassociated alpha last and 16-bit samples in big-endian order.
fn djxl_alpha(data: &[u8], bits: usize) -> Vec<u16> {
    let mut child = Command::new("djxl")
        .args(["-", "-", "--output_format=pam"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run djxl");
    child.stdin.take().unwrap().write_all(data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pixel_size = 4 * bits / 8;
    assert!(output.stdout.len() >= 17 * 13 * pixel_size);
    let (header, raster) = output
        .stdout
        .split_at(output.stdout.len() - 17 * 13 * pixel_size);
    let header = std::str::from_utf8(header).unwrap();
    for field in [
        "P7",
        "WIDTH 17",
        "HEIGHT 13",
        "DEPTH 4",
        "TUPLTYPE RGB_ALPHA",
        "ENDHDR",
        if bits == 8 {
            "MAXVAL 255"
        } else {
            "MAXVAL 65535"
        },
    ] {
        assert!(header.lines().any(|line| line == field), "{header}");
    }
    raster
        .chunks_exact(pixel_size)
        .map(|pixel| {
            if bits == 8 {
                u16::from(pixel[3])
            } else {
                u16::from_be_bytes([pixel[6], pixel[7]])
            }
        })
        .collect()
}

#[test]
#[ignore = "requires the reference djxl command with PAM output"]
fn integer_alpha_regions_match_libjxl() {
    let region = JpegXlRegion {
        x: 3,
        y: 2,
        width: 11,
        height: 9,
    };
    for bits in [8, 16] {
        let peak = (1u32 << bits) - 1;
        let pixels = (0..17 * 13)
            .map(|i| {
                let alpha = match i % 13 {
                    0 => 0,
                    1 => peak,
                    _ => (i * 1537 + 91) & peak,
                };
                [29u32, 61, 93, alpha]
            })
            .collect();
        let image = Image::from_data(17, 13, pixels).unwrap();
        let data = encode_jpeg_xl_rgba(&image, bits).unwrap();
        let mut decoder = JpegXlDecoder::new_checked(&data).unwrap();
        // djxl PAM preserves source precision. Scale its native alpha codes
        // with integer rounding for the other destination precision.
        let reference = djxl_alpha(&data, usize::from(bits));
        let mut alpha8 = [97u8; 9 * 14];
        let mut alpha16 = [919u16; 9 * 14];
        decoder
            .extra_channel8_region_into(0, 0, region, &mut alpha8, 14)
            .unwrap();
        decoder
            .extra_channel16_region_into(0, 0, region, &mut alpha16, 14)
            .unwrap();
        for y in 0..9 {
            for x in 0..11 {
                let i = (y + 2) * 17 + x + 3;
                let scale = |max: u32| ((u32::from(reference[i]) * max + peak / 2) / peak) as u16;
                assert_eq!(
                    u16::from(alpha8[y * 14 + x]),
                    scale(255),
                    "{bits}-bit source pixel {i}"
                );
                assert_eq!(
                    alpha16[y * 14 + x],
                    scale(65535),
                    "{bits}-bit source pixel {i}"
                );
            }
            assert_eq!(&alpha8[y * 14 + 11..(y + 1) * 14], &[97; 3]);
            assert_eq!(&alpha16[y * 14 + 11..(y + 1) * 14], &[919; 3]);
        }
    }
}
