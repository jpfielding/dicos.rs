#![cfg(feature = "jpeg-xl")]
use dicos::{img::Image, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlRegion};

fn compare<T: Copy + PartialEq + std::fmt::Debug>(
    full: &Image<T>,
    tile: &Image<T>,
    r: JpegXlRegion,
) {
    assert_eq!((tile.width(), tile.height()), (r.width, r.height));
    for y in 0..r.height {
        assert_eq!(
            tile.row(y),
            &full.row(y + r.y)[r.x as usize..(r.x + r.width) as usize]
        );
    }
}

fn check(data: &[u8]) {
    let mut d = JpegXlDecoder::new_checked(data).unwrap();
    let (w, h) = d.dimensions();
    let rgba = d.rgba_frame(0).unwrap();
    let planes = d.planar_frame(0).unwrap();
    for r in [
        JpegXlRegion {
            x: 1,
            y: 2,
            width: w - 2,
            height: h - 3,
        },
        JpegXlRegion {
            x: w - 1,
            y: h - 1,
            width: 1,
            height: 1,
        },
    ] {
        let tile = d.rgba_region(0, r).unwrap();
        compare(&rgba, &tile, r);
        let stride = r.width as usize + 2;
        let mut output = vec![[42.; 4]; r.destination_len(stride).unwrap()];
        d.rgba_region_into(0, r, &mut output, stride).unwrap();
        for (y, row) in output.chunks(stride).enumerate() {
            let (pixels, padding) = row.split_at(r.width as usize);
            assert_eq!(pixels, tile.row(y as u32));
            assert!(padding.iter().all(|p| *p == [42.; 4]));
        }
        let cropped = d.planar_region(0, r).unwrap();
        assert_eq!(planes.len(), cropped.len());
        for (full, tile) in planes.iter().zip(cropped) {
            compare(full, &tile, r);
        }
        assert!(d.planar_region(d.frame_count(), r).is_err());
        assert!(d.rgba_region(0, JpegXlRegion { x: u32::MAX, ..r }).is_err());
        assert!(d.planar_region(0, JpegXlRegion { width: 0, ..r }).is_err());
    }
    assert_eq!(d.rgba_frame(0).unwrap(), rgba);
}

#[test]
fn rgba_crop() {
    let image = Image::from_data(
        41,
        31,
        (0..41 * 31)
            .map(|i| [1, 3, 5, 7].map(|k| (i * k) as u8))
            .collect(),
    )
    .unwrap();
    check(&dicos::encode_jpeg_xl_rgba(&image, 8).unwrap());
}

#[test]
fn oriented_crop() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 1,
        ticks_per_second_denominator: 1,
        loop_count: 1,
    };
    let planes = [Image::from_data(17, 9, (0..153u32).collect()).unwrap()];
    let mut data = timing
        .encode_planar_with_metadata(
            &[(&planes, 1)],
            JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
            &[],
        )
        .unwrap();
    // A timed frame with explicit dimensions places orientation at bit 44.
    let pos = data.windows(4).position(|s| s == b"jxlc").unwrap() + 9;
    for orientation in 0..8 {
        data[pos] = (data[pos] & !0x70) | (orientation << 4);
        check(&data);
    }
}

#[test]
#[ignore = "requires PYDICOM_FIXTURES JPEG XL conformance images"]
fn conformance_regions() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap()).join("jxl");
    for name in [
        "alpha_triangles",
        "animation_spline",
        "spot",
        "delta_palette",
        "bicycles",
    ] {
        eprintln!("{name}");
        check(&std::fs::read(root.join(format!("{name}.jxl"))).unwrap());
    }
}

#[test]
fn integer_regions_preserve_padding_and_check_capacity_before_writing() {
    let image = Image::from_data(
        3,
        2,
        vec![
            [0u8; 4],
            [1, 2, 3, 4],
            [255, 0, 127, 255],
            [0; 4],
            [17, 31, 63, 128],
            [254, 253, 252, 251],
        ],
    )
    .unwrap();
    let data = dicos::encode_jpeg_xl_rgba(&image, 8).unwrap();
    let mut decoder = JpegXlDecoder::new_checked(&data).unwrap();
    let region = JpegXlRegion {
        x: 1,
        y: 0,
        width: 2,
        height: 2,
    };
    let mut bytes = [[42; 4]; 5];
    for stride in [0, 1, 4, usize::MAX] {
        assert!(decoder
            .rgba8_region_into(0, region, &mut bytes, stride)
            .is_err());
        assert_eq!(bytes, [[42; 4]; 5]);
    }
    decoder.rgba8_region_into(0, region, &mut bytes, 3).unwrap();
    let mut words = [[42; 4]; 5];
    decoder
        .rgba16_region_into(0, region, &mut words, 3)
        .unwrap();
    for i in [0, 1, 3, 4] {
        assert_eq!(bytes[i], image.data()[i + 1]);
        assert_eq!(words[i], bytes[i].map(|v| u16::from(v) * 257));
    }
    assert_eq!(bytes[2], [42; 4]);
    assert_eq!(words[2], [42; 4]);
}

#[test]
fn destination_len_checks_layout() {
    let region = JpegXlRegion {
        x: 0,
        y: 0,
        width: 3,
        height: 2,
    };
    assert_eq!(region.destination_len(5).unwrap(), 8);
    assert!(region.destination_len(2).is_err());
    assert!(region.destination_len(usize::MAX).is_err());
    assert!(JpegXlRegion {
        height: 0,
        ..region
    }
    .destination_len(5)
    .is_err());
    assert!(JpegXlRegion { width: 0, ..region }
        .destination_len(5)
        .is_err());
    assert_eq!(
        JpegXlRegion {
            height: 1,
            ..region
        }
        .destination_len(usize::MAX)
        .unwrap(),
        3
    );
}
