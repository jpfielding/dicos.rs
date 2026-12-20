#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlModularOptions, JpegXlRegion,
};

const CROP: JpegXlRegion = JpegXlRegion {
    x: 1,
    y: 1,
    width: 3,
    height: 2,
};

fn decoder() -> JpegXlDecoder {
    let bits = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        JpegXlExtraChannel {
            ty: Alpha {
                alpha_associated: false,
            },
            bit_depth: bits,
            ..Default::default()
        },
        JpegXlExtraChannel {
            ty: Depth,
            bit_depth: JpegXlBitDepth::FloatSample {
                bits_per_sample: 32,
                exp_bits: 8,
            },
            ..Default::default()
        },
    ];
    // After rotation the two cropped rows are [-.25, .5, 1.25] and [.125, .75, .25].
    let rows = [
        [0f32; 4],
        [0., 1.25, 0.25, 0.],
        [0., 0.5, 0.75, 0.],
        [0., -0.25, 0.125, 0.],
        [0.; 4],
    ];
    let planes = [
        GrayImage::new(4, 5, 99),
        GrayImage::from_data(4, 5, (1..=20).collect()).unwrap(),
        GrayImage::from_data(4, 5, rows.into_iter().flatten().map(f32::to_bits).collect()).unwrap(),
    ];
    let data = JpegXlModularOptions {
        orientation: 6,
        ..Default::default()
    }
    .encode(&planes, bits, &extras)
    .unwrap();
    JpegXlDecoder::new_checked(&data).unwrap()
}

#[test]
fn clips_rounds_and_preserves_padding_in_display_order() {
    let mut decoder = decoder();
    assert_eq!(decoder.dimensions(), (5, 4));
    let mut bytes = [33u8; 8];
    let mut words = [33u16; 8];
    decoder
        .extra_channel8_region_into(0, 1, CROP, &mut bytes, 5)
        .unwrap();
    decoder
        .extra_channel16_region_into(0, 1, CROP, &mut words, 5)
        .unwrap();
    assert_eq!(bytes, [0, 128, 255, 33, 33, 32, 191, 64]);
    assert_eq!(words, [0, 32768, 65535, 33, 33, 8192, 49151, 16384]);

    decoder
        .extra_channel8_region_into(0, 0, CROP, &mut bytes, 3)
        .unwrap();
    decoder
        .extra_channel16_region_into(0, 0, CROP, &mut words, 3)
        .unwrap();
    let alpha = [14u8, 10, 6, 15, 11, 7];
    assert_eq!(bytes[..6], alpha);
    assert_eq!(words[..6], alpha.map(|v| u16::from(v) * 257));
}

#[test]
fn invalid_integer_destinations_do_not_write() {
    let mut decoder = decoder();
    let outside = JpegXlRegion { x: 3, ..CROP };
    for (frame, channel, region, len, stride) in [
        (0, 2, CROP, 8, 5),
        (0, usize::MAX, CROP, 8, 5),
        (1, 0, CROP, 8, 5),
        (0, 1, outside, 8, 5),
        (0, 0, CROP, 7, 5),
        (0, 1, CROP, 8, 2),
        (0, 1, CROP, 8, usize::MAX),
    ] {
        let mut bytes = [33u8; 8];
        let mut words = [33u16; 8];
        assert!(decoder
            .extra_channel8_region_into(frame, channel, region, &mut bytes[..len], stride)
            .is_err());
        assert!(decoder
            .extra_channel16_region_into(frame, channel, region, &mut words[..len], stride)
            .is_err());
        assert_eq!(bytes, [33; 8]);
        assert_eq!(words, [33; 8]);
    }
}
