#![cfg(feature = "jpeg-xl")]
use dicos::{
    encode_jpeg_xl_planar_with_metadata, GrayImage, JpegXlBitDepth, JpegXlDecoder,
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlRegion,
};

#[test]
fn extra_channel_crop_respects_origin_stride_and_capacity() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        Depth,
        Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let planes = [1u32, 3, 7]
        .map(|k| GrayImage::from_data(7, 5, (0..35).map(|i| k * i + 1).collect()).unwrap());
    let data = encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
    let mut decoder = JpegXlDecoder::new_checked(&data).unwrap();
    let region = JpegXlRegion {
        x: 2,
        y: 2,
        width: 4,
        height: 3,
    };
    let mut output = [-1.; 16];
    for (channel, len, stride) in [(2, 16, 6), (0, 15, 6), (1, 16, 3), (0, 16, usize::MAX)] {
        assert!(decoder
            .extra_channel_region_into(0, channel, region, &mut output[..len], stride)
            .is_err());
        assert_eq!(output, [-1.; 16]);
    }
    for channel in 0..2 {
        decoder
            .extra_channel_region_into(0, channel, region, &mut output, 6)
            .unwrap();
        for (y, row) in output.chunks(6).enumerate() {
            let source = &planes[1 + channel].row(2 + y as u32)[2..6];
            for (&value, &sample) in row.iter().zip(source) {
                assert!((value - sample as f32 / 255.).abs() < 1e-6);
            }
            assert!(row[4..].iter().all(|&v| v == -1.));
        }
    }
}
