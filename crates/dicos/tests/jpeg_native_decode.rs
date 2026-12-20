#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{decode_native_planes, Color, DctDecodeOptions, DctOptions},
    transfer::*,
};

#[test]
fn odd_sampled_planes_retain_chroma_grid() {
    for (bits, uid) in [(8, JPEG_BASELINE), (12, JPEG_FULL_PROGRESSION_ARITHMETIC)] {
        let mid = 1 << (bits - 1);
        let data = DctOptions::new(bits, 100)
            .encode_rgb(&Image::new(19, 13, [mid + 23; 3]), uid, Color::Ycbcr420)
            .unwrap();
        let p = decode_native_planes(&data).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Image::new(19, 13, mid + 23));
        for chroma in &p[1..] {
            assert_eq!(*chroma, Image::new(10, 7, mid));
        }
        assert!(decode_native_planes(&data[..data.len() / 2]).is_err());
    }
}

#[test]
fn spatial_ac_terms_match_independent_grayscale_decoder() {
    for (bits, uid) in [(8, JPEG_FULL_PROGRESSION), (12, JPEG_EXTENDED)] {
        let mask = (1 << bits) - 1;
        let pixels = (0..19 * 13u32)
            .map(|i| ((i * 37 + i / 19 * 109) & mask) as u16)
            .collect();
        let data = DctOptions::new(bits, 87)
            .encode_gray(&Image::from_data(19, 13, pixels).unwrap(), uid)
            .unwrap();
        let expected = DctDecodeOptions::default()
            .decode_gray(&data, 19, 13)
            .unwrap();
        let planes = decode_native_planes(&data).unwrap();
        assert_eq!(planes.len(), 1);
        assert_eq!((planes[0].width(), planes[0].height()), (19, 13));
        for (&a, &b) in planes[0].data().iter().zip(expected.data()) {
            assert!(a.abs_diff(b) <= 1, "{a} versus {b}");
        }
    }
}

#[test]
fn large_dequantized_dc_clips_before_narrowing() {
    use dicos::{
        jpeg_extended::{read_coefficients, write_coefficients},
        jpeg_markers::read_header,
    };
    let frame = DctOptions::new(12, 90)
        .encode_gray(&Image::new(8, 8, 2048), JPEG_EXTENDED)
        .unwrap();
    let header = read_header(&frame).unwrap();
    let mut planes = read_coefficients(&frame).unwrap();
    planes[0].quantization[0] = u16::MAX;
    for (dc, sample) in [(16000, 4095), (-16000, 0)] {
        planes[0].blocks[0][0] = dc;
        let bytes = write_coefficients(&header, &planes).unwrap();
        assert_eq!(
            decode_native_planes(&bytes).unwrap()[0],
            Image::new(8, 8, sample)
        );
    }
}
