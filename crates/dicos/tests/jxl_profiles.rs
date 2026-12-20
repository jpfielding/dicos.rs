#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    encode_jpeg_xl_planar_with_icc, encode_jpeg_xl_rgb, img::Image, JpegXlBitDepth,
    JpegXlFrameIndex, JpegXlProgressiveDecoder,
};

#[test]
fn profiles_survive_seeks_and_clear_on_reset() {
    let color = jxl_color::EnumColourEncoding::srgb(jxl_color::RenderingIntent::Relative);
    let profile = jxl_color::icc::colour_encoding_to_icc(&color);
    let planes = vec![Image::new(13, 5, 133); 3];
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let tagged = encode_jpeg_xl_planar_with_icc(&planes, depth, &[], &profile).unwrap();
    let simple = encode_jpeg_xl_rgb(&Image::new(13, 5, [133u16; 3]), 8).unwrap();
    let mut stream = JpegXlProgressiveDecoder::new();
    for (data, expected) in [(&tagged, Some(profile.as_slice())), (&simple, None)] {
        assert!(stream.basic_info().is_none());
        assert!(stream.original_icc().is_none());
        assert!(stream.rendered_icc().is_none());
        let mut index = JpegXlFrameIndex::new(data).unwrap();
        assert_eq!(index.original_icc(), expected);
        let output = index.rendered_icc().unwrap().into_owned();
        assert_eq!(&output[36..40], b"acsp");
        index.frame(0).unwrap();
        index.rgba_frame(0).unwrap();
        assert_eq!(index.original_icc(), expected);
        assert_eq!(&*index.rendered_icc().unwrap(), output);
        let mut start = 0;
        let mut early = false;
        for end in 1..=data.len() {
            start += stream.feed(&data[start..end]).unwrap();
            if !stream.frame_complete() && stream.rendered_icc().is_some() {
                assert_eq!(stream.original_icc(), expected);
                let info = stream.basic_info().unwrap();
                assert_eq!(info.encoded_dimensions, (13, 5));
                assert!(matches!(
                    info.bit_depth,
                    JpegXlBitDepth::IntegerSample { bits_per_sample: 8 }
                ));
                assert_eq!(info.alpha_associated, None);
                assert_eq!(info.extra_channel_count, 0);
                assert!(info.uses_original_profile);
                early = true;
            }
        }
        stream.finish().unwrap();
        assert!(early);
        assert_eq!(stream.original_icc(), expected);
        assert_eq!(&*stream.rendered_icc().unwrap(), output);
        stream.reset();
    }
}
