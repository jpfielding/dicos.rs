#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    img::Image, JpegXlCodingTransform as Transform, JpegXlDecoder, JpegXlLossyModular as Mode,
    JpegXlPerceptual,
};

#[test]
fn vertical_first_changes_forced_xyb_modular_only() {
    let pixels = (0..47 * 31)
        .map(|i| {
            [
                (i * 17 % 256) as u16,
                (i / 47 * 7) as u16,
                (i * 31 % 256) as u16,
            ]
        })
        .collect();
    let image = Image::from_data(47, 31, pixels).unwrap();
    let encode = |mode, transform, vertical| {
        JpegXlPerceptual::new(75)
            .unwrap()
            .with_coding_transform(transform)
            .unwrap()
            .with_lossy_modular(mode)
            .with_modular_vertical_first(vertical)
            .encode(&image, 8)
            .unwrap()
    };
    for (mode, transform) in [
        (Mode::Off, Transform::Xyb),
        (Mode::Auto, Transform::Xyb),
        (Mode::Force, Transform::Rgb),
    ] {
        assert!(encode(mode, transform, false) == encode(mode, transform, true));
    }
    let streams = [false, true].map(|vertical| encode(Mode::Force, Transform::Xyb, vertical));
    assert!(streams[0] != streams[1]);
    let decoded = streams.map(|bytes| {
        let raw = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        assert_eq!(
            raw.frame_header(0).unwrap().encoding,
            jxl_oxide::frame::Encoding::Modular
        );
        let rgba = JpegXlDecoder::new_checked(&bytes)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        assert_eq!((rgba.width(), rgba.height()), (47, 31));
        assert!(rgba.data().iter().flatten().all(|v| v.is_finite()));
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let peer = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
            let peak = rgba
                .data()
                .iter()
                .flatten()
                .zip(peer.data().iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(peak < 0.001, "peak {peak}");
        }
        rgba
    });
    assert!(decoded[0] != decoded[1]);
}
