#![cfg(feature = "encode")]
use jpeg2k::{encode, encode_jpx, Jpeg2kOptions, JpxFile, JpxLayer};
use std::time::Duration;

// The first visible frame takes two draws. The temporary third draw
// obscures the left pixel, then the fourth restores the saved background.
fn animation() -> Vec<u8> {
    let streams = [51, 102, 153, 204].map(|value| {
        let mut data = Vec::new();
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 0;
        encode(&[value], 1, 1, &opts, &mut data).unwrap();
        data
    });
    let left = JpxLayer::new(&streams[0]);
    let mut middle = JpxLayer::new(&streams[1]);
    middle.offset = (1, 0);
    middle.duration = Some(Duration::from_millis(10));
    let mut temporary = JpxLayer::new(&streams[2]);
    temporary.persist = false;
    temporary.duration = Some(Duration::from_millis(20));
    let mut right = JpxLayer::new(&streams[3]);
    right.offset = (2, 0);
    right.duration = Some(Duration::from_millis(30));
    let mut last = JpxLayer::reuse(2);
    last.offset = (1, 0);
    last.duration = None;
    let mut bytes = Vec::new();
    encode_jpx(
        &[left, middle, temporary, right, last],
        3,
        1,
        Some(2),
        &mut bytes,
    )
    .unwrap();
    bytes
}

#[test]
fn selection_is_relative_to_the_next_visible_frame() {
    let bytes = animation();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation(bytes.len(), 5, Default::default())
        .unwrap()
        .unwrap();
    let first = frames.next().unwrap().unwrap();
    assert_eq!(first.pixels[2], [0; 4]);
    let third = frames.nth_frame(1).unwrap().unwrap();
    assert_eq!(third.start, Some(Duration::from_millis(30)));
    assert_eq!(third.duration, Some(Duration::from_millis(30)));
    assert_eq!(
        third.pixels,
        [51, 102, 204].map(|v| [v * 257, v * 257, v * 257, u16::MAX])
    );
    let last = frames.nth_frame(0).unwrap().unwrap();
    assert_eq!(last.start, Some(Duration::from_millis(60)));
    assert_eq!(last.duration, None);
    assert_eq!(
        last.pixels,
        [51, 153, 204].map(|v| [v * 257, v * 257, v * 257, u16::MAX])
    );
    assert!(frames.nth_frame(0).unwrap().is_none());
    assert!(frames.next().is_none());
}

#[test]
fn float_selection_composites_skipped_persistent_frames() {
    let bytes = animation();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation_f32(bytes.len(), 5, Default::default())
        .unwrap()
        .unwrap();
    let third = frames.nth_frame(2).unwrap().unwrap();
    assert_eq!(third.pixels, [0.2, 0.4, 0.8].map(|v| [v, v, v, 1.]));
    assert_eq!(third.start, Some(Duration::from_millis(30)));
    assert_eq!(
        frames.next().unwrap().unwrap().pixels[1],
        [0.6, 0.6, 0.6, 1.]
    );
    assert!(frames.nth_frame(0).unwrap().is_none());
}

#[test]
fn skipped_draws_consume_instruction_budget_and_stop_on_error() {
    let bytes = animation();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation(bytes.len(), 2, Default::default())
        .unwrap()
        .unwrap();
    let error = frames.nth_frame(3).unwrap_err();
    assert!(error.to_string().contains("instruction limit"));
    assert!(frames.next().is_none());
    assert!(frames.nth_frame(0).unwrap().is_none());
}

#[test]
fn skipped_codestream_failure_is_reported() {
    let mut bytes = animation();
    let first = bytes.windows(4).position(|v| v == b"jp2c").unwrap() + 4;
    bytes[first] = 0;
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation_f32(bytes.len(), 5, Default::default())
        .unwrap()
        .unwrap();
    assert!(frames.nth_frame(2).is_err());
    assert!(frames.next().is_none());
}

#[test]
fn past_end_selection_stops_without_repeating_the_presentation() {
    let bytes = animation();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut frames = file
        .animation(bytes.len(), 5, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(frames.repetitions(), Some(2));
    assert!(frames.nth_frame(usize::MAX).unwrap().is_none());
    assert!(frames.next().is_none());
}
