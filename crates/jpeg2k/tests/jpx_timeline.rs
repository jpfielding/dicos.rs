#![cfg(feature = "encode")]
use jpeg2k::{encode_gray64, encode_jpx, Jpeg2kOptions, JpxFile, JpxLayer, JpxOrientation};
use std::time::Duration;

fn composition() -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    let mut stream = vec![];
    encode_gray64(&[1, 2, 3, 4, 5, 6], 3, 2, &options, &mut stream).unwrap();

    let mut base = JpxLayer::new(&stream);
    base.crop = Some((1, 0, 2, 1));
    base.orientation = JpxOrientation::Rotate90;
    base.offset = (2, 1);
    base.size = Some((2, 4));
    let mut overlay = JpxLayer::new(&stream);
    overlay.duration = Some(Duration::from_millis(12));
    overlay.persist = false;
    let mut pause = JpxLayer::reuse(0);
    pause.duration = None;
    pause.offset = (1, 2);
    let mut still = JpxLayer::reuse(2);
    still.orientation = JpxOrientation::Transverse;

    let mut bytes = vec![];
    encode_jpx(&[base, overlay, pause, still], 6, 5, Some(0), &mut bytes).unwrap();
    bytes
}

#[test]
fn grouped_draws_reuse_and_indefinite_pause_match_playback() {
    let bytes = composition();
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(file.layer_count(), 2);
    let frames = file
        .animation(0, 4, Default::default())
        .unwrap()
        .unwrap()
        .into_timeline()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let [first, pause, still] = frames.as_slice() else {
        panic!("expected three display updates")
    };
    assert_eq!(first.start, Some(Duration::ZERO));
    assert_eq!(first.duration, Some(Duration::from_millis(12)));
    // The final instruction controls persistence of the whole frame.
    assert!(!first.persist);
    let [base, overlay] = first.instructions.as_slice() else {
        panic!("expected two draws")
    };
    assert_eq!(base.layer, 0);
    assert_eq!(base.offset, (2, 1));
    assert_eq!(base.size, Some((2, 4)));
    assert_eq!(base.crop, Some((1, 0, 2, 1)));
    assert_eq!(base.orientation, JpxOrientation::Rotate90);
    assert_eq!(overlay.layer, 1);
    assert_eq!(overlay.orientation, JpxOrientation::Identity);

    assert_eq!(pause.start, first.duration);
    assert_eq!(pause.duration, None);
    assert!(pause.persist);
    let [draw] = pause.instructions.as_slice() else {
        panic!("expected one draw")
    };
    assert_eq!(draw.layer, 0);
    assert_eq!(draw.offset, (1, 2));
    assert_eq!(draw.size, Some((3, 2)));
    assert_eq!(draw.crop, None);

    assert_eq!(still.start, None);
    assert_eq!(still.duration, Some(Duration::ZERO));
    let [last] = still.instructions.as_slice() else {
        panic!("expected one draw")
    };
    assert_eq!(last.layer, 0);
    assert_eq!(last.orientation, JpxOrientation::Transverse);
    assert_eq!(last.size, Some((2, 3)));

    let mut playback = file
        .animation(bytes.len(), 4, Default::default())
        .unwrap()
        .unwrap();
    for info in frames {
        let rendered = playback.next().unwrap().unwrap();
        assert_eq!(
            (info.start, info.duration),
            (rendered.start, rendered.duration)
        );
    }
    assert!(playback.next().is_none());
}

#[test]
fn inspection_continues_after_rendered_frame() {
    let bytes = composition();
    let file = JpxFile::parse(&bytes).unwrap();
    let mut playback = file
        .animation(bytes.len(), 3, Default::default())
        .unwrap()
        .unwrap();
    let first = playback.next().unwrap().unwrap();
    let mut remaining = playback.into_timeline();
    let pause = remaining.next().unwrap().unwrap();
    assert_eq!(pause.start, first.duration);
    assert_eq!(pause.duration, None);
    assert_eq!(pause.instructions[0].layer, 0);
    // Switching to metadata does not replenish the instruction budget.
    assert!(remaining.next().unwrap().is_err());
    assert!(remaining.next().is_none());
}

#[test]
fn inspection_does_not_decode_codestreams() {
    let mut bytes = composition();
    // Preserve the boxes and SOC, invalidate the first codestream's SIZ.
    let start = bytes.windows(4).position(|tag| tag == b"jp2c").unwrap() + 4;
    assert_eq!(&bytes[start..start + 4], &[0xff, 0x4f, 0xff, 0x51]);
    bytes[start + 3] = 0;
    let file = JpxFile::parse(&bytes).unwrap();
    let animation = || {
        file.animation_f32(bytes.len(), 4, Default::default())
            .unwrap()
            .unwrap()
    };
    assert!(animation().next().unwrap().is_err());
    let updates = animation()
        .into_timeline()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(updates.len(), 3);
    assert_eq!(updates[0].instructions.len(), 2);
}

#[test]
fn instruction_limit_counts_grouped_draws_and_reuse() {
    let bytes = composition();
    let file = JpxFile::parse(&bytes).unwrap();
    for (budget, complete) in [(0, 0), (1, 0), (2, 1), (3, 2)] {
        let mut timeline = file
            .animation(0, budget, Default::default())
            .unwrap()
            .unwrap()
            .into_timeline();
        for _ in 0..complete {
            timeline.next().unwrap().unwrap();
        }
        let err = timeline.next().unwrap().unwrap_err();
        assert!(err.to_string().contains("instruction limit"));
        assert!(timeline.next().is_none());
    }
}
