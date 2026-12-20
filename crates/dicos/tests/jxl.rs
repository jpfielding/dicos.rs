#![cfg(feature = "jpeg-xl")]
use dicos::{
    codec_registry::{codec_by_name, codec_for_transfer_syntax, sniff_codec},
    tag,
    transfer::{JPEG_XL, JPEG_XL_JPEG_RECOMPRESSION, JPEG_XL_LOSSLESS},
    Dataset, GrayImage, RgbImage, RgbImage32, Vr,
};

#[test]
fn registry() {
    let codec = codec_by_name("jxl").unwrap();
    assert_eq!(codec.transfer_syntax_uid(), JPEG_XL_LOSSLESS);
    let mut bytes = Vec::new();
    let img = GrayImage::new(3, 3, 65535);
    codec.encode(&img, &mut bytes).unwrap();
    assert_eq!(sniff_codec(&bytes).unwrap().transfer_syntax_uid(), JPEG_XL);
    assert_eq!(codec.decode(&bytes, 3, 3).unwrap(), img);
    assert!(codec.decode(&bytes, 2, 1).is_err());
    assert!(codec.decode(&bytes[..bytes.len() / 2], 3, 3).is_err());
    let jbr = codec_for_transfer_syntax(JPEG_XL_JPEG_RECOMPRESSION).unwrap();
    assert!(jbr.decode(&bytes, 3, 3).is_err());
    assert!(jbr.encode(&img, &mut Vec::new()).is_err());
}

#[test]
fn lossless_frames() {
    for (uid, bits) in [
        (JPEG_XL_LOSSLESS, 8),
        (JPEG_XL_LOSSLESS, 16),
        (JPEG_XL, 8),
        (JPEG_XL, 16),
        (JPEG_XL_LOSSLESS, 12),
    ] {
        let mut ds = Dataset::new();
        let (w, h) = (73, 39);
        let values = (0..w * h).map(|i| (i * 98765) as u16 >> (16 - bits));
        let gray = GrayImage::from_data(w, h, values.clone().collect()).unwrap();
        let rgb =
            RgbImage::from_data(w, h, values.clone().map(|v| [v, v / 2, v / 7]).collect()).unwrap();
        let signed = GrayImage::from_data(
            w,
            h,
            values
                .map(|v| (v as i32 - (1 << (bits - 1))) as i16)
                .collect(),
        )
        .unwrap();
        ds.set_gray_frames(std::slice::from_ref(&gray), bits, uid)
            .unwrap();
        assert_eq!(ds.gray_frame(0).unwrap(), gray);
        assert!(ds
            .set_gray_frames(&[GrayImage::new(1, 1, 4096)], 12, uid)
            .is_err());
        assert_eq!(ds.gray_frame(0).unwrap(), gray);
        ds.set_rgb_frames(&[rgb.clone(), RgbImage::new(w, h, [1, 2, 3])], bits, uid)
            .unwrap();
        let mut bytes = Vec::new();
        assert!(dicos::write_fragmented(&mut bytes, &ds, 64).is_err());
        assert!(bytes.is_empty());
        dicos::write(&mut bytes, &ds).unwrap();
        let mut parsed = dicos::parse(bytes.as_slice()).unwrap();
        assert_eq!(parsed.rgb_frame(0).unwrap(), rgb);
        assert_eq!(parsed.rgb_frame(1).unwrap(), RgbImage::new(w, h, [1, 2, 3]));
        parsed.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        assert!(parsed.rgb_frame(0).is_err());
        ds.set_signed_gray_frames(std::slice::from_ref(&signed), bits, uid)
            .unwrap();
        let mut raw = vec![];
        dicos::write_dataset(&mut raw, &ds, uid).unwrap();
        let mut got = dicos::parse_dataset(raw.as_slice(), uid).unwrap();
        assert!(got
            .gray_frame(0)
            .unwrap()
            .data()
            .iter()
            .map(|&v| v as i16)
            .eq(signed.data().iter().copied()));
        got.put_u16(tag::BITS_STORED, Vr::US, bits - 1);
        assert!(got.gray_frame(0).is_err());
    }
}

#[test]
fn precision_and_size_headers() {
    let mut ds = Dataset::new();
    for bits in 1..=16 {
        let width = match bits {
            1 => 8193,
            10 => 513,
            _ => 19,
        };
        let data = (0..width * 3)
            .map(|i| ((i * 1777) as u16) >> (16 - bits))
            .collect();
        let image = GrayImage::from_data(width, 3, data).unwrap();
        ds.set_gray_frames(std::slice::from_ref(&image), bits, JPEG_XL_LOSSLESS)
            .unwrap();
        let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        if bits <= 12 {
            assert!(bytes.starts_with(&[0xff, 0x0a]));
        } else {
            assert_eq!(&bytes[36..41], b"jxll\x0a");
        }
        let image_header = jxl_oxide::JxlImage::builder().read(bytes).unwrap();
        assert_eq!(
            image_header.image_header().metadata.modular_16bit_buffers,
            bits <= 12
        );
        assert_eq!(ds.gray_frame(0).unwrap(), image);
    }
    assert!(ds
        .set_rgb_frames(&[RgbImage::new(3, 3, [1; 3])], 7, JPEG_XL_LOSSLESS)
        .is_err());
}

#[test]
fn narrow_frames_and_group_boundaries() {
    let mut ds = Dataset::new();
    for (w, h) in [(1, 1), (1, 256), (257, 1), (1, 2049), (8193, 1), (259, 263)] {
        let pixels = (0..w * h)
            .map(|i| [(i * 17) as u16, (i * 139) as u16, 32768])
            .collect();
        let image = RgbImage::from_data(w, h, pixels).unwrap();
        ds.set_rgb_frames(std::slice::from_ref(&image), 16, JPEG_XL_LOSSLESS)
            .unwrap();
        assert!(ds.rgb_frame(0).unwrap() == image);
        let frame = GrayImage::new(w, h, 0u16);
        ds.set_gray_frames(std::slice::from_ref(&frame), 1, JPEG_XL_LOSSLESS)
            .unwrap();
        assert!(ds.gray_frame(0).unwrap() == frame);
    }
}

#[test]
fn wide_frames_preserve_extremes_and_reject_overflow() {
    let mut ds = Dataset::new();
    for bits in 17..=24 {
        let half = 1u32 << (bits - 1);
        let max = 2 * half - 1;
        let words = [0, 1, 65535, 65536, half - 1, half, max, 0];
        let gray = GrayImage::from_data(8, 1, words.to_vec()).unwrap();
        ds.set_jpeg_xl_gray32_frames(std::slice::from_ref(&gray), bits)
            .unwrap();
        assert!(ds
            .set_jpeg_xl_gray32_frames(&[GrayImage::new(1, 1, max + 1)], bits)
            .is_err());
        assert_eq!(ds.gray32_frame(0).unwrap(), gray);
        assert!(ds.gray_frame(0).is_err());
        assert_eq!(ds.bits_allocated(), Some(24));
        assert_eq!(ds.get_u16(tag::BITS_STORED), Some(bits));
        let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert_eq!(&data[36..41], b"jxll\x0a");
        assert_eq!(sniff_codec(data).unwrap().transfer_syntax_uid(), JPEG_XL);
        let signed = words.map(|v| v as i32 - half as i32);
        ds.set_signed_jpeg_xl_gray32_frames(
            &[GrayImage::from_data(1, 8, signed.to_vec()).unwrap()],
            bits,
        )
        .unwrap();
        assert!(ds
            .set_signed_jpeg_xl_gray32_frames(&[GrayImage::new(1, 1, half as i32)], bits)
            .is_err());
        let mut file = vec![];
        dicos::write(&mut file, &ds).unwrap();
        let parsed = dicos::parse(file.as_slice()).unwrap();
        assert_eq!(
            parsed.gray32_frame(0).unwrap().data(),
            signed.map(|v| v as u32)
        );
        let rgb = RgbImage32::from_data(2, 4, words.map(|v| [v, max - v, half]).to_vec()).unwrap();
        ds.set_jpeg_xl_rgb32_frames(std::slice::from_ref(&rgb), bits)
            .unwrap();
        assert!(ds
            .set_jpeg_xl_rgb32_frames(&[RgbImage32::new(1, 1, [max + 1; 3])], bits)
            .is_err());
        assert_eq!(ds.rgb32_frame(0).unwrap(), rgb);
        assert!(ds.rgb_frame(0).is_err());
    }
    assert!(ds
        .set_jpeg_xl_rgb32_frames(&[RgbImage32::new(2, 2, [0; 3])], 25)
        .is_err());
    assert!(ds
        .set_jpeg_xl_gray32_frames(&[GrayImage::new(2, 2, 0)], 16)
        .is_err());
}

#[test]
fn extreme_chroma_and_long_runs() {
    let mut ds = Dataset::new();
    let max = 0xff_ffff;
    // Adjacent opposite chroma extremes require the largest residual token.
    let mut frame = RgbImage32::new(257, 256, [max; 3]);
    for (x, p) in [[max, 0, 0], [0, 0, max], [max, 0, max], [0, max, 0]]
        .into_iter()
        .enumerate()
    {
        frame.set_pixel(x as u32, 0, p);
    }
    ds.set_jpeg_xl_rgb32_frames(std::slice::from_ref(&frame), 24)
        .unwrap();
    assert!(ds.rgb32_frame(0).unwrap() == frame);
    assert!(
        ds.pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap()
            .len()
            < 1024
    );
}

