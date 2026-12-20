#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

fn animation(duration: u32, hidden: bool, colors: usize) -> Vec<u8> {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let mut bg = vec![GrayImage::new(7, 19, 32u32); colors];
    bg.push(GrayImage::new(1, 3, 255));
    let mut fg: Vec<_> = (0..colors)
        .map(|c| {
            let samples = (0..7 * 19u32)
                .map(|i| 80 + c as u32 * 28 + (i * (17 + c as u32) + i * i * 3) % 11)
                .collect();
            GrayImage::from_data(7, 19, samples).unwrap()
        })
        .collect();
    fg.push(GrayImage::from_data(1, 3, vec![127, 219, 165]).unwrap());
    let base = JpegXlLayer {
        planes: &bg,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: duration.into(),
    };
    let top = JpegXlLayer {
        planes: &fg,
        blend: Over {
            alpha: 0,
            clamp: true,
        },
        info: 1u32.into(),
        ..base
    };
    let mut layers = vec![base];
    if hidden {
        layers.push(JpegXlLayer {
            info: 0u32.into(),
            ..top
        });
    }
    layers.push(top);
    let container = timing
        .encode_layers((7, 19), &layers, depth, &extras)
        .unwrap();
    let start = container.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    container[start..].to_vec()
}

// The Over frame has a 44-bit header and one small TOC entry.
// A hidden update also writes two bits for the saved reference slot.
fn add_noise(mut bytes: Vec<u8>) -> Vec<u8> {
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let start = image.frame_offset(1).unwrap();
    let header = u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
    assert_eq!(header & 63, 8);
    let noisy = (header & 0xffff_ffff_ffc0) << 4 | 0x18;
    let end = image.frame_offset(2).unwrap_or(bytes.len());
    let len = end - start - 8;
    let size = if image.frame_offset(2).is_some() {
        7
    } else {
        6
    };
    bytes.splice(
        start..start + 6,
        noisy.to_le_bytes()[..size].iter().copied(),
    );
    let toc = start + size;
    assert!(len + 10 < 1024);
    assert_eq!(&bytes[toc..toc + 2], &((len as u16) << 2).to_le_bytes());
    bytes[toc..toc + 2].copy_from_slice(&(((len + 10) as u16) << 2).to_le_bytes());
    // Eight 10-bit noise strengths at the beginning of LFGlobal.
    let lut = (0..8).fold(0u128, |bits, i| bits | ((128u128 + i * 77) << (10 * i)));
    bytes.splice(toc + 2..toc + 2, lut.to_le_bytes()[..10].iter().copied());
    bytes
}

#[test]
fn noise_precedes_over_with_singleton_alpha() {
    check_noise(3);
}

#[test]
fn grayscale_noise_precedes_over_with_singleton_alpha() {
    check_noise(1);
}

fn check_noise(colors: usize) {
    for (index, hidden) in [(0, false), (1, false), (0, true), (1, true)] {
        let input = animation(index as u32, hidden, colors);
        let plain = JpegXlDecoder::new_checked(&input)
            .unwrap()
            .rgba_frame(index)
            .unwrap();
        let bytes = add_noise(input);
        let image = jxl_oxide::JxlImage::builder()
            .read(bytes.as_slice())
            .unwrap();
        assert!(image.frame(1).unwrap().header().flags.noise());
        #[cfg(feature = "jpeg-xl-reference")]
        let reference = reference(&bytes, index, colors);
        let actual = JpegXlDecoder::new_checked(&bytes)
            .unwrap()
            .rgba_frame(index)
            .unwrap();
        assert!(actual
            .data()
            .iter()
            .zip(plain.data())
            .any(|(a, b)| (a[0] - b[0]).abs() > 1e-4));
        #[cfg(feature = "jpeg-xl-reference")]
        for (i, p) in actual.data().iter().enumerate() {
            for (a, b) in p.iter().zip(reference[i]) {
                assert!((a - b).abs() < 1e-5, "frame {index}, pixel {i}: {a} != {b}");
            }
        }
    }
}

// Ask for native gray + alpha explicitly. jxl-rs 0.8.0's RGBA request
// exposes three different noise lanes even for an encoded gray image.
#[cfg(feature = "jpeg-xl-reference")]
fn reference(mut data: &[u8], index: usize, colors: usize) -> Vec<[f32; 4]> {
    use jxl::api::{
        Event, JxlColorType, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlPixelFormat,
        ProfileLevel,
    };
    let mut options = JxlDecoderOptions::default();
    options.max_profile_level = ProfileLevel::Main10;
    let mut decoder = JxlDecoder::new(options);
    assert_eq!(
        decoder.process(&mut data, None, None).unwrap(),
        Event::BasicInfo
    );
    let (w, h) = decoder.basic_info().unwrap().size;
    let mut format = JxlPixelFormat::rgba_f32(1);
    if colors == 1 {
        format.color_type = JxlColorType::GrayscaleAlpha;
    }
    decoder.set_pixel_format(format).unwrap();
    let stride = w * (colors + 1);
    let mut samples = vec![0f32; stride * h];
    let mut buffers = [JxlOutputBuffer::new(
        bytemuck::cast_slice_mut(&mut samples),
        h,
        stride * 4,
    )];
    let mut displayed = 0;
    loop {
        match decoder
            .process(&mut data, Some(&mut buffers), None)
            .unwrap()
        {
            Event::FrameHeader => (),
            Event::FrameComplete { .. } if displayed == index => break,
            Event::FrameComplete {
                has_more_frames: true,
            } => displayed += 1,
            _ => panic!("missing frame"),
        }
    }
    samples
        .chunks_exact(colors + 1)
        .map(|p| match *p {
            [g, a] => [g, g, g, a],
            [r, g, b, a] => [r, g, b, a],
            _ => unreachable!(),
        })
        .collect()
}
