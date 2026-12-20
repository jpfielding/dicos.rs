#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    encode_jpeg_xl_planar_with_metadata, with_jpeg_xl_parts, GrayImage, JpegXlBitDepth,
    JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlProgressiveDecoder,
};

#[test]
fn descriptors_available_before_frame_and_cleared_on_reset() {
    let depth = JpegXlBitDepth::IntegerSample {
        bits_per_sample: 12,
    };
    let mut extra = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: JpegXlBitDepth::IntegerSample {
            bits_per_sample: 10,
        },
        dim_shift: 1,
        ..Default::default()
    };
    extra.name.push_str("距離");
    let encoded = encode_jpeg_xl_planar_with_metadata(
        &[GrayImage::new(35, 33, 1234), GrayImage::new(18, 17, 678)],
        depth,
        &[extra],
    )
    .unwrap();
    let parts = with_jpeg_xl_parts(&encoded, 3).unwrap();
    let mut decoder = JpegXlProgressiveDecoder::with_extra_channels();
    for bytes in [&encoded, &parts] {
        assert!(decoder.extra_channel_info(0).is_none());
        let mut used = 0;
        for end in 1..=bytes.len() {
            used += decoder.feed(&bytes[used..end]).unwrap();
            if decoder.basic_info().is_some() {
                break;
            }
        }
        assert!(!decoder.frame_complete());
        let channel = decoder.extra_channel_info(0).unwrap();
        assert!(matches!(channel.ty, JpegXlExtraChannelType::Depth));
        assert_eq!(channel.name.as_str(), "距離");
        assert_eq!(channel.dim_shift, 1);
        assert_eq!(channel.bit_depth.bits_per_sample(), 10);
        assert!(decoder.extra_channel_info(1).is_none());
        decoder.feed(&bytes[used..]).unwrap();
        decoder.finish().unwrap();
        assert_eq!(decoder.extra_channel_info(0).unwrap().name.as_str(), "距離");
        decoder.reset();
        assert!(decoder.extra_channel_info(0).is_none());
    }
}