#[test]
fn bounded_gray_covers_every_16_bit_word() {
    let unsigned = GrayImage::from_data(256, 256, (0..=u16::MAX).collect()).unwrap();
    let signed = GrayImage::from_data(256, 256, (i16::MIN..=i16::MAX).collect()).unwrap();
    for error in [1, 3, 19, 32767] {
        let mut ds = Dataset::new();
        ds.set_jpeg_xl_lossy_gray_frames(std::slice::from_ref(&unsigned), 16, error)
            .unwrap();
        let gray = ds.gray_frame(0).unwrap();
        assert_ne!(gray.data()[1], 1);
        assert!(gray
            .data()
            .iter()
            .zip(unsigned.data())
            .all(|(&a, &b)| u32::from(a.abs_diff(b)) <= error));

        ds.set_signed_jpeg_xl_lossy_gray_frames(std::slice::from_ref(&signed), 16, error)
            .unwrap();
        for (&word, &original) in ds.gray_frame(0).unwrap().data().iter().zip(signed.data()) {
            let decoded = word as i16;
            assert_eq!(decoded < 0, original < 0);
            assert!(u32::from(decoded.abs_diff(original)) <= error);
        }
        assert_eq!(
            ds.get_strs(tag::LOSSY_IMAGE_COMPRESSION_METHOD).unwrap(),
            ["ISO_18181_1", "ISO_18181_1"]
        );
    }
}

#[test]
fn bounded_wide_samples_and_compression_history() {
    let mut ds = Dataset::new();
    for bits in 17..=24 {
        let half = 1i32 << (bits - 1);
        let values = [-half, -half + 1, -1, 0, 1, half - 1];
        let image = GrayImage::from_data(6, 1, values.to_vec()).unwrap();
        ds.set_signed_jpeg_xl_lossy_gray_frames(&[image], bits, 2)
            .unwrap();
        for (&word, original) in ds.gray32_frame(0).unwrap().data().iter().zip(values) {
            let decoded = word as i32;
            assert_eq!(decoded < 0, original < 0);
            assert!(decoded.abs_diff(original) <= 2);
        }
    }

    let mut ds = Dataset::new();
    let frames = [
        RgbImage32::new(259, 3, [0, 1, 0xff_ffff]),
        RgbImage32::from_data(
            259,
            3,
            (0..777)
                .map(|v| [v * 21347, 0xff_ffff - v, v % 31])
                .collect(),
        )
        .unwrap(),
    ];
    ds.set_jpeg_xl_lossy_rgb_frames(&frames, 24, 9).unwrap();
    let size: usize = ds
        .pixel_data()
        .unwrap()
        .encapsulated_frames()
        .unwrap()
        .iter()
        .map(Vec::len)
        .sum();
    let mut bytes = Vec::new();
    dicos::write(&mut bytes, &ds).unwrap();
    let parsed = dicos::parse(bytes.as_slice()).unwrap();
    assert_eq!(parsed.transfer_syntax().uid(), JPEG_XL);
    assert_eq!(parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
    assert_eq!(
        parsed.get_string(tag::LOSSY_IMAGE_COMPRESSION_METHOD),
        Some("ISO_18181_1")
    );
    let ratio = parsed
        .get_string(tag::LOSSY_IMAGE_COMPRESSION_RATIO)
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((ratio * size as f64 / (2. * 777. * 9.) - 1.).abs() < 1e-9);
    for (index, frame) in frames.iter().enumerate() {
        let image = parsed.rgb32_frame(index).unwrap();
        assert!(image
            .data()
            .iter()
            .flatten()
            .zip(frame.data().iter().flatten())
            .all(|(&a, &b)| a.abs_diff(b) <= 9));
    }
}

#[test]
fn bounded_invalid_input_preserves_dataset() {
    let mut ds = Dataset::new();
    let frames = [GrayImage::new(1, 1, 3u16)];
    ds.set_jpeg_xl_lossy_gray_frames(&frames, 2, 1).unwrap();
    let mut before = Vec::new();
    dicos::write(&mut before, &ds).unwrap();
    for (bits, error) in [
        (0, 1),
        (1, 1),
        (8, 0),
        (8, 128),
        (16, u32::MAX),
        (17, 1),
        (u16::MAX, 1),
    ] {
        assert!(ds
            .set_jpeg_xl_lossy_gray_frames(&frames, bits, error)
            .is_err());
    }
    assert!(ds
        .set_signed_jpeg_xl_lossy_gray_frames(&frames, 2, 1)
        .is_err());
    assert!(ds
        .set_jpeg_xl_lossy_rgb_frames(&[RgbImage::new(1, 1, [0, 256, 0])], 8, 1)
        .is_err());
    assert!(ds
        .set_jpeg_xl_lossy_gray_frames(&[GrayImage::new(1, 1, 0), GrayImage::new(2, 1, 0)], 8, 1)
        .is_err());
    let mut after = Vec::new();
    dicos::write(&mut after, &ds).unwrap();
    assert_eq!(before, after);
}

#[test]
fn standalone_alpha() {
    use dicos::{encode_jpeg_xl_gray_alpha, encode_jpeg_xl_rgba, img::Image, JpegXlDecoder};
    for bits in [1, 8, 9, 16, 17, 24] {
        let max = (1u32 << bits) - 1;
        let pixels = (0..271 * 263u32)
            .map(|i| {
                [
                    i & max,
                    (i * 183) & max,
                    max - (i & max),
                    if i % 3 == 0 {
                        0
                    } else {
                        max - ((i * 137) & max)
                    },
                ]
            })
            .collect();
        let rgba = Image::from_data(271, 263, pixels).unwrap();
        let gray =
            Image::from_data(271, 263, rgba.data().iter().map(|p| [p[1], p[3]]).collect()).unwrap();
        for (is_gray, data) in [
            (false, encode_jpeg_xl_rgba(&rgba, bits).unwrap()),
            (true, encode_jpeg_xl_gray_alpha(&gray, bits).unwrap()),
        ] {
            let decoder = JpegXlDecoder::new(&data).unwrap();
            assert_eq!(decoder.alpha_associated(), Some(false));
            assert_eq!(decoder.dimensions(), (271, 263));
            assert!(decoder.rgba_frame(usize::MAX).is_err());
            let frame = decoder.rgba_frame(0).unwrap();
            for (&pixel, &[r, g, b, a]) in frame.data().iter().zip(rgba.data()) {
                let expected = if is_gray { [g, g, g, a] } else { [r, g, b, a] };
                assert_eq!(
                    pixel.map(|v| (f64::from(v) * f64::from(max)).round() as u32),
                    expected
                );
            }
        }
    }
}

#[test]
fn standalone_gray_and_alpha_bounds() {
    use dicos::{encode_jpeg_xl_gray_alpha, encode_jpeg_xl_rgba, img::Image, JpegXlDecoder};
    let rgba = Image::new(1, 1, [128u8, 64, 1, 0]);
    for bits in [0, 7, 25] {
        assert!(encode_jpeg_xl_rgba(&rgba, bits).is_err());
    }
    assert!(encode_jpeg_xl_gray_alpha(&Image::new(1, 1, [0u16, 1024]), 10).is_err());
    assert!(encode_jpeg_xl_gray_alpha(&Image::new(0, 1, [0u16; 2]), 8).is_err());
    let bytes = encode_jpeg_xl_rgba(&rgba, 8).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert_eq!(
        decoder.rgba_frame(0).unwrap().pixel(0, 0),
        [128. / 255., 64. / 255., 1. / 255., 0.]
    );
    assert_eq!(&decoder.rendered_icc()[16..20], b"RGB ");
    for len in 0..bytes.len() {
        assert!(
            JpegXlDecoder::new(&bytes[..len])
                .and_then(|d| d.rgba_frame(0))
                .is_err(),
            "length {len}"
        );
    }

    let codec = codec_for_transfer_syntax(JPEG_XL_LOSSLESS).unwrap();
    let gray_alpha = encode_jpeg_xl_gray_alpha(&Image::new(1, 1, [255u8, 0]), 8).unwrap();
    assert!(codec.decode(&gray_alpha, 1, 1).is_err());
    let mut data = Vec::new();
    codec
        .encode(&GrayImage::new(1, 1, 65535), &mut data)
        .unwrap();
    let still = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(still.alpha_associated(), None);
    assert_eq!(still.rgba_frame(0).unwrap().pixel(0, 0), [1.; 4]);
}

#[test]
fn frame_names_and_timecodes() {
    use dicos::{JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlFrameInfo};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let planes = [GrayImage::new(5, 3, 42u32)];
    let longest = "界".repeat(357);
    let frames = [
        (
            &planes[..],
            JpegXlFrameInfo {
                name: "前",
                duration_ticks: 1,
                timecode: 0x01020304,
            },
        ),
        (&planes[..], JpegXlFrameInfo::from(2)),
        (
            &planes[..],
            JpegXlFrameInfo {
                name: &longest,
                duration_ticks: 300,
                timecode: 0x01020307,
            },
        ),
    ];
    let bytes = timing.encode_planar_frames(&frames, depth, &[]).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert_eq!(decoder.animation(), Some(timing));
    for (i, &(_, info)) in frames.iter().enumerate() {
        assert_eq!(decoder.frame_info(i), Some(info));
        assert_eq!(decoder.duration_ticks(i), Some(info.duration_ticks));
        assert_eq!(decoder.planar_frame(i).unwrap()[0].data().len(), 15);
    }
    assert!(decoder.frame_info(frames.len()).is_none());
    let mut final_zero = frames;
    final_zero[2].1.duration_ticks = 0;
    let data = timing
        .encode_planar_frames(&final_zero, depth, &[])
        .unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.frame_count(), 3);
    assert_eq!(decoder.frame_info(2), Some(final_zero[2].1));
    assert_eq!(decoder.duration_ticks(2), Some(0));
    assert!(decoder.planar_frame(2).is_ok());
    let mut bad = frames;
    for timecode in [1, frames[0].1.timecode] {
        bad[2].1.timecode = timecode;
        assert!(timing.encode_planar_frames(&bad, depth, &[]).is_err());
    }
    let too_long = format!("{longest}x");
    bad[2].1 = JpegXlFrameInfo {
        name: &too_long,
        ..frames[2].1
    };
    assert!(timing.encode_planar_frames(&bad, depth, &[]).is_err());
    let still = dicos::encode_jpeg_xl_gray(&planes[0], 8).unwrap();
    let decoder = JpegXlDecoder::new(&still).unwrap();
    assert_eq!(decoder.frame_info(0), Some(JpegXlFrameInfo::default()));
    assert_eq!(decoder.duration_ticks(0), None);
}

