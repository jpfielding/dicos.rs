#![cfg(all(feature = "jpeg-xl-encode", feature = "color-jpeg"))]

use dicos::{
    tag, with_jpeg_xl_codestream_box, with_jpeg_xl_parts, Dataset, JpegBaselineColor, PixelData,
    RgbImage, Value,
};

#[test]
fn recompressed_jpeg_survives_fragmentation_and_joining() {
    let pixels = (0..37 * 23u16)
        .map(|i| [i % 256, i * 17 % 256, i * 73 % 256])
        .collect();
    let image = RgbImage::from_data(37, 23, pixels).unwrap();
    for color in [JpegBaselineColor::Rgb, JpegBaselineColor::YbrFull422] {
        let mut ds = Dataset::new();
        ds.set_jpeg_baseline_rgb_frames_with_color(std::slice::from_ref(&image), 91, color)
            .unwrap();
        let jpeg = ds
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .to_vec();
        ds.recompress_jpeg_baseline().unwrap();
        let source = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        #[cfg(feature = "jpeg-xl-reference")]
        let expected = dicos::decode_jpeg_xl_rgba(source, 0).unwrap();
        let split = with_jpeg_xl_parts(source, 1).unwrap();
        let joined = with_jpeg_xl_codestream_box(&split).unwrap();
        for data in [split, joined] {
            #[cfg(feature = "jpeg-xl-reference")]
            assert_eq!(dicos::decode_jpeg_xl_rgba(&data, 0).unwrap(), expected);
            let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
                &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
            else {
                panic!("expected encapsulated JPEG XL");
            };
            frames[0] = data;
            assert_eq!(ds.reconstruct_jpeg_frame(0).unwrap(), jpeg);
        }
    }
}
