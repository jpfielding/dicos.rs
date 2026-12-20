#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

fn animation() -> Vec<u8> {
    let colors = 3;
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
        info: 1u32.into(),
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
    let container = timing
        .encode_layers((7, 19), &[base, top], depth, &extras)
        .unwrap();
    let start = container.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    container[start..].to_vec()
}

fn spline() -> Vec<u8> {
    let mut bits = Vec::new();
    let mut put = |n: usize, v: u8| bits.extend((0..n).map(|i| (v >> i) & 1));
    put(1, 0); // no LZ77
    put(3, 1); // one cluster
    put(1, 1); // prefix
    put(4, 0); // hybrid uint (0,0,0)
    put(1, 1);
    put(4, 2);
    put(2, 0); // alphabet size 5
    put(2, 1);
    put(2, 3); // simple prefix with four symbols
    for symbol in [0, 2, 3, 4] {
        put(3, symbol);
    }
    put(1, 0); // equal code lengths
    let mut write = |v: u8| match v {
        0 => put(2, 0),
        2..=3 => {
            put(2, 2);
            put(1, v - 2);
        }
        4..=7 => {
            put(2, 1);
            put(2, v - 4);
        }
        8..=15 => {
            put(2, 3);
            put(3, v - 8);
        }
        _ => unreachable!(),
    };
    // One spline through (2,2), (4,6), (2,10), using second differences.
    for v in [0, 2, 2, 0, 2, 4, 8, 7, 0] {
        write(v);
    }
    for dc in [8, 8, 8, 6] {
        write(dc);
        write(2); // Vary the color and width along the path.
        write(2);
        for _ in 3..32 {
            write(0);
        }
    }
    assert_eq!(bits.len() % 8, 0);
    bits.chunks_exact(8)
        .map(|c| c.iter().rev().fold(0, |a, b| a * 2 + b))
        .collect()
}

#[test]
fn spline_precedes_alpha_over() {
    check_spline(false);
    check_spline(true);
}

fn check_spline(noise: bool) {
    let mut bytes = animation();
    let plain = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let start = image.frame_offset(1).unwrap();
    let header = u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap());
    // Flags 16 and 17 use different U64 encodings. Shift the fields
    // following the original flags, excluding alignment and TOC bytes.
    let fields = header & 0x0fff_ffff_ffc0;
    let mut payload = spline();
    let (shifted, size) = if noise {
        // Noise strengths follow the spline data in LFGlobal.
        payload.extend([0x55; 10]);
        ((fields << 8) | 0x28, 7)
    } else {
        ((fields << 4) | 0x3d8, 6)
    };
    let len = bytes.len() - start - 8 + payload.len();
    assert!(len < 1024);
    bytes.splice(
        start..start + 8,
        shifted.to_le_bytes()[..size]
            .iter()
            .copied()
            .chain(((len as u16) << 2).to_le_bytes())
            .chain(payload),
    );
    #[cfg(feature = "jpeg-xl-reference")]
    let reference = dicos::decode_jpeg_xl_rgba(&bytes, 1).unwrap();
    let actual = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .rgba_frame(1)
        .unwrap();
    assert!(plain
        .data()
        .iter()
        .zip(actual.data())
        .any(|(a, b)| (a[1] - b[1]).abs() > 0.01));
    #[cfg(feature = "jpeg-xl-reference")]
    for (i, (p, q)) in actual.data().iter().zip(reference.data()).enumerate() {
        for (a, b) in p.iter().zip(q) {
            assert!((a - b).abs() < 1e-5, "pixel {i} {a} != {b}");
        }
    }
}
