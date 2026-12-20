#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_rgba, encode_jpeg_xl_gray, img::Image, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend, JpegXlFrameIndex, JpegXlLayer,
};

const TIMING: JpegXlAnimation = JpegXlAnimation {
    ticks_per_second_numerator: 24,
    ticks_per_second_denominator: 1,
    loop_count: 0,
};

fn check_containers(boxed: &[u8], durations: [u32; 3]) {
    let start = boxed.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let raw = &boxed[start..];
    let mut fragmented = boxed[..start - 8].to_vec();
    let chunks = raw.chunks(13);
    let count = chunks.len();
    for (i, chunk) in chunks.enumerate() {
        let id = i as u32 | (u32::from(i + 1 == count) << 31);
        fragmented.extend(((chunk.len() + 12) as u32).to_be_bytes());
        fragmented.extend(b"jxlp");
        fragmented.extend(id.to_be_bytes());
        fragmented.extend(chunk);
    }

    assert_eq!(dicos::with_jpeg_xl_parts(boxed, 13).unwrap(), fragmented);
    let expected: Vec<_> = (0..3)
        .map(|i| decode_jpeg_xl_rgba(boxed, i).unwrap())
        .collect();
    assert!(expected.windows(2).all(|pair| pair[0] != pair[1]));
    for input in [raw, boxed, &fragmented] {
        let mut index = JpegXlFrameIndex::new(input).unwrap();
        assert_eq!(index.len(), 3);
        assert_eq!(index.animation(), Some(TIMING));
        assert!(!index.is_empty());
        assert_eq!(index.dimensions(), (13, 7));
        for (i, ticks) in durations.into_iter().enumerate() {
            assert_eq!(index.duration_ticks(i), Some(ticks));
            assert_eq!(index.frame_name(i), Some(""));
            assert!(index.file_offset(i).unwrap() < input.len() as u64);
            assert!(index.is_keyframe(i).is_some());
        }
        assert_eq!(index.file_offset(3), None);
        assert_eq!(index.duration_ticks(3), None);
        assert_eq!(index.frame_name(3), None);
        assert_eq!(index.is_keyframe(3), None);
        for i in [2, 0, 2, 2, 1, 0, 1] {
            assert_eq!(index.rgba_frame(i).unwrap(), expected[i]);
        }
        assert!(index.rgba_frame(3).is_err());
        assert!(index.rgba_frame(usize::MAX).is_err());
        assert_eq!(index.rgba_frame(2).unwrap(), expected[2]);
        assert!(JpegXlFrameIndex::new(&input[..input.len() - 1]).is_err());
    }
}

#[test]
fn seek_independent_frames() {
    let layer = |v| Image::new(13, 7, [v, 121u8, 175, 93]);
    let data = TIMING
        .encode_rgba(&[(&layer(23), 1), (&layer(109), 2), (&layer(251), 3)], 8)
        .unwrap();
    check_containers(&data, [1, 2, 3]);
}

#[test]
fn seek_across_hidden_and_saved_layers() {
    let background = [Image::new(13, 7, 50u32)];
    let patch = [Image::new(4, 3, 17u32)];
    let hidden = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let update = |x| JpegXlLayer {
        planes: &patch,
        origin: (x, 1),
        blend: JpegXlBlend::Add,
        info: 1u32.into(),
        ..hidden
    };
    let data = TIMING
        .encode_layers(
            (13, 7),
            &[hidden, update(1), update(3), update(7)],
            JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
            &[],
        )
        .unwrap();
    check_containers(&data, [1; 3]);
}

#[test]
fn still_can_be_read_repeatedly() {
    let bytes = encode_jpeg_xl_gray(&Image::new(11, 7, 317u16), 12).unwrap();
    let expected = decode_jpeg_xl_rgba(&bytes, 0).unwrap();
    let mut index = JpegXlFrameIndex::new(&bytes).unwrap();
    assert_eq!(index.len(), 1);
    assert_eq!(index.rgba_frame(0).unwrap(), expected);
    assert!(index.rgba_frame(1).is_err());
    assert_eq!(index.rgba_frame(0).unwrap(), expected);
    assert!(JpegXlFrameIndex::new(&[]).is_err());
}