#[test]
fn animation_timing_and_pixels() {
    use dicos::{img::Image, JpegXlAnimation, JpegXlDecoder};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 30000,
        ticks_per_second_denominator: 1001,
        loop_count: 7,
    };
    for bits in [1, 8, 12, 13, 16, 24] {
        let max = (1u32 << bits) - 1;
        let first = Image::from_data(
            259,
            7,
            (0..259 * 7)
                .map(|i| [i & max, (i * 1751) & max, max, 0])
                .collect(),
        )
        .unwrap();
        let second = Image::new(259, 7, [max, 0, max / 3, max]);
        let frames = [(&first, 1), (&second, 2), (&first, 256)];
        let data = timing.encode_rgba(&frames, bits).unwrap();
        assert_eq!(&data[36..41], b"jxll\x0a");
        assert_eq!(
            u32::from_be_bytes(data[41..45].try_into().unwrap()) as usize,
            data.len() - 41
        );
        let decoder = JpegXlDecoder::new(&data).unwrap();
        assert_eq!(decoder.animation(), Some(timing));
        assert_eq!(decoder.frame_count(), frames.len());
        assert_eq!(decoder.alpha_associated(), Some(false));
        for i in [2, 0, 1, 0] {
            let (source, ticks) = frames[i];
            assert_eq!(decoder.duration_ticks(i), Some(ticks));
            let decoded = decoder.rgba_frame(i).unwrap();
            for (pixel, original) in decoded.data().iter().zip(source.data()) {
                assert_eq!(
                    pixel.map(|v| (f64::from(v) * f64::from(max)).round() as u32),
                    *original
                );
            }
        }
    }
}

#[test]
fn animation_layouts_and_bounds() {
    use dicos::{img::Image, JpegXlAnimation, JpegXlDecoder};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 1 << 30,
        ticks_per_second_denominator: 1024,
        loop_count: u32::MAX,
    };
    let gray = GrayImage::new(1, 1, 255u8);
    let ga = Image::new(1, 1, [255u8, 0]);
    let rgb = RgbImage::new(1, 1, [255, 0, 255]);
    let gray_bytes = timing
        .encode_gray(&[(&gray, 1), (&gray, u32::MAX)], 8)
        .unwrap();
    let codec = codec_by_name("jxl").unwrap();
    assert!(codec.decode(&gray_bytes, 1, 1).is_err());
    for (bytes, expected) in [
        (gray_bytes, [1.; 4]),
        (
            timing
                .encode_gray_alpha(&[(&ga, 1), (&ga, u32::MAX)], 8)
                .unwrap(),
            [1., 1., 1., 0.],
        ),
        (
            timing
                .encode_rgb(&[(&rgb, 1), (&rgb, u32::MAX)], 8)
                .unwrap(),
            [1., 0., 1., 1.],
        ),
    ] {
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.animation(), Some(timing));
        assert_eq!(decoder.duration_ticks(1), Some(u32::MAX));
        assert_eq!(decoder.rgba_frame(1).unwrap().data(), [expected]);
    }
    let infinite = JpegXlAnimation {
        ticks_per_second_numerator: 1,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let one = [(&gray, 1)];
    let data = infinite.encode_gray(&one, 8).unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    assert_eq!(decoder.frame_count(), 1);
    assert_eq!(decoder.animation(), Some(infinite));
    assert!(codec.decode(&data, 1, 1).is_err());
    for (n, d) in [(0, 1), (1, 0), (1, 1025), ((1 << 30) + 1, 1)] {
        let bad = JpegXlAnimation {
            ticks_per_second_numerator: n,
            ticks_per_second_denominator: d,
            ..timing
        };
        assert!(bad.encode_gray(&one, 8).is_err());
    }
    assert!(timing.encode_gray::<u8>(&[], 8).is_err());
    for bits in [0, 7, 25] {
        assert!(timing.encode_gray(&one, bits).is_err());
    }
    assert!(timing.encode_gray(&[(&gray, 0), (&gray, 1)], 8).is_err());
    assert!(timing
        .encode_gray(&[(&gray, 1), (&GrayImage::new(2, 1, 0), 1)], 8)
        .is_err());
    assert!(timing
        .encode_rgb(&[(&rgb, 1), (&RgbImage::new(1, 1, [0, 256, 0]), 1)], 8)
        .is_err());
}

#[test]
#[ignore = "requires libjxl spot and cmyk_layers conformance images"]
fn standalone_extra_channels() {
    use dicos::{JpegXlDecoder, JpegXlExtraChannelType as Channel};
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap()).join("jxl");
    for (name, w, h, channels, tolerance) in [
        ("spot", 600, 400, 6, 3.815e-6),
        ("cmyk_layers", 512, 512, 5, 0.000976562),
    ] {
        let bytes = std::fs::read(root.join(format!("{name}.jxl"))).unwrap();
        let mut decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.dimensions(), (w, h));
        assert_eq!(decoder.alpha_associated(), Some(false));
        let types: Vec<_> = decoder.extra_channels().iter().map(|ec| ec.ty).collect();
        if name == "spot" {
            assert!(matches!(
                types.as_slice(),
                [
                    Channel::Alpha { .. },
                    Channel::SpotColour { .. },
                    Channel::SpotColour { .. }
                ]
            ));
        } else {
            assert!(matches!(
                types.as_slice(),
                [Channel::Black, Channel::Alpha { .. }]
            ));
            #[cfg(not(feature = "icc"))]
            assert!(decoder.rgba_frame(0).is_err());
            #[cfg(feature = "icc")]
            {
                let rgba = decoder.rgba_frame(0).unwrap();
                let planes = decoder.planar_frame(0).unwrap();
                assert!(rgba
                    .data()
                    .iter()
                    .map(|p| p[3])
                    .eq(planes[4].data().iter().copied()));
            }
        }
        assert!(decoder.planar_frame(1).is_err());
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), channels);
        if name == "spot" {
            let rgba = decoder.rgba_frame(0).unwrap();
            assert!(rgba
                .data()
                .iter()
                .enumerate()
                .any(|(i, p)| p[0] != planes[0].data()[i]));
            assert!(rgba
                .data()
                .iter()
                .map(|p| p[3])
                .eq(planes[3].data().iter().copied()));
            let plain = decoder.set_render_spot_colors(false).rgba_frame(0).unwrap();
            for (i, pixel) in plain.data().iter().enumerate() {
                for c in 0..4 {
                    assert_eq!(pixel[c], planes[c].data()[i]);
                }
            }
            let restored = decoder.set_render_spot_colors(true).rgba_frame(0).unwrap();
            assert_eq!(restored.data(), rgba.data());
        }
        // libjxl's NPY v1 reference contains interleaved little-endian f32 values.
        let reference = std::fs::read(root.join(format!("{name}.npy"))).unwrap();
        assert_eq!(&reference[..8], b"\x93NUMPY\x01\0");
        let offset = 10 + usize::from(u16::from_le_bytes([reference[8], reference[9]]));
        let data = &reference[offset..];
        assert_eq!(data.len(), channels * w as usize * h as usize * 4);
        for (c, plane) in planes.iter().enumerate() {
            assert_eq!((plane.width(), plane.height()), (w, h));
            let mut peak = 0f32;
            for (&v, pixel) in plane.data().iter().zip(data.chunks_exact(channels * 4)) {
                let expected = f32::from_le_bytes(pixel[c * 4..c * 4 + 4].try_into().unwrap());
                assert!(v.is_finite());
                peak = peak.max((v - expected).abs());
            }
            assert!(peak <= tolerance, "{name} plane {c} peak {peak}");
        }
    }
}

#[test]
fn subsampled_extra_channels() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata as encode, JpegXlAnimation, JpegXlBitDepth,
        JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [1, 3, 2].map(|dim_shift| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for (w, h) in [(7u32, 5u32), (257, 259), (2049, 9), (3, 2049)] {
        let mut planes = vec![GrayImage::new(w, h, 42u32)];
        for ec in &extras {
            let factor = 1 << ec.dim_shift;
            planes.push(GrayImage::new(
                w.div_ceil(factor),
                h.div_ceil(factor),
                50 * ec.dim_shift,
            ));
        }
        let still = encode(&planes, depth, &extras).unwrap();
        let anim = timing
            .encode_planar_with_metadata(&[(&planes, 1), (&planes, 2)], depth, &extras)
            .unwrap();
        for (data, index) in [(still, 0), (anim, 1)] {
            let decoder = JpegXlDecoder::new(&data).unwrap();
            assert!(decoder
                .extra_channels()
                .iter()
                .map(|ec| ec.dim_shift)
                .eq([1, 3, 2]));
            let decoded = decoder.planar_frame(index).unwrap();
            assert_eq!(decoded.len(), planes.len());
            for (c, plane) in decoded.iter().enumerate() {
                assert_eq!((plane.width(), plane.height()), (w, h));
                assert!(
                    plane
                        .data()
                        .iter()
                        .all(|v| (v * 255.).round() as u32 == planes[c].data()[0]),
                    "{w}x{h} plane {c}"
                );
            }
        }
        planes[1] = GrayImage::new(w / 2, h / 2, 0);
        assert!(encode(&planes, depth, &extras).is_err());
        assert!(timing
            .encode_planar_with_metadata(&[(&planes, 1)], depth, &extras)
            .is_err());
    }
}

#[test]
fn subsampled_group_edges_match_libjxl() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [1, 3, 2].map(|dim_shift| JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        dim_shift,
        ..Default::default()
    });
    let planes = [0, 1, 3, 2].map(|shift| {
        let w = 2049u32.div_ceil(1 << shift);
        let h = 17u32.div_ceil(1 << shift);
        let words = (0..w * h).map(|i| (i * 37 + shift * 41) % 251).collect();
        GrayImage::from_data(w, h, words).unwrap()
    });
    let data = encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
    let image = JpegXlDecoder::new(&data).unwrap().planar_frame(0).unwrap();
    // libjxl 0.13.0 JxlDecoderSetExtraChannelBuffer, float output, row 8.
    let reference = [
        [0.47434485, 0.20629898, 0.32591665, 0.3515178, 0.45034039],
        [0.38871801, 0.28340679, 0.23133351, 0.2864753, 0.22422864],
        [0.82027411, 0.37218678, 0.26463932, 0.43059674, 0.31479636],
    ];
    for (channel, values) in image[1..].iter().zip(reference) {
        for (x, expected) in [0, 255, 256, 2047, 2048].into_iter().zip(values) {
            assert!((f64::from(channel.data()[8 * 2049 + x]) - expected).abs() < 1e-6);
        }
    }
}

