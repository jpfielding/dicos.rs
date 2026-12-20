#![cfg(feature = "jpeg-xl")]

use dicos::{
    img::Image, JpegXlAnimation, JpegXlBitDepth, JpegXlDecoder, JpegXlFrameInfo,
    JpegXlModularOptions,
};

const DEPTH: JpegXlBitDepth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
const TIMING: JpegXlAnimation = JpegXlAnimation {
    ticks_per_second_numerator: 25,
    ticks_per_second_denominator: 1,
    loop_count: 3,
};
const SIZE: (u32, u32) = (49, 35);

fn rgb(factor: u32) -> [Image<u32>; 3] {
    let w = SIZE.0.div_ceil(factor);
    let h = SIZE.1.div_ceil(factor);
    [11, 23, 47].map(|step| {
        Image::from_data(
            w,
            h,
            (0..w * h).map(|i| (step * i + factor) % 256).collect(),
        )
        .unwrap()
    })
}

#[test]
fn mixed_frame_grids_match_stills() {
    let factors = [4, 1, 8, 2];
    let samples = factors.map(rgb);
    let frames = factors
        .iter()
        .enumerate()
        .map(|(i, &factor)| {
            let info = JpegXlFrameInfo {
                name: "frame",
                duration_ticks: i as u32 + 1,
                timecode: i as u32 + 10,
            };
            (&samples[i][..], info, factor)
        })
        .collect::<Vec<_>>();
    let options = JpegXlModularOptions::default();
    let data = options
        .encode_animation_resampled(TIMING, SIZE, &frames, DEPTH, &[])
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.dimensions(), SIZE);
    assert_eq!(decoder.animation(), Some(TIMING));
    assert_eq!(decoder.frame_count(), frames.len());
    #[cfg(feature = "jpeg-xl-reference")]
    let peer = dicos::decode_jpeg_xl_frames(&data, 0..frames.len()).unwrap();
    for (index, &(planes, info, factor)) in frames.iter().enumerate() {
        assert_eq!(decoder.frame_info(index), Some(info));
        let actual = decoder.rgba_frame(index).unwrap();
        assert_eq!((actual.width(), actual.height()), SIZE);
        let still = options
            .encode_resampled(SIZE, factor, planes, DEPTH, &[])
            .unwrap();
        let expected = JpegXlDecoder::new_checked(&still)
            .unwrap()
            .rgba_frame(0)
            .unwrap();
        assert_eq!(actual.data(), expected.data());
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let reference = &peer[index].rgba;
            assert_eq!((reference.width(), reference.height()), SIZE);
            for (a, b) in actual.data().iter().zip(reference.data()) {
                for c in 0..4 {
                    assert!((a[c] - b[c]).abs() < 1e-5, "frame {index}: {a:?} vs {b:?}");
                }
            }
        }
    }
}

#[test]
fn unit_factors_preserve_bytes() {
    let planes = rgb(1);
    let options = JpegXlModularOptions::default();
    let normal = [1, 2].map(|ticks| (&planes[..], JpegXlFrameInfo::from(ticks)));
    let scaled = normal.map(|(planes, info)| (planes, info, 1));
    assert_eq!(
        options
            .encode_animation_nearest(TIMING, SIZE, &scaled, DEPTH, &[])
            .unwrap(),
        options
            .encode_animation(TIMING, &normal, DEPTH, &[])
            .unwrap()
    );
    assert_eq!(
        options
            .encode_animation(TIMING, &normal, DEPTH, &[])
            .unwrap(),
        options
            .encode_animation_resampled(TIMING, SIZE, &scaled, DEPTH, &[])
            .unwrap()
    );
}

#[test]
fn validate_every_frame_before_reading_samples() {
    let first = rgb(2);
    let second = rgb(4);
    for factor in [0, 1, 2, 3, 8, 16, u32::MAX] {
        let frames = [(&first[..], 1.into(), 2), (&second[..], 1.into(), factor)];
        assert!(JpegXlModularOptions::default()
            .encode_animation_resampled(TIMING, SIZE, &frames, DEPTH, &[])
            .is_err());
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn nearest_preserves_full_resolution_preview() {
    let preview = rgb(4);
    let options = JpegXlModularOptions {
        preview: Some(&preview),
        ..Default::default()
    };
    let first = rgb(8);
    let second = rgb(2);
    let frames = [(&first[..], 1.into(), 8), (&second[..], 2.into(), 2)];
    let bytes = options
        .encode_animation_nearest(TIMING, SIZE, &frames, DEPTH, &[])
        .unwrap();
    let decoded = dicos::decode_jpeg_xl_preview(&bytes).unwrap().unwrap();
    assert_eq!((decoded.width(), decoded.height()), (13, 9));
    for (i, pixel) in decoded.data().iter().enumerate() {
        for c in 0..3 {
            assert_eq!((pixel[c] * 255.).round() as u32, preview[c].data()[i]);
        }
    }
}
