#![cfg(feature = "jpeg-xl")]

use dicos::{
    encode_jpeg_xl_planar_f32, GrayImage, JpegXlDecoder, JpegXlExtraChannelType::Depth,
    JpegXlRegion,
};
use half::f16;

const CROP: JpegXlRegion = JpegXlRegion {
    x: 2,
    y: 1,
    width: 4,
    height: 3,
};

fn stream() -> Vec<u8> {
    let planes = [-2., 0., 1., -1.].map(|offset| {
        let samples = (0..35).map(|i| offset + i as f32 / 11.).collect();
        GrayImage::from_data(7, 5, samples).unwrap()
    });
    encode_jpeg_xl_planar_f32(&planes, &[Depth]).unwrap()
}

#[test]
fn half_regions_round_extended_samples_and_preserve_padding() {
    let data = stream();
    let mut decoder = JpegXlDecoder::new_checked(&data).unwrap();
    let full = decoder.rgba_frame(0).unwrap();
    let planes = decoder.planar_frame(0).unwrap();
    let depth = &planes[3];
    let padding = f16::from_f32(-42.);
    for stride in [4, 6] {
        let len = CROP.destination_len(stride).unwrap();
        let mut rgba = vec![[padding; 4]; len];
        let mut extra = vec![padding; len];
        decoder
            .rgba_f16_region_into(0, CROP, &mut rgba, stride)
            .unwrap();
        decoder
            .extra_channel_f16_region_into(0, 0, CROP, &mut extra, stride)
            .unwrap();
        for i in 0..len {
            let x = i % stride;
            if x >= 4 {
                assert_eq!(rgba[i], [padding; 4]);
                assert_eq!(extra[i], padding);
                continue;
            }
            let y = CROP.y + (i / stride) as u32;
            let x = CROP.x as usize + x;
            assert_eq!(rgba[i], full.row(y)[x].map(f16::from_f32));
            assert_eq!(extra[i], f16::from_f32(depth.row(y)[x]));
        }
        assert!(rgba[0][0] < f16::ZERO && rgba[0][2] > f16::ONE);
        assert!(extra[0] < f16::ZERO && extra[len - 1] > f16::ONE);
    }
}

#[test]
fn invalid_half_outputs_are_untouched() {
    let data = stream();
    let mut decoder = JpegXlDecoder::new_checked(&data).unwrap();
    let mut rgba = [[f16::ONE; 4]; 16];
    let mut extra = [f16::ONE; 16];
    for (index, len, stride) in [(0, 15, 6), (0, 16, 3), (0, 16, usize::MAX), (1, 16, 6)] {
        assert!(decoder
            .rgba_f16_region_into(index, CROP, &mut rgba[..len], stride)
            .is_err());
        assert!(decoder
            .extra_channel_f16_region_into(index, 0, CROP, &mut extra[..len], stride)
            .is_err());
    }
    assert!(decoder
        .extra_channel_f16_region_into(0, 1, CROP, &mut extra, 6)
        .is_err());
    assert_eq!(rgba, [[f16::ONE; 4]; 16]);
    assert_eq!(extra, [f16::ONE; 16]);
}