#[test]
fn mixed_channel_depths_and_names() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata as encode,
        img::Image,
        JpegXlAnimation,
        JpegXlBitDepth::{FloatSample, IntegerSample},
        JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType::{Alpha, Depth},
    };
    let color = IntegerSample { bits_per_sample: 8 };
    let mut alpha = JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: IntegerSample {
            bits_per_sample: 16,
        },
        ..Default::default()
    };
    alpha.name.push_str("透明度");
    let mut depth = JpegXlExtraChannel {
        ty: Depth,
        bit_depth: FloatSample {
            bits_per_sample: 32,
            exp_bits: 8,
        },
        ..Default::default()
    };
    depth.name.push_str("Distance in metres");
    let plane = |values: [u32; 4]| Image::from_data(4, 1, values.to_vec()).unwrap();
    let z = [-1.5f32, 0.0, 0.125, 250.75];
    let mut planes = [
        plane([0, 1, 128, 255]),
        plane([65535, 32768, 1, 0]),
        plane(z.map(f32::to_bits)),
    ];
    let mut extras = [alpha, depth];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 12,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let still = encode(&planes, color, &extras).unwrap();
    let animation = timing
        .encode_planar_with_metadata(&[(&planes, 1), (&planes, 2)], color, &extras)
        .unwrap();
    for (bytes, frame) in [(still, 0), (animation, 1)] {
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.bit_depth(), color);
        assert_eq!(decoder.extra_channels().len(), 2);
        for (actual, expected) in decoder.extra_channels().iter().zip(&extras) {
            assert_eq!(actual.name.as_str(), expected.name.as_str());
            assert_eq!(actual.bit_depth, expected.bit_depth);
        }
        let decoded = decoder.planar_frame(frame).unwrap();
        for (i, max) in [255., 65535.].into_iter().enumerate() {
            for (sample, expected) in decoded[i].data().iter().zip(planes[i].data()) {
                assert_eq!((sample * max).round() as u32, *expected);
            }
        }
        assert_eq!(decoded[2].data(), z);
    }
    for n in [0, 15, 16, 47, 48, 1071, 1072] {
        extras[0].name.clear();
        extras[0].name.push_str(&"x".repeat(n));
        let result = encode(&planes[..2], color, &extras[..1]);
        if n > 1071 {
            assert!(result.is_err());
        } else {
            let decoder = JpegXlDecoder::new(&result.unwrap()).unwrap();
            assert_eq!(decoder.extra_channels()[0].name.len(), n);
            assert_eq!(decoder.planar_frame(0).unwrap()[1].data()[0], 1.);
        }
    }
    extras[0].name.clear();
    extras[0].dim_shift = 1;
    assert!(encode(&planes, color, &extras).is_err());
    extras[0].dim_shift = 0;
    for (i, bad) in [(0, 256), (1, 65536), (2, f32::NAN.to_bits())] {
        let old = std::mem::replace(&mut planes[i], plane([bad; 4]));
        assert!(encode(&planes, color, &extras).is_err());
        assert!(timing
            .encode_planar_with_metadata(&[(&planes, 1)], color, &extras)
            .is_err());
        planes[i] = old;
    }
}

#[test]
fn float_rgb_with_integer_mask() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata as encode, JpegXlBitDepth, JpegXlDecoder,
        JpegXlExtraChannel, JpegXlExtraChannelType,
    };
    let color = JpegXlBitDepth::FloatSample {
        bits_per_sample: 16,
        exp_bits: 5,
    };
    let mut mask = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::SelectionMask,
        bit_depth: JpegXlBitDepth::IntegerSample {
            bits_per_sample: 24,
        },
        ..Default::default()
    };
    let planes = [0x3800u32, 0x3c00, 0xc000, 0xffffff].map(|v| GrayImage::new(257, 2, v));
    let data = encode(&planes, color, std::slice::from_ref(&mask)).unwrap();
    let decoder = JpegXlDecoder::new(&data).unwrap();
    let decoded = decoder.planar_frame(0).unwrap();
    assert_eq!(decoded.len(), 4);
    for (plane, value) in decoded.iter().zip([0.5, 1., -2., 1.]) {
        assert!(plane.data().iter().all(|&v| v == value));
    }
    for bad in [
        JpegXlBitDepth::FloatSample {
            bits_per_sample: 16,
            exp_bits: 0,
        },
        JpegXlBitDepth::IntegerSample {
            bits_per_sample: 25,
        },
        JpegXlBitDepth::IntegerSample {
            bits_per_sample: u32::MAX,
        },
    ] {
        mask.bit_depth = bad;
        assert!(encode(&planes, color, std::slice::from_ref(&mask)).is_err());
    }
}

#[test]
fn standalone_extended_dimensions() {
    for (w, h) in [
        (65536, 1),
        (1, 65537),
        (262144, 1),
        (262145, 1),
        (1, 262145),
    ] {
        let samples = (0..w * h).map(|i| (i % 251) as u16).collect();
        let gray = GrayImage::from_data(w, h, samples).unwrap();
        let data = dicos::encode_jpeg_xl_gray(&gray, 8).unwrap();
        if w.max(h) > 262144 {
            assert_eq!(&data[36..41], b"jxll\x0a");
        } else {
            assert_eq!(&data[..2], &[255, 10]);
        }
        let sniffed = sniff_codec(&data).unwrap();
        assert!(sniffed.decode(&data, 0, 0).unwrap() == gray);
        assert!(sniffed.decode(&data, w, h).unwrap() == gray);
        assert!(sniffed.decode(&data, w, 0).unwrap() == gray);
        assert!(sniffed.decode(&data, 0, h).unwrap() == gray);
        assert!(sniffed.decode(&data, w + 1, 0).is_err());
        assert!(sniffed.decode(&data, 0, h + 1).is_err());
        let tagged = codec_for_transfer_syntax(JPEG_XL).unwrap();
        assert!(tagged.decode(&data, w, h).is_err());
        assert!(tagged.encode(&gray, &mut Vec::new()).is_err());
        if w == 262145 {
            let mut encoded = Vec::new();
            sniffed.encode(&gray, &mut encoded).unwrap();
            assert!(sniffed.decode(&encoded, 0, 0).unwrap() == gray);
            let timing = dicos::JpegXlAnimation {
                ticks_per_second_numerator: 24,
                ticks_per_second_denominator: 1,
                loop_count: 0,
            };
            let animation = timing.encode_gray(&[(&gray, 1), (&gray, 2)], 8).unwrap();
            let decoder = dicos::JpegXlDecoder::new(&animation).unwrap();
            assert_eq!(decoder.dimensions(), (w, h));
            assert_eq!(decoder.duration_ticks(1), Some(2));
            assert_eq!(decoder.planar_frame(1).unwrap()[0].data().len(), w as usize);
            assert!(sniffed.decode(&animation, 0, 0).is_err());
        }
    }
}

#[test]
fn standalone_gray_and_rgb_stills() {
    use dicos::{encode_jpeg_xl_gray, encode_jpeg_xl_rgb, JpegXlBitDepth, JpegXlDecoder};
    for bits in 1..=24 {
        let max = (1u32 << bits) - 1;
        let gray = GrayImage::from_data(3, 1, vec![0, max / 3, max]).unwrap();
        let rgb = RgbImage32::from_data(
            3,
            1,
            vec![[max, 0, max], [max / 3, max / 2, max], [0, max, 0]],
        )
        .unwrap();
        for (data, channels) in [
            (encode_jpeg_xl_gray(&gray, bits).unwrap(), 1),
            (encode_jpeg_xl_rgb(&rgb, bits).unwrap(), 3),
        ] {
            let decoder = JpegXlDecoder::new(&data).unwrap();
            assert_eq!(
                decoder.bit_depth(),
                JpegXlBitDepth::IntegerSample {
                    bits_per_sample: bits.into()
                }
            );
            assert_eq!(decoder.frame_count(), 1);
            assert_eq!(decoder.animation(), None);
            assert!(decoder.extra_channels().is_empty());
            let planes = decoder.planar_frame(0).unwrap();
            assert_eq!(planes.len(), channels);
            for (c, plane) in planes.iter().enumerate() {
                for (i, &v) in plane.data().iter().enumerate() {
                    let sample = (f64::from(v) * f64::from(max)).round() as u32;
                    assert_eq!(
                        sample,
                        if channels == 1 {
                            gray.data()[i]
                        } else {
                            rgb.data()[i][c]
                        }
                    );
                }
            }
        }
    }
    assert!(encode_jpeg_xl_gray(&GrayImage::new(1, 1, 1u16), 0).is_err());
    assert!(encode_jpeg_xl_rgb(&RgbImage::new(1, 1, [0, 8, 1]), 3).is_err());
    assert!(Dataset::new()
        .set_rgb_frames(&[RgbImage::new(1, 1, [0, 1, 0])], 1, JPEG_XL_LOSSLESS)
        .is_err());
}

