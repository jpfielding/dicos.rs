#![cfg(feature = "jpeg-xl-encode")]

use dicos::{
    decode_jpeg_xl_gain_map, encode_jpeg_xl_rgb, img::Image, with_jpeg_xl_gain_map,
    JpegXlGainMapBundle, JpegXlGainMapFloats, JpegXlGainMapMetadata,
};

#[test]
fn libavif_forward_and_backward_linear_pixels() {
    // libavif v1.3.0 avifRGBImageApplyGainMap, BT.709 primaries, sRGB RGB8
    // input, linear RGB16 output. The 4x1 full-range YUV400 map was
    // [0,85,170,255]. Same dimensions, so no external scaler is involved.
    // Rows are 0..=3 stops, first forward then backward, metadata below.
    let reference = [
        [
            2961, 5257, 8352, 2961, 5257, 8352, 2961, 5257, 8352, 2961, 5257, 8352,
        ],
        [
            3039, 5084, 7841, 3178, 6016, 10515, 3630, 7103, 12468, 4509, 8371, 14371,
        ],
        [
            2651, 4474, 6930, 2905, 6272, 12456, 3793, 8720, 17458, 5815, 12051, 23114,
        ],
        [
            2306, 3930, 6118, 2651, 6539, 14739, 3962, 10680, 24366, 7459, 17255, 36992,
        ],
        [
            5124, 8371, 12748, 4509, 5084, 5252, 3039, 3013, 3022, 1481, 1709, 1832,
        ],
        [
            4509, 7402, 11301, 4137, 5304, 6267, 3178, 3762, 4380, 1999, 2629, 3209,
        ],
        [
            3962, 6539, 10012, 3793, 5532, 7460, 3323, 4669, 6260, 2651, 3930, 5394,
        ],
        [
            2961, 5257, 8352, 2961, 5257, 8352, 2961, 5257, 8352, 2961, 5257, 8352,
        ],
    ];
    let base = encode_jpeg_xl_rgb(&Image::new(4, 1, [60u8, 80, 100]), 8).unwrap();
    let map = encode_jpeg_xl_rgb(
        &Image::from_data(4, 1, vec![[0u8; 3], [85; 3], [170; 3], [255; 3]]).unwrap(),
        8,
    )
    .unwrap();
    for backward_direction in [false, true] {
        let metadata = JpegXlGainMapMetadata::from_floats(&JpegXlGainMapFloats {
            min: [-0.5; 3],
            max: [1., 1.5, 2.],
            gamma: [0.5, 1., 1.5],
            base_offset: [1. / 64.; 3],
            alternate_offset: [1. / 128.; 3],
            base_hdr_headroom: if backward_direction { 3. } else { 0. },
            alternate_hdr_headroom: if backward_direction { 0. } else { 3. },
            backward_direction,
            ..Default::default()
        })
        .unwrap()
        .to_metadata()
        .unwrap();
        let bytes = with_jpeg_xl_gain_map(
            &base,
            &JpegXlGainMapBundle {
                metadata: &metadata,
                color_encoding: &[],
                compressed_icc: &[],
                codestream: &map,
            },
        )
        .unwrap();
        for stops in 0..=3 {
            let got = decode_jpeg_xl_gain_map(&bytes, stops as f32).unwrap();
            let expected = reference[4 * usize::from(backward_direction) + stops];
            for (i, pixel) in got.data().iter().enumerate() {
                for c in 0..3 {
                    let delta = pixel[c] * 65535. - expected[3 * i + c] as f32;
                    assert!(delta.abs()<2.,"backward={backward_direction} stops={stops} pixel={i} channel={c} delta={delta}");
                }
            }
        }
    }
}
