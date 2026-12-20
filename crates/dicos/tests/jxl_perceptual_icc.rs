#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlDecoder, JpegXlPerceptual};
use jxl_color::{icc::colour_encoding_to_icc, EnumColourEncoding, RenderingIntent};

fn profile(gray: bool) -> Vec<u8> {
    let intent = RenderingIntent::Relative;
    colour_encoding_to_icc(&if gray {
        EnumColourEncoding::gray_srgb(intent)
    } else {
        EnumColourEncoding::srgb(intent)
    })
}

fn check<const N: usize>(sample: [u16; N], rgba: [u16; 4]) {
    let icc = profile(N < 3);
    let integer = Image::new(31, 23, sample);
    let float = Image::new(31, 23, sample.map(|v| f32::from(v) / 255.));
    for quality in [95, 100] {
        let encoder = JpegXlPerceptual::new(quality)
            .unwrap()
            .with_icc_profile(&icc)
            .unwrap();
        let mut streams = vec![encoder.encode(&integer, 8).unwrap()];
        for bits in [16, 32] {
            streams.push(encoder.encode_float(&float, bits).unwrap());
        }
        for (index, bytes) in streams.into_iter().enumerate() {
            let parsed = jxl_oxide::JxlImage::builder()
                .read(bytes.as_slice())
                .unwrap();
            assert_eq!(
                parsed.image_header().metadata.grayscale(),
                N < 3,
                "quality {quality}, channels {N}, stream {index}"
            );
            let decoder = JpegXlDecoder::new(&bytes).unwrap();
            assert_eq!(decoder.original_icc(), Some(icc.as_slice()));
            assert_eq!(decoder.extra_channels().len(), usize::from(N % 2 == 0));
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(
                planes.len(),
                N,
                "quality {quality}, channels {N}, stream {index}"
            );
            for (plane, value) in planes.iter().zip(sample) {
                assert!(plane
                    .data()
                    .iter()
                    .all(|v| (*v * 255. - f32::from(value)).abs() < 5.));
            }
            let pixels = decoder.rgba_frame(0).unwrap_or_else(|e| {
                panic!("quality {quality}, channels {N}, stream {index}: {e:?}")
            });
            assert_eq!((pixels.width(), pixels.height()), (31, 23));
            for pixel in pixels.data() {
                for c in 0..4 {
                    let tolerance = if c == 3 { 0.6 } else { 5. };
                    assert!(
                        (pixel[c] * 255. - f32::from(rgba[c])).abs() < tolerance,
                        "quality {quality}, {sample:?} -> {pixel:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn rgb_profile_and_samples() {
    check([35, 120, 217], [35, 120, 217, 255]);
    check([35, 120, 217, 183], [35, 120, 217, 183]);
}

#[test]
fn gray_profile_and_samples() {
    check([107], [107, 107, 107, 255]);
    check([107, 183], [107, 107, 107, 183]);
}

#[test]
fn reject_bad_profiles_and_channel_mismatch() {
    let rgb = profile(false);
    let encoder = || JpegXlPerceptual::new(95).unwrap();
    assert!(encoder().with_icc_profile(&rgb[..100]).is_err());
    for i in [3, 16, 36] {
        let mut corrupt = rgb.clone();
        corrupt[i] ^= 1;
        assert!(encoder().with_icc_profile(&corrupt).is_err());
    }
    let tagged = encoder().with_icc_profile(&rgb).unwrap();
    assert!(tagged.encode(&Image::new(8, 8, [42]), 8).is_err());
    let tagged = encoder().with_icc_profile(&profile(true)).unwrap();
    assert!(tagged
        .encode_float(&Image::new(8, 8, [0.2; 3]), 16)
        .is_err());
}

#[test]
fn reject_conflicting_color_declarations() {
    let rgb = profile(false);
    let encoder = || JpegXlPerceptual::new(95).unwrap();
    let image = Image::new(8, 8, [0.25; 3]);
    let tagged = encoder().with_icc_profile(&rgb).unwrap();
    assert!(encoder()
        .with_coding_transform(dicos::JpegXlCodingTransform::Xyb)
        .unwrap()
        .with_icc_profile(&rgb)
        .and_then(|e| e.encode_float(&image, 16))
        .is_err());
    assert!(tagged.encode_linear_float(&image, 16).is_err());
    assert!(encoder()
        .with_hlg(1000.)
        .unwrap()
        .with_icc_profile(&rgb)
        .and_then(|e| e.encode_float(&image, 16))
        .is_err());
    assert!(tagged
        .with_pq(4000.)
        .and_then(|e| e.encode_float(&image, 16))
        .is_err());
}

#[test]
fn gray_icc_retains_metadata() {
    let icc = profile(true);
    let tiff = b"II*\0\x08\0\0\0\0\0\0\0\0\0";
    let xmp = b"<xmp/>";
    let encoder = || {
        JpegXlPerceptual::new(90)
            .unwrap()
            .with_icc_profile(&icc)
            .unwrap()
            .with_exif(tiff)
            .unwrap()
            .with_xmp(xmp)
            .unwrap()
    };
    let check = |encoder: JpegXlPerceptual| {
        let bytes = encoder.encode(&Image::new(17, 13, [841]), 10).unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.original_icc(), Some(icc.as_slice()));
        assert_eq!(decoder.xml(), Some(xmp.as_slice()));
        assert_eq!(decoder.exif().unwrap(), Some(tiff.as_slice()));
    };
    #[cfg(feature = "jpeg-xl-compression")]
    check(encoder().with_brotli_effort(4).unwrap());
    check(encoder());
}

#[test]
fn gray_alpha_region_matches_frame() {
    let pixels = (0..32 * 20)
        .map(|i| [20 + (i % 32) * 6, 90 + (i / 32) * 8])
        .collect();
    let image = Image::from_data(32, 20, pixels).unwrap();
    let bytes = JpegXlPerceptual::new(95)
        .unwrap()
        .with_icc_profile(&profile(true))
        .unwrap()
        .encode(&image, 8)
        .unwrap();
    let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
    let frame = decoder.rgba_frame(0).unwrap();
    let region = dicos::JpegXlRegion {
        x: 3,
        y: 5,
        width: 13,
        height: 9,
    };
    let planes = decoder.planar_region(0, region).unwrap();
    let rgba = decoder.rgba_region(0, region).unwrap();
    assert_eq!(planes.len(), 2);
    for y in 0..region.height {
        for x in 0..region.width as usize {
            let pixel = rgba.row(y)[x];
            let gray = planes[0].row(y)[x];
            assert_eq!(pixel, [gray, gray, gray, planes[1].row(y)[x]]);
            assert_eq!(pixel, frame.row(y + region.y)[x + region.x as usize]);
            let [g, a] = image.row(y + region.y)[x + region.x as usize];
            assert!((gray * 255. - f32::from(g)).abs() < 8.);
            assert!((pixel[3] * 255. - f32::from(a)).abs() < 0.6);
        }
    }
}