#[test]
fn standalone_auxiliary_planes() {
    use dicos::{encode_jpeg_xl_planar, JpegXlDecoder, JpegXlExtraChannelType::*};
    let extras = [
        Depth,
        Alpha {
            alpha_associated: false,
        },
        SelectionMask,
        Thermal,
        Cfa { cfa_channel: 274 },
        SpotColour {
            red: 1.,
            green: 0.5,
            blue: 0.,
            solidity: 0.25,
        },
        Alpha {
            alpha_associated: true,
        },
    ];
    for colors in [1, 3] {
        let planes: Vec<_> = (0..colors + extras.len())
            .map(|c| {
                GrayImage::from_data(
                    257,
                    3,
                    (0..771).map(|x| ((c * 117 + x) % 4096) as u16).collect(),
                )
                .unwrap()
            })
            .collect();
        let bytes = encode_jpeg_xl_planar(&planes, 12, &extras).unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert!(decoder.extra_channels().iter().map(|c| c.ty).eq(extras));
        let decoded = decoder.planar_frame(0).unwrap();
        assert_eq!(decoded.len(), planes.len());
        for (plane, expected) in decoded.iter().zip(&planes) {
            assert!(plane
                .data()
                .iter()
                .map(|v| (v * 4095.).round() as u16)
                .eq(expected.data().iter().copied()));
        }
    }
    let plane = GrayImage::new(1, 1, 1u8);
    for n in [1, 2, 17, 18, 256] {
        let bytes = encode_jpeg_xl_planar(&vec![plane.clone(); n + 1], 8, &vec![Depth; n]).unwrap();
        let decoder = JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.planar_frame(0).unwrap().len(), n + 1);
    }
    let pair = [plane.clone(), plane];
    for extra in [
        Black,
        NonOptional,
        Cfa { cfa_channel: 275 },
        SpotColour {
            red: f32::NAN,
            green: 0.,
            blue: 0.,
            solidity: 1.,
        },
    ] {
        assert!(encode_jpeg_xl_planar(&pair, 8, &[extra]).is_err());
    }
    assert!(encode_jpeg_xl_planar(&pair, 8, &[]).is_err());
    assert!(encode_jpeg_xl_planar(&pair, 8, &[Depth, Depth]).is_err());
}

#[test]
fn animated_auxiliary_planes() {
    use dicos::{JpegXlAnimation, JpegXlDecoder, JpegXlExtraChannelType::*};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 2,
    };
    let extras = [Depth, SelectionMask, Thermal];
    for colors in [1, 3] {
        let planes = |offset: u16| {
            (0..colors + extras.len())
                .map(|c| GrayImage::new(257, 2, offset + c as u16))
                .collect::<Vec<_>>()
        };
        let a = planes(17);
        let b = planes(777);
        let frames = [(a.as_slice(), 3), (b.as_slice(), 7)];
        let encoded = timing.encode_planar(&frames, 10, &extras).unwrap();
        let decoder = JpegXlDecoder::new(&encoded).unwrap();
        for (i, (expected, ticks)) in frames.iter().enumerate() {
            assert_eq!(decoder.duration_ticks(i), Some(*ticks));
            let decoded = decoder.planar_frame(i).unwrap();
            assert_eq!(decoded.len(), expected.len());
            for (actual, plane) in decoded.iter().zip(*expected) {
                assert!(actual
                    .data()
                    .iter()
                    .all(|sample| (sample * 1023.).round() as u16 == plane.data()[0]));
            }
        }
        assert!(timing
            .encode_planar(&[(&a, 1), (&b[1..], 2)], 10, &extras)
            .is_err());
    }
}

#[test]
fn modular_binary16_planes() {
    use dicos::{
        encode_jpeg_xl_planar_f16, img::Image, JpegXlDecoder, JpegXlExtraChannelType::Depth,
    };
    use half::f16;
    let values: Vec<_> = (0..=u16::MAX)
        .map(f16::from_bits)
        .filter(|v| v.is_finite())
        .collect();
    let plane = Image::from_data(256, 248, values).unwrap();
    let planes = [plane.clone(), plane];
    let bytes = encode_jpeg_xl_planar_f16(&planes, &[Depth]).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    let rgba = decoder.rgba_frame(0).unwrap();
    for (&v, pixel) in planes[0].data().iter().zip(rgba.data()) {
        let v = v.to_f32();
        assert_eq!(pixel.map(f32::to_bits), [v, v, v, 1.0].map(f32::to_bits));
    }
    let decoded = decoder.planar_frame(0).unwrap();
    assert_eq!(decoded.len(), 2);
    for (src, dst) in planes.iter().zip(decoded) {
        for (&v, &actual) in src.data().iter().zip(dst.data()) {
            assert_eq!(v.to_f32().to_bits(), actual.to_bits(), "{v} vs {actual}");
        }
    }
}

#[test]
fn binary16_rgb_alpha_and_spot() {
    use dicos::{encode_jpeg_xl_planar_f16, img::Image, JpegXlDecoder, JpegXlExtraChannelType::*};
    use half::f16;
    let plane = |v| Image::new(2, 1, f16::from_f32(v));
    let alpha = Alpha {
        alpha_associated: false,
    };
    let spot = SpotColour {
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        solidity: 0.5,
    };
    let planes = [plane(0.), plane(-1.), plane(2.), plane(0.), plane(1.)];
    let bytes = encode_jpeg_xl_planar_f16(&planes, &[alpha, spot]).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert_eq!(
        decoder.rgba_frame(0).unwrap().data(),
        &[[0.5, -0.5, 1., 0.]; 2]
    );
    let decoded = decoder.planar_frame(0).unwrap();
    for (plane, output) in planes.iter().zip(decoded) {
        assert_eq!(plane.data()[0].to_f32(), output.data()[0]);
    }
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(encode_jpeg_xl_planar_f16(&[plane(invalid)], &[]).is_err());
    }
    assert!(encode_jpeg_xl_planar_f16(&[], &[]).is_err());
    assert!(
        encode_jpeg_xl_planar_f16(&[plane(0.), Image::new(1, 1, f16::ZERO)], &[Depth]).is_err()
    );
}

#[test]
fn binary32_modular_planes() {
    use dicos::{
        encode_jpeg_xl_planar_f32, img::Image, JpegXlDecoder, JpegXlExtraChannelType::Depth,
    };
    // Both signs and every finite exponent, including the endpoints
    // of each significand range. Cross the 256-pixel group boundary.
    let mut values = Vec::new();
    for exponent in 0..255 {
        for fraction in [0, 1, 0x123456, 0x7fffff] {
            let value = f32::from_bits((exponent << 23) | fraction);
            values.extend([value, -value]);
        }
    }
    let plane = Image::from_data(510, 4, values).unwrap();
    let bytes = encode_jpeg_xl_planar_f32(std::slice::from_ref(&plane), &[]).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    let rgba = decoder.rgba_frame(0).unwrap();
    for (&v, pixel) in plane.data().iter().zip(rgba.data()) {
        assert_eq!(pixel.map(f32::to_bits), [v, v, v, 1.].map(f32::to_bits));
    }
    let planes = [plane.clone(), Image::new(510, 4, -0.), plane.clone(), plane];
    let bytes = encode_jpeg_xl_planar_f32(&planes, &[Depth]).unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    let decoded = decoder.planar_frame(0).unwrap();
    assert_eq!(decoded.len(), 4);
    for (src, dst) in planes.iter().zip(decoded) {
        for (&v, &actual) in src.data().iter().zip(dst.data()) {
            assert_eq!(v.to_bits(), actual.to_bits(), "{v} vs {actual}");
        }
    }
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(encode_jpeg_xl_planar_f32(&[Image::new(1, 1, invalid)], &[]).is_err());
    }
}

#[test]
fn floating_point_animation() {
    use dicos::{img::Image, JpegXlAnimation, JpegXlDecoder, JpegXlExtraChannelType::Depth};
    use half::f16;
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24000,
        ticks_per_second_denominator: 1001,
        loop_count: 3,
    };
    let check = |data: &[u8], samples: &[f32]| {
        let decoder = JpegXlDecoder::new(data).unwrap();
        assert_eq!(decoder.animation(), Some(timing));
        assert_eq!(decoder.frame_count(), 2);
        for i in [1, 0] {
            assert_eq!(decoder.duration_ticks(i), Some([2, 5][i]));
            let planes = decoder.planar_frame(i).unwrap();
            assert_eq!(planes.len(), 2);
            for (c, plane) in planes.iter().enumerate() {
                let mut expected = samples.to_vec();
                if c != i {
                    expected.reverse();
                }
                assert_eq!(plane.data().len(), expected.len());
                for (actual, want) in plane.data().iter().zip(expected) {
                    assert_eq!(actual.to_bits(), want.to_bits());
                }
            }
        }
    };
    let samples = [0., -0., f32::from_bits(1), -1.25, f32::MIN, f32::MAX];
    let a = Image::from_data(3, 2, samples.to_vec()).unwrap();
    let b = Image::from_data(3, 2, samples.into_iter().rev().collect()).unwrap();
    let frames = [(&[a.clone(), b.clone()][..], 2), (&[b, a.clone()][..], 5)];
    check(
        &timing.encode_planar_f32(&frames, &[Depth]).unwrap(),
        &samples,
    );
    assert!(timing
        .encode_planar_f32(&[(&[a], 2), (&[Image::new(3, 2, f32::INFINITY)], 5)], &[])
        .is_err());

    let samples = [
        f16::ZERO,
        f16::NEG_ZERO,
        f16::from_bits(1),
        f16::NEG_ONE,
        f16::MIN,
        f16::MAX,
    ];
    let a = Image::from_data(3, 2, samples.to_vec()).unwrap();
    let b = Image::from_data(3, 2, samples.into_iter().rev().collect()).unwrap();
    let frames = [(&[a.clone(), b.clone()][..], 2), (&[b, a.clone()][..], 5)];
    check(
        &timing.encode_planar_f16(&frames, &[Depth]).unwrap(),
        &samples.map(f16::to_f32),
    );
    assert!(timing
        .encode_planar_f16(&[(&[a], 2), (&[Image::new(3, 2, f16::NAN)], 5)], &[])
        .is_err());
}

#[test]
fn custom_float_exponent_zero() {
    use dicos::{encode_jpeg_xl_planar_f16, img::Image, JpegXlBitDepth, JpegXlDecoder};
    // Change only the four-bit exponent width in a binary16 header.
    // The raw sample words are zero, signed zero and both subnormal limits.
    let words = [0, 0x8000, 1, 0x1ff, 0x200, 0x8200];
    let plane = Image::from_data(6, 1, words.map(half::f16::from_bits).to_vec()).unwrap();
    let mut bytes = encode_jpeg_xl_planar_f16(&[plane], &[]).unwrap();
    let start = bytes.windows(4).position(|v| v == b"jxlc").unwrap() + 4;
    // Signature, dimensions, metadata flags, float flag and depth selector.
    let bit = 16 + 1 + 11 + 3 + 11 + 2 + 1 + 2;
    for i in 0..4 {
        let byte = &mut bytes[start + (bit + i) / 8];
        let shift = (bit + i) % 8;
        *byte = (*byte & !(1 << shift)) | (((5 >> i) & 1) << shift);
    }
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert_eq!(
        decoder.bit_depth(),
        JpegXlBitDepth::FloatSample {
            bits_per_sample: 16,
            exp_bits: 6
        }
    );
    let unit = 2f32.powi(-39);
    let expected = [0., -0., unit, 511. * unit, 512. * unit, -512. * unit];
    for (sample, want) in decoder.planar_frame(0).unwrap()[0]
        .data()
        .iter()
        .zip(expected)
    {
        assert_eq!(sample.to_bits(), want.to_bits(), "{sample} vs {want}");
    }
}

