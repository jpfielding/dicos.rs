#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual, JpegXlSpeed};

#[test]
fn repeated_tiles_use_a_patch_dictionary_when_enabled() {
    let pixels = (0..64 * 64)
        .map(|i| {
            let x = i % 16;
            let y = (i / 64) % 16;
            let v = ((x * 177 + y * 731 + x * y * 101) % 256) as u16;
            [v, 255 - v, v / 2]
        })
        .collect();
    let image = Image::from_data(64, 64, pixels).unwrap();
    for (patches, epf) in [(false, false), (true, false), (true, true)] {
        let bytes = JpegXlPerceptual::new(90)
            .unwrap()
            .with_speed(JpegXlSpeed::MediumSlow)
            .with_progressive_passes(1)
            .unwrap()
            .with_patches(patches)
            .with_patch_epf(epf)
            .encode(&image, 8)
            .unwrap();
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let found = (0..parsed.num_loaded_frames())
            .any(|i| parsed.frame(i).unwrap().header().flags.patches());
        assert_eq!(found, patches, "epf={epf}");
        let frame = JpegXlDecoder::new(&bytes).unwrap().rgba_frame(0).unwrap();
        assert_eq!(frame.data().len(), image.data().len());
    }
}
