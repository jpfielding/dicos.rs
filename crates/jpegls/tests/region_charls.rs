#![cfg(feature = "encode")]
//! Reference pixels from CharLS 2.4.5 jpegls_encoder followed by
//! JpegLsDecodeRect with JlsRect{2,1,3,2} and default output parameters.
//! CharLS encoded the same 7x5 samples at NEAR=2, feeding RGB in sample
//! order and grayscale in raster order. Rust encode_image takes planes.
use jpegls::{
    decode_region_into, decode_region_into_u8, encode_image, EncodeOptions, InterleaveMode, Region,
};

const ROI: Region = Region {
    x: 2,
    y: 1,
    width: 3,
    height: 2,
};

fn frame(bits: u8, channels: u8, layout: InterleaveMode) -> Vec<u8> {
    let samples: Vec<_> = (0..35 * u16::from(channels))
        .map(|i| (i * 173 + 19) % (1 << bits))
        .collect();
    let mut options = EncodeOptions::default();
    options.precision = Some(bits);
    options.interleave_mode = layout;
    options.near = 2;
    let mut data = Vec::new();
    encode_image(&samples, 7, 5, channels, &options, &mut data).unwrap();
    data
}

#[test]
fn charls_rgb8_rectangle() {
    let data = frame(8, 3, InterleaveMode::Sample);
    let mut output = [0; 18];
    decode_region_into_u8(&data, ROI, &mut output, 9, InterleaveMode::Sample).unwrap();
    assert_eq!(
        output,
        [42, 209, 116, 211, 123, 37, 129, 42, 210, 229, 136, 49, 142, 55, 220, 60, 229, 139]
    );
}

#[test]
fn charls_gray12_rectangle() {
    let data = frame(12, 1, InterleaveMode::Planar);
    let mut output = [0; 6];
    decode_region_into(&data, ROI, &mut output, 3, InterleaveMode::Planar).unwrap();
    assert_eq!(output, [1576, 1748, 1921, 2786, 2958, 3131]);
}