#[test]
fn custom_float_depths() {
    use dicos::{
        encode_jpeg_xl_planar_float_bits as encode, img::Image, JpegXlAnimation, JpegXlDecoder,
        JpegXlExtraChannelType::Depth,
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 1,
    };
    for e in 2u16..=8 {
        for m in 2u16..=23 {
            let bits = 1 + e + m;
            let sign = 1u32 << (bits - 1);
            let normal = 1u32 << m;
            let bias = (1i32 << (e - 1)) - 1;
            let max = sign - normal - 1;
            let unit = 2f64.powi(1 - bias - i32::from(m));
            let values = [
                (0, 0.),
                (1, unit),
                (normal - 1, unit * f64::from(normal - 1)),
                (normal, unit * f64::from(normal)),
                (max, (2. - 2f64.powi(-i32::from(m))) * 2f64.powi(bias)),
            ];
            let words = values
                .into_iter()
                .flat_map(|(w, _)| [w, w | sign])
                .collect();
            let plane = Image::from_data(10, 1, words).unwrap();
            let planes = [plane.clone(), plane];
            let still = encode(&planes, bits, e, &[Depth]).unwrap();
            let animation = timing
                .encode_planar_float_bits(&[(&planes, 1), (&planes, 2)], bits, e, &[Depth])
                .unwrap();
            for (index, bytes) in [(0, still), (1, animation)] {
                let decoder = JpegXlDecoder::new(&bytes).unwrap();
                assert_eq!(
                    decoder.bit_depth(),
                    dicos::JpegXlBitDepth::FloatSample {
                        bits_per_sample: u32::from(bits),
                        exp_bits: u32::from(e),
                    }
                );
                let result = decoder.planar_frame(index).unwrap();
                assert_eq!(result.len(), 2);
                for decoded in result {
                    assert_eq!(decoded.data().len(), 10);
                    let expected = values
                        .into_iter()
                        .flat_map(|(_, v)| [v as f32, -(v as f32)]);
                    for (&v, want) in decoded.data().iter().zip(expected) {
                        assert_eq!(v.to_bits(), want.to_bits(), "e={e} m={m} {v} vs {want}");
                    }
                }
            }
        }
    }
    for (bits, e, word) in [
        (16, 0, 0),
        (16, 9, 0),
        (7, 5, 0),
        (30, 5, 0),
        (65535, 65535, 0),
        (16, 5, 65536),
        (24, 7, 0x7f0000),
    ] {
        let planes = [Image::new(1, 1, word)];
        assert!(encode(&planes, bits, e, &[]).is_err());
        assert!(timing
            .encode_planar_float_bits(&[(&planes, 1)], bits, e, &[])
            .is_err());
    }
}

#[test]
fn cropped_animation_layers() {
    use dicos::{JpegXlBlend::*, JpegXlFrameInfo, JpegXlLayer};
    let depth = dicos::JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let timing = dicos::JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let base = [GrayImage::new(5, 3, 10u32)];
    let patch = [GrayImage::new(2, 2, 42u32)];
    let factor = [GrayImage::new(2, 2, 128u32)];
    let first = JpegXlLayer {
        planes: &base,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: JpegXlFrameInfo::from(1),
    };
    let update = JpegXlLayer {
        planes: &patch,
        origin: (1, 1),
        ..first
    };
    let layers = [
        first,
        update,
        JpegXlLayer {
            origin: (-1, -1),
            info: 0.into(),
            ..update
        },
        JpegXlLayer {
            origin: (4, 2),
            blend: Add,
            ..update
        },
        JpegXlLayer {
            planes: &factor,
            blend: Multiply { clamp: true },
            ..update
        },
    ];
    let bytes = timing.encode_layers((5, 3), &layers, depth, &[]).unwrap();
    let decoder = dicos::JpegXlDecoder::new(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 4);
    let pixels = |i| {
        decoder.planar_frame(i).unwrap()[0]
            .data()
            .iter()
            .map(|x| (x * 255.).round() as u32)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pixels(3),
        [42, 10, 10, 10, 10, 10, 21, 21, 10, 10, 10, 21, 21, 10, 52]
    );
    assert_eq!(
        pixels(2),
        [42, 10, 10, 10, 10, 10, 42, 42, 10, 10, 10, 42, 42, 10, 52]
    );
    assert_eq!(
        pixels(1),
        [10, 10, 10, 10, 10, 10, 42, 42, 10, 10, 10, 42, 42, 10, 10]
    );
    assert_eq!(pixels(0), [10; 15]);
    for invalid in [
        JpegXlLayer {
            origin: (i32::MIN, 0),
            ..update
        },
        JpegXlLayer {
            origin: (0, 3),
            ..update
        },
        JpegXlLayer {
            blend: Over {
                alpha: 0,
                clamp: true,
            },
            ..update
        },
    ] {
        assert!(timing
            .encode_layers((5, 3), &[invalid], depth, &[])
            .is_err());
    }
}

#[test]
fn alpha_animation_layers() {
    use dicos::{JpegXlBlend::*, JpegXlExtraChannel, JpegXlExtraChannelType::Alpha, JpegXlLayer};
    let depth = dicos::JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let timing = dicos::JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let base = [GrayImage::new(5, 3, 40u32), GrayImage::new(5, 3, 255u32)];
    let patch = [GrayImage::new(2, 2, 80u32), GrayImage::new(2, 2, 128u32)];
    let first = JpegXlLayer {
        planes: &base,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 1.into(),
    };
    let update = JpegXlLayer {
        planes: &patch,
        origin: (1, 1),
        blend: Over {
            alpha: 0,
            clamp: true,
        },
        ..first
    };
    let full = [GrayImage::new(5, 3, 20u32), GrayImage::new(5, 3, 64u32)];
    let layers = [
        first,
        update,
        JpegXlLayer {
            blend: MulAdd {
                alpha: 0,
                clamp: false,
            },
            ..update
        },
        JpegXlLayer {
            blend: Add,
            extra_blends: &[Replace],
            ..update
        },
        JpegXlLayer {
            planes: &full,
            extra_blends: &[Add],
            ..first
        },
        JpegXlLayer {
            planes: &full,
            blend: Add,
            extra_blends: &[Replace],
            ..first
        },
    ];
    let bytes = timing
        .encode_layers((5, 3), &layers, depth, &extras)
        .unwrap();
    let decoder = dicos::JpegXlDecoder::new(&bytes).unwrap();
    dicos::JpegXlDecoder::new_checked(&bytes).unwrap();
    let expected = [
        (40., 255.),
        (60., 255.),
        (100., 255.),
        (180., 128.),
        (20., 192.),
        (40., 64.),
    ];
    assert_eq!(decoder.frame_count(), expected.len());
    // Add is unclamped. Outside the patch the prior alpha is still 255.
    let outside = [(40., 255.), (20., 319.), (40., 64.)];
    for (index, inside) in expected.into_iter().enumerate() {
        let planes = decoder.planar_frame(index).unwrap();
        for pixel in 0..15 {
            let (color, alpha) = match pixel {
                6 | 7 | 11 | 12 => inside,
                _ => outside[index.saturating_sub(3)],
            };
            assert_eq!((planes[0].data()[pixel] * 255.).round(), color);
            assert_eq!((planes[1].data()[pixel] * 255.).round(), alpha);
        }
    }
    for extra_blends in [
        &[Replace, Add][..],
        &[Over {
            alpha: 1,
            clamp: true,
        }][..],
    ] {
        let invalid = JpegXlLayer {
            extra_blends,
            ..first
        };
        assert!(timing
            .encode_layers((5, 3), &[invalid], depth, &extras)
            .is_err());
    }
}

#[test]
fn referenced_animation_layers() {
    use dicos::{JpegXlExtraChannel, JpegXlExtraChannelType::Alpha, JpegXlLayer, JpegXlReferences};
    let depth = dicos::JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let timing = dicos::JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let base = [GrayImage::new(5, 3, 10u32), GrayImage::new(5, 3, 255u32)];
    let patch = [GrayImage::new(1, 1, 70u32), GrayImage::new(1, 1, 128u32)];
    let first = JpegXlLayer {
        planes: &base,
        origin: (0, 0),
        blend: Default::default(),
        extra_blends: &[],
        references: Default::default(),
        info: 1.into(),
    };
    let update = |x, source, save_as| JpegXlLayer {
        planes: &patch,
        origin: (x, 0),
        references: JpegXlReferences {
            source,
            save_as,
            extra_sources: &[],
        },
        ..first
    };
    let layers = [
        first,
        update(0, 1, 2),
        update(1, 2, 3),
        JpegXlLayer {
            info: 0.into(),
            ..update(2, 1, 0)
        },
        // Only slot 2 can be cleared. Color reads 1, later layers read 0 and 3.
        JpegXlLayer {
            blend: dicos::JpegXlBlend::Add,
            extra_blends: &[dicos::JpegXlBlend::Replace],
            references: JpegXlReferences {
                save_as: 0,
                ..Default::default()
            },
            ..first
        },
        update(3, 0, 0),
        JpegXlLayer {
            references: JpegXlReferences {
                source: 3,
                extra_sources: &[0],
                save_as: 0,
            },
            ..update(4, 3, 0)
        },
    ];
    // Reading slot 2 instead of 0 keeps all four slots live. The encoder
    // must restore borrowed slot 0 before the last frame reads its alpha.
    for source in [0, 2] {
        let mut layers = layers;
        layers[5] = update(3, source, 0);
        let temporary = if source == 0 { &[2, 3] } else { &[0, 3] };
        let bytes = timing
            .encode_layers((5, 3), &layers, depth, &extras)
            .unwrap();
        let decoder = dicos::JpegXlDecoder::new(&bytes).unwrap();
        assert_eq!(decoder.frame_count(), 6);
        // Read out of order. The last frame takes color from slot 3 and
        // alpha from hidden slot 0, skipping the temporary pixel at x = 3.
        for (index, color, alpha) in [
            (5, &[0, 1, 4][..], &[2, 4][..]),
            (0, &[], &[]),
            (4, temporary, temporary),
            (2, &[0, 1], &[0, 1]),
            (1, &[0], &[0]),
        ] {
            let planes = decoder.planar_frame(index).unwrap();
            for i in 0..15 {
                assert_eq!(
                    (planes[0].data()[i] * 255.).round(),
                    if color.contains(&i) { 70. } else { 10. },
                    "color frame {index} pixel {i}"
                );
                assert_eq!(
                    (planes[1].data()[i] * 255.).round(),
                    if alpha.contains(&i) { 128. } else { 255. },
                    "alpha frame {index} pixel {i}"
                );
            }
        }
        let mixed = decoder.planar_frame(3).unwrap();
        for plane in [&mixed[0], &mixed[1]] {
            assert_eq!(plane.data().len(), 15);
        }
        assert!(mixed[0].data().iter().all(|v| (v * 255.).round() == 20.));
        assert!(mixed[1].data().iter().all(|v| *v == 1.));
    }
    for invalid in [
        update(0, 4, 0),
        update(0, 0, 4),
        JpegXlLayer {
            references: JpegXlReferences {
                extra_sources: &[4],
                ..Default::default()
            },
            ..first
        },
    ] {
        assert!(timing
            .encode_layers((5, 3), &[invalid], depth, &extras)
            .is_err());
    }
}

