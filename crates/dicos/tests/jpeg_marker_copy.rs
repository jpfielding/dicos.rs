#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{Color, DctOptions, DctTransformOptions, MarkerCopy},
    jpeg_markers::{read_icc_profile, visit_markers, write_icc_profile, write_marker},
    transfer::JPEG_EXTENDED,
    RgbImage,
};

#[test]
fn exclude_only_icc_chunks_preserving_other_app2_and_color_markers() {
    let profile = vec![42; 70_000];
    for (color, code, prefix) in [
        (Color::Rgb, 0xee, &b"Adobe"[..]),
        (Color::Ycbcr420, 0xe0, &b"JFIF\0"[..]),
    ] {
        let image = RgbImage::new(17, 13, [200, 100, 50]);
        let mut input = DctOptions::new(8, 90)
            .encode_rgb(&image, JPEG_EXTENDED, color)
            .unwrap();
        let mut signaled = false;
        visit_markers(&input, |id, body| {
            signaled |= id == code && body.starts_with(prefix)
        })
        .unwrap();
        if !signaled {
            assert_eq!(code, 0xe0);
            input = write_marker(&input, code, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0").unwrap();
        }
        input = write_marker(&input, 0xe2, b"MPF\0other").unwrap();
        input = write_marker(&input, 0xfe, b"comment").unwrap();
        input = write_icc_profile(&input, &profile).unwrap();
        for (markers, keep_icc) in [(MarkerCopy::AllExceptIcc, false), (MarkerCopy::Icc, true)] {
            let output = DctTransformOptions {
                markers,
                ..Default::default()
            }
            .apply(&input)
            .unwrap();
            let mut counts = [0; 4];
            visit_markers(&output, |id, body| {
                counts[0] += usize::from(id == code && body.starts_with(prefix));
                counts[1] += usize::from(id == 0xe2 && body == b"MPF\0other");
                counts[2] += usize::from(id == 0xfe && body == b"comment");
                counts[3] += usize::from(id == 0xe2 && body.starts_with(b"ICC_PROFILE\0"));
            })
            .unwrap();
            assert_eq!(counts, if keep_icc { [1, 0, 0, 2] } else { [1, 1, 1, 0] });
            assert_eq!(
                read_icc_profile(&output).unwrap().as_deref(),
                keep_icc.then_some(profile.as_slice())
            );
        }
    }
}
