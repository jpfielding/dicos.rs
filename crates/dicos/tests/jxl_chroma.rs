#![cfg(feature = "jpeg-xl")]
use dicos::{
    encode_jpeg_xl_planar_with_metadata, encode_jpeg_xl_rgb, GrayImage, JpegXlBitDepth,
    JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType::Depth, RgbImage,
};

fn subsampled(w: u32, h: u32) -> Vec<u8> {
    // Reuse a Modular body with the exact grids required by the JPEG
    // selector triplet [1,0,0]: Cb full-sized, Y and Cr half-sized.
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = std::array::from_fn::<_, 2, _>(|_| JpegXlExtraChannel {
        ty: Depth,
        dim_shift: 1,
        bit_depth: depth,
        ..Default::default()
    });
    let (u, v) = (w.div_ceil(2), h.div_ceil(2));
    let planes = [
        GrayImage::from_data(w, h, (0..w * h).map(|i| i % 11).collect()).unwrap(),
        GrayImage::from_data(u, v, (0..u * v).map(|i| (i % 17) * 3).collect()).unwrap(),
        GrayImage::from_data(u, v, (0..u * v).map(|i| 21 - i % 17).collect()).unwrap(),
    ];
    let encoded = encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
    let body = &encoded[encoded.windows(4).position(|x| x == b"jxlc").unwrap() + 4..];
    let source = jxl_oxide::JxlImage::builder().read(body).unwrap();
    let mut bytes = encode_jpeg_xl_rgb(&RgbImage::new(w, h, [0; 3]), 8).unwrap();
    let rgb = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let start = rgb.frame_offset(0).unwrap();
    // Set do_ycbcr and insert the 6 selector bits. The RGB frame header
    // now occupies five bytes, as does the two-extra header.
    let header = u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap());
    assert_eq!(header & 127, 8);
    bytes.truncate(start);
    let patched = u64::from((header & 63) | 0xc0) | ((u64::from(header) & !127) << 6);
    bytes.extend(&patched.to_le_bytes()[..5]);
    bytes.extend(&body[source.frame_offset(0).unwrap() + 5..]);
    bytes
}

#[test]
fn jpeg_sampling_uses_chroma_grid_on_odd_and_even_canvases() {
    for (w, h) in [(8, 6), (7, 5), (259, 5), (5, 259)] {
        let bytes = subsampled(w, h);
        let parsed = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        let header = parsed.frame(0).unwrap().header();
        assert!(header.do_ycbcr);
        assert_eq!(header.jpeg_upsampling, [1, 0, 0]);
        #[cfg(feature = "jpeg-xl-reference")]
        let reference = dicos::decode_jpeg_xl_rgba(&bytes, 0).unwrap();
        let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        let image = decoder.rgba_frame(0).unwrap();
        assert_eq!((image.width(), image.height()), (w, h));
        for (i, pixel) in image.data().iter().enumerate() {
            // Bilinear interpolation at pixel centers, with edge replication
            // only at canvas boundaries (never at group boundaries).
            let weights = |coord: u32, size: u32| {
                let t = (coord as f32 * 0.5 - 0.25).clamp(0., (size.div_ceil(2) - 1) as f32);
                [
                    (t.floor() as u32, 1. - t.fract()),
                    (t.ceil() as u32, t.fract()),
                ]
            };
            let mut t = 0.;
            for (y, wy) in weights(i as u32 / w, h) {
                for (x, wx) in weights(i as u32 % w, w) {
                    t += wx * wy * ((y * w.div_ceil(2) + x) % 17) as f32;
                }
            }
            let cb = (i % 11) as f32;
            let y = 128. + 3. * t;
            let cr = 21. - t;
            let rgb = [
                y + 1.402 * cr,
                y - (0.299 * 1.402 * cr + 0.114 * 1.772 * cb) / 0.587,
                y + 1.772 * cb,
            ];
            for c in 0..3 {
                let check = |a: f32, b: f32| {
                    assert!(
                        (a - b).abs() < 1e-5,
                        "{w}x{h} pixel {i} channel {c}: {a} != {b}"
                    )
                };
                check(pixel[c], planes[c].data()[i]);
                #[cfg(feature = "jpeg-xl-reference")]
                check(reference.data()[i][c], rgb[c] / 255.);
                check(pixel[c], rgb[c] / 255.);
            }
            assert_eq!(pixel[3], 1.);
        }
    }
}