#[test]
fn checked_renderer_mirrors_singleton_subsampling() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    for shift in 1..=3 {
        let extras = [JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            bit_depth: depth,
            dim_shift: shift,
            ..Default::default()
        }];
        let k = 1u32 << shift;
        for (w, h) in [(k, 17), (17, k), (1, 1), (k, 2051), (2051, k)] {
            let make = |width: u32, height: u32| {
                let (sw, sh) = (width.div_ceil(k), height.div_ceil(k));
                let planes = [
                    GrayImage::new(width, height, 42u32),
                    GrayImage::from_data(
                        sw,
                        sh,
                        (0..sw * sh)
                            .map(|i| {
                                let p = if w > k {
                                    i % sw
                                } else if h > k {
                                    i / sw
                                } else {
                                    0
                                };
                                if p % 2 == 0 {
                                    192
                                } else {
                                    17
                                }
                            })
                            .collect(),
                    )
                    .unwrap(),
                ];
                let data = encode_jpeg_xl_planar_with_metadata(&planes, depth, &extras).unwrap();
                JpegXlDecoder::new_checked(&data).unwrap()
            };
            // Duplicating the singleton axis gives the same reflected boundary.
            let expected = make(w.max(k * 2), h.max(k * 2)).planar_frame(0).unwrap();
            let decoder = make(w, h);
            let actual = decoder.planar_frame(0).unwrap();
            let rgba = decoder.rgba_frame(0).unwrap();
            for i in 0..w * h {
                let value = expected[1].data()[((i / w) * w.max(k * 2) + i % w) as usize];
                assert!(
                    (value - actual[1].data()[i as usize]).abs() < 1e-6,
                    "{shift} {w} {h} {i}: {value} vs {}",
                    actual[1].data()[i as usize]
                );
                assert_eq!(actual[1].data()[i as usize], rgba.data()[i as usize][3]);
            }
        }
    }
}

#[test]
fn singleton_orientation_tracks_canvas() {
    use dicos::{
        JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    }];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 1,
        ticks_per_second_denominator: 1,
        loop_count: 1,
    };
    for (w, h) in [(2u32, 9u32), (9, 2)] {
        let planes = [
            GrayImage::from_data(w, h, (0..w * h).collect()).unwrap(),
            GrayImage::from_data(w.div_ceil(2), h.div_ceil(2), vec![3, 150, 33, 92, 245]).unwrap(),
        ];
        let mut bytes = timing
            .encode_planar_with_metadata(&[(&planes, 1)], depth, &extras)
            .unwrap();
        // A single timed frame forces extra_fields. Two explicit 9-bit
        // dimensions put the orientation selector at codestream bit 44.
        let pos = bytes.windows(4).position(|s| s == b"jxlc").unwrap() + 4 + 5;
        assert_eq!(bytes[pos] & 0x78, 8);
        let reference = JpegXlDecoder::new_checked(&bytes)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        for o in 1..=8 {
            bytes[pos] = (bytes[pos] & !0x70) | ((o - 1) << 4);
            let d = JpegXlDecoder::new_checked(&bytes).unwrap();
            let size = if o <= 4 { (w, h) } else { (h, w) };
            assert_eq!(d.dimensions(), size);
            let actual = d.planar_frame(0).unwrap();
            let rgba = d.rgba_frame(0).unwrap();
            for i in 0..w * h {
                let (x, y) = (i % w, i / w);
                let (u, v) = match o {
                    1 => (x, y),
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (h - 1 - y, x),
                    7 => (h - 1 - y, w - 1 - x),
                    8 => (y, w - 1 - x),
                    _ => unreachable!(),
                };
                let j = (v * size.0 + u) as usize;
                assert_eq!(actual[0].data()[j], reference[0].data()[i as usize]);
                assert_eq!(actual[1].data()[j], reference[1].data()[i as usize]);
                assert_eq!(rgba.data()[j][3], reference[1].data()[i as usize]);
            }
        }
    }
}

#[test]
fn singleton_float_depth_filters_corrected_samples() {
    use dicos::{
        encode_jpeg_xl_planar_with_metadata, JpegXlBitDepth::*, JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType::Depth,
    };
    let color = IntegerSample { bits_per_sample: 8 };
    let render = |bit_depth, samples: Vec<u32>| {
        let extra = JpegXlExtraChannel {
            ty: Depth,
            bit_depth,
            dim_shift: 1,
            ..Default::default()
        };
        let planes = [
            GrayImage::new(2, 8, 42u32),
            GrayImage::from_data(1, 4, samples).unwrap(),
        ];
        let data = encode_jpeg_xl_planar_with_metadata(&planes, color, &[extra]).unwrap();
        JpegXlDecoder::new_checked(&data)
            .unwrap()
            .planar_frame(0)
            .unwrap()
            .remove(1)
    };
    let expected = render(color, vec![0, 255, 255, 0]);
    for (bits_per_sample, exp_bits, one, scale) in [
        (16, 5, 1, 2f32.powi(-24)),
        (16, 5, 0x3c00, 1.),
        (32, 8, 1f32.to_bits(), 1.),
    ] {
        let actual = render(
            FloatSample {
                bits_per_sample,
                exp_bits,
            },
            vec![0, one, one, 0],
        );
        for (a, b) in actual.data().iter().zip(expected.data()) {
            assert!((a / scale - b).abs() < 1e-6);
        }
    }
}

