#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual, JpegXlSpeed};

#[test]
fn thin_lines_are_encoded_as_splines() {
    let (w, h) = (144, 64);
    // Gaussian ridges on a gradient avoid the palette-image shortcut.
    let image = Image::from_data(
        w,
        h,
        (0..w * h)
            .map(|i| {
                let x = (i % w) as f32;
                let y = (i / w) as f32;
                let d = (y - 0.24 * x + 10.).rem_euclid(20.) - 10.;
                let v = (64. + x * 0.2 + 94. * (-0.5 * d * d).exp()).round() as u16;
                [v, v + 3, v + 7]
            })
            .collect(),
    )
    .unwrap();
    let encoder = JpegXlPerceptual::new(85)
        .unwrap()
        .with_speed(JpegXlSpeed::Slow)
        .with_progressive_passes(1)
        .unwrap()
        .with_splines(true);
    let data = encoder.encode(&image, 8).unwrap();
    let parsed = jxl_oxide::JxlImage::builder()
        .read(data.as_slice())
        .unwrap();
    assert!(parsed.frame_header(0).unwrap().flags.splines());
    let decoded = JpegXlDecoder::new_checked(&data)
        .unwrap()
        .rgba_frame(0)
        .unwrap();
    let check = |decoded: Image<[f32; 4]>| {
        assert_eq!((decoded.width(), decoded.height()), (w, h));
        let error = decoded
            .data()
            .iter()
            .zip(image.data())
            .map(|(got, expected)| (got[0] * 255. - f32::from(expected[0])).abs())
            .sum::<f32>()
            / (w * h) as f32;
        assert!(error < 5., "mean absolute red error {error}");
    };
    check(decoded);
    #[cfg(feature = "jpeg-xl-reference")]
    check(dicos::decode_jpeg_xl_rgba(&data, 0).unwrap());
}