#[test]
fn singleton_replacement_animation_uses_each_frames_alpha() {
    use dicos::{
        JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let alpha = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let make = |width| {
        let frame = |a, b| {
            [
                GrayImage::new(width, 8, 42u32),
                GrayImage::from_data(
                    width / 2,
                    4,
                    [a, b, a, b]
                        .into_iter()
                        .flat_map(|v| vec![v; width as usize / 2])
                        .collect(),
                )
                .unwrap(),
            ]
        };
        let hidden = frame(128, 128);
        let first = frame(0, 255);
        let second = frame(255, 0);
        let layer = |planes, ticks: u32| dicos::JpegXlLayer {
            planes,
            origin: (0, 0),
            blend: dicos::JpegXlBlend::Replace,
            extra_blends: &[],
            references: Default::default(),
            info: ticks.into(),
        };
        if width == 2 {
            let dependent = dicos::JpegXlLayer {
                blend: dicos::JpegXlBlend::Add,
                extra_blends: &[dicos::JpegXlBlend::Add],
                ..layer(&first, 1)
            };
            let over = dicos::JpegXlBlend::Over {
                alpha: 0,
                clamp: true,
            };
            let encode_pair = |blend, extra| {
                timing
                    .encode_layers(
                        (width, 8),
                        &[
                            layer(&hidden, 0),
                            dicos::JpegXlLayer {
                                blend,
                                extra_blends: &[extra],
                                ..dependent
                            },
                        ],
                        depth,
                        std::slice::from_ref(&alpha),
                    )
                    .unwrap()
            };
            let blended = JpegXlDecoder::new_checked(&encode_pair(over, over))
                .unwrap()
                .rgba_frame(0)
                .unwrap();
            for px in blended.data() {
                assert!((px[0] - 42. / 255.).abs() < 1e-5);
            }
            let foreground = timing
                .encode_layers(
                    (width, 8),
                    &[layer(&first, 1)],
                    depth,
                    std::slice::from_ref(&alpha),
                )
                .unwrap();
            let source = JpegXlDecoder::new_checked(&foreground)
                .unwrap()
                .rgba_frame(0)
                .unwrap();
            // Self Over composites alpha, while self MulAdd retains the base.
            let mul_add = dicos::JpegXlBlend::MulAdd {
                alpha: 0,
                clamp: true,
            };
            for extra in [over, mul_add] {
                let self_alpha = encode_pair(dependent.blend, extra);
                let output = JpegXlDecoder::new_checked(&self_alpha)
                    .unwrap()
                    .rgba_frame(0)
                    .unwrap();
                let background = 128. / 255.;
                for (px, fg) in output.data().iter().zip(source.data()) {
                    let expected = if extra == over {
                        background + (1. - background) * fg[3]
                    } else {
                        background
                    };
                    assert!((px[3] - expected).abs() < 1e-5);
                }
                #[cfg(feature = "jpeg-xl-reference")]
                {
                    let reference = dicos::decode_jpeg_xl_rgba(&self_alpha, 0).unwrap();
                    for (px, expected) in output.data().iter().zip(reference.data()) {
                        assert!((px[3] - expected[3]).abs() < 1e-5);
                    }
                }
            }
            // Hidden frames may save to slot zero. Displayed frames with
            // save_as zero must leave this background intact.
            let slot_zero = dicos::JpegXlReferences {
                source: 0,
                save_as: 0,
                extra_sources: &[],
            };
            let saved = dicos::JpegXlLayer {
                references: slot_zero,
                ..layer(&hidden, 0)
            };
            let discarded = dicos::JpegXlLayer {
                references: slot_zero,
                ..dependent
            };
            let additive_data = timing
                .encode_layers(
                    (width, 8),
                    &[saved, discarded, discarded],
                    depth,
                    std::slice::from_ref(&alpha),
                )
                .unwrap();
            let checked = JpegXlDecoder::new_checked(&additive_data).unwrap();
            let repaired = checked.planar_frame(0).unwrap();
            let rgba = checked.rgba_frame(0).unwrap();
            assert_eq!(checked.rgba_frame(1).unwrap(), rgba);
            assert!(repaired[1].data().iter().any(|&a| a > 1.));
            for (pixel, &a) in rgba.data().iter().zip(repaired[1].data()) {
                assert_eq!(pixel[3], a);
            }
            #[cfg(feature = "jpeg-xl-reference")]
            {
                let frame = dicos::decode_jpeg_xl_frame(&additive_data, 0).unwrap();
                let alpha = frame.extras[0].data();
                for (&a, &b) in alpha.iter().zip(repaired[1].data()) {
                    assert!((a - b).abs() < 1e-5);
                }
                for (pixel, &a) in frame.rgba.data().iter().zip(alpha) {
                    assert_eq!(pixel[3], a);
                }
            }
        }
        let data = timing
            .encode_layers(
                (width, 8),
                &[layer(&hidden, 0), layer(&first, 1), layer(&second, 2)],
                depth,
                std::slice::from_ref(&alpha),
            )
            .unwrap();
        JpegXlDecoder::new_checked(&data).unwrap()
    };
    let actual = make(2);
    assert_eq!(actual.frame_count(), 2);
    let reference = make(4);
    for i in [1, 0, 1] {
        let expected = reference.planar_frame(i).unwrap();
        let planes = actual.planar_frame(i).unwrap();
        let rgba = actual.rgba_frame(i).unwrap();
        for (p, &v) in planes[1].data().iter().enumerate() {
            assert!((v - expected[1].data()[4 * (p / 2) + p % 2]).abs() < 1e-5);
            assert_eq!(rgba.data()[p][3], v);
        }
    }
}

#[test]
fn singleton_checked_uses_each_raw_frame_size_and_factor() {
    use dicos::{
        JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType, JpegXlLayer,
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let make = |width, shift| {
        let alpha = JpegXlExtraChannel {
            ty: JpegXlExtraChannelType::Alpha {
                alpha_associated: false,
            },
            dim_shift: shift,
            ..Default::default()
        };
        let frame = |w, a| {
            [
                GrayImage::new(w, 8, 42u32),
                GrayImage::new(w >> shift, 8 >> shift, a),
            ]
        };
        let first = frame(width, 255);
        let mut second = frame(4, 0);
        if shift == 2 {
            second[1] = GrayImage::from_data(1, 2, vec![0, 255]).unwrap();
        }
        let layer = |planes, ticks: u32| JpegXlLayer {
            planes,
            origin: (0, 0),
            blend: JpegXlBlend::Replace,
            extra_blends: &[],
            references: Default::default(),
            info: ticks.into(),
        };
        let data = timing
            .encode_layers(
                (4, 8),
                &[layer(&first, 0), layer(&second, 1)],
                JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
                &[alpha],
            )
            .unwrap();
        let raw = &data[49..];
        let image = jxl_oxide::JxlImage::builder().read(raw).unwrap();
        (
            raw.to_vec(),
            image.frame_offset(0).unwrap(),
            image.frame_offset(1).unwrap(),
        )
    };
    for width in [2, 4] {
        let (normal, start, end) = make(width, 0);
        let (sampled, a, b) = make(width, 1);
        // Move the first layer's 2x sampling from global dim_shift to its
        // frame header. Its Modular grids have exactly the same dimensions.
        let mut data = [&normal[..start], &sampled[a..b], &normal[end..]].concat();
        data[start + 1] |= 2;
        let image = jxl_oxide::JxlImage::builder()
            .read(data.as_slice())
            .unwrap();
        assert_eq!(image.frame(0).unwrap().header().ec_upsampling, [2]);
        assert_eq!(image.frame(1).unwrap().header().ec_upsampling, [1]);
        assert_eq!(image.num_loaded_keyframes(), 1);
        // Full replacement discards even a cropped, subsampled hidden layer.
        let decoder = JpegXlDecoder::new_checked(&data).unwrap();
        assert_eq!(decoder.planar_frame(0).unwrap()[1].data(), &[0.; 32]);
    }

    // Only the displayed layer has a singleton axis. Its frame-level
    // upsampling must match the equivalent global dim_shift layout.
    let (normal, _, end) = make(4, 0);
    let (sampled, _, b) = make(4, 2);
    let mut data = [&normal[..end], &sampled[b..]].concat();
    data[end + 1] |= 4;
    let render = |bytes: &[u8]| {
        JpegXlDecoder::new_checked(bytes)
            .unwrap()
            .planar_frame(0)
            .unwrap()
            .remove(1)
    };
    let reference = render(&sampled);
    assert_ne!(reference.data()[0], reference.data()[31]);
    assert_eq!(render(&data), reference);
}

#[test]
fn strided_stills_ignore_padding_and_match_packed_bytes() {
    use dicos::{encode_jpeg_xl_strided as encode, img::Image};
    for channels in 1..=4 {
        let row = 7 * channels;
        let packed: Vec<u32> = (0..3 * row as u32).map(|i| i * 100_001).collect();
        let mut padded = packed
            .chunks_exact(row)
            .flat_map(|r| r.iter().copied().chain([u32::MAX; 3]))
            .collect::<Vec<_>>();
        padded.truncate(padded.len() - 3);
        let expected = match channels {
            1 => dicos::encode_jpeg_xl_gray(&Image::from_data(7, 3, packed).unwrap(), 24),
            2 => dicos::encode_jpeg_xl_gray_alpha(
                &Image::from_data(7, 3, packed.as_chunks::<2>().0.to_vec()).unwrap(),
                24,
            ),
            3 => dicos::encode_jpeg_xl_rgb(
                &Image::from_data(7, 3, packed.as_chunks::<3>().0.to_vec()).unwrap(),
                24,
            ),
            _ => dicos::encode_jpeg_xl_rgba(
                &Image::from_data(7, 3, packed.as_chunks::<4>().0.to_vec()).unwrap(),
                24,
            ),
        }
        .unwrap();
        assert_eq!(
            encode(&padded, 7, 3, channels, row + 3, 24).unwrap(),
            expected
        );
        padded.pop();
        assert!(encode(&padded, 7, 3, channels, row + 3, 24).is_err());
    }
    for (w, h, c, s) in [
        (0, 1, 1, 1),
        (1, 0, 1, 1),
        (1, 1, 0, 1),
        (1, 1, 5, 5),
        (2, 2, 3, 5),
        (1, 2, 1, usize::MAX),
        (1, 3, 1, usize::MAX),
    ] {
        assert!(encode(&[0u8; 16], w, h, c, s, 8).is_err());
    }
    assert!(encode(&[256u16], 1, 1, 1, 1, 8).is_err());
}

#[test]
fn singleton_crop_uses_oriented_per_channel_backgrounds() {
    use dicos::{
        JpegXlAnimation, JpegXlBitDepth, JpegXlBlend::*, JpegXlDecoder, JpegXlExtraChannel,
        JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let alpha = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    };
    let background = [GrayImage::new(8, 6, 11u32), GrayImage::new(4, 3, 22)];
    let mask = [GrayImage::new(8, 6, 33u32), GrayImage::new(4, 3, 44)];
    let strip = [
        GrayImage::from_data(2, 4, (100..108u32).collect()).unwrap(),
        GrayImage::new(1, 2, 50),
    ];
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let second = JpegXlLayer {
        planes: &mask,
        references: JpegXlReferences {
            save_as: 2,
            ..Default::default()
        },
        ..base
    };
    let crop = JpegXlLayer {
        planes: &strip,
        origin: (3, -1),
        extra_blends: &[Add],
        references: JpegXlReferences {
            source: 1,
            extra_sources: &[2],
            save_as: 0,
        },
        info: 1u32.into(),
        ..base
    };
    let mut data = timing
        .encode_layers((8, 6), &[base, second, crop], depth, &[alpha])
        .unwrap();
    // The writer places orientation at bit 44 after two explicit dimensions.
    let pos = data.windows(4).position(|s| s == b"jxlc").unwrap() + 9;
    assert_eq!(data[pos] & 0x78, 8);
    for o in 1..=8 {
        data[pos] = (data[pos] & !0x70) | ((o - 1) << 4);
        let decoder = JpegXlDecoder::new_checked(&data).unwrap();
        let rgba = decoder.rgba_frame(0).unwrap();
        for y in 0..6 {
            for x in 0..8 {
                let (u, v) = match o {
                    1 => (x, y),
                    2 => (7 - x, y),
                    3 => (7 - x, 5 - y),
                    4 => (x, 5 - y),
                    5 => (y, x),
                    6 => (5 - y, x),
                    7 => (5 - y, 7 - x),
                    8 => (y, 7 - x),
                    _ => unreachable!(),
                };
                let px = rgba.data()[(v * rgba.width() + u) as usize];
                let inside = (3..5).contains(&x) && y < 3;
                let gray = if inside { 102 + 2 * y + x - 3 } else { 11 };
                let opacity = if inside { 94. } else { 44. };
                assert!(
                    (px[0] * 255. - gray as f32).abs() < 1e-4,
                    "{o} {x} {y} {px:?}"
                );
                assert!((px[3] * 255. - opacity).abs() < 1e-4, "{o} {x} {y} {px:?}");
            }
        }
    }
}
