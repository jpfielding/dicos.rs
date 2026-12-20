use jpeg2k::{ComponentPlane, PlanarImage};

fn mixed() -> PlanarImage {
    PlanarImage {
        width: 7,
        height: 4,
        origin: (4, 3),
        components: vec![
            ComponentPlane {
                width: 2,
                height: 2,
                precision: 10,
                signed: true,
                sampling: (3, 2),
                samples: vec![0xffff, 2, 3, 0xfe00],
            },
            ComponentPlane {
                width: 7,
                height: 4,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: (0..28).collect(),
            },
        ],
    }
}

#[test]
fn signed_offset_grid_and_clipped_edges() {
    let mut image = mixed();
    let mut expected = image.clone();
    let plane = &mut expected.components[0];
    plane.sampling = (1, 1);
    plane.width = 7;
    plane.height = 4;
    // Source coordinates are (6,4), (9,4), (6,6) and (9,6).
    plane.samples = [
        [0; 7],
        [0, 0, 0xffff, 0xffff, 0xffff, 2, 2],
        [0, 0, 0xffff, 0xffff, 0xffff, 2, 2],
        [0, 0, 3, 3, 3, 0xfe00, 0xfe00],
    ]
    .concat();
    image.upsample(56).unwrap();
    assert_eq!(image, expected);
    image.upsample(56).unwrap();
    assert_eq!(image, expected);
}

fn wide<S>(precision: u8, samples: Vec<S>) -> PlanarImage<S> {
    PlanarImage {
        width: 3,
        height: 1,
        origin: (2, 0),
        components: vec![ComponentPlane {
            width: 2,
            height: 1,
            precision,
            signed: false,
            sampling: (2, 1),
            samples,
        }],
    }
}

#[test]
fn wide_words_are_replicated_without_scaling() {
    let mut image = wide(32, vec![u32::MAX, 1]);
    image.upsample(3).unwrap();
    assert_eq!(image.components[0].samples, [u32::MAX, u32::MAX, 1]);
    let max = (1u64 << 38) - 1;
    let mut image = wide(38, vec![max, 2]);
    image.upsample(3).unwrap();
    assert_eq!(image.components[0].samples, [max, max, 2]);
}

#[test]
fn invalid_inputs_leave_every_plane_untouched() {
    let reject = |mut image: PlanarImage, limit| {
        let before = image.clone();
        assert!(image.upsample(limit).is_err());
        assert_eq!(image, before);
    };
    reject(mixed(), 55);
    for sampling in [(0, 1), (1, 0), (1, 2), (2, 1)] {
        let mut image = mixed();
        image.components[1].sampling = sampling;
        reject(image, usize::MAX);
    }
    for len in [27, 29] {
        let mut image = mixed();
        image.components[1].samples.resize(len, 0);
        reject(image, usize::MAX);
    }
    let mut image = mixed();
    image.origin.0 = u32::MAX - 2;
    reject(image, usize::MAX);
}

#[test]
fn replication_matches_grid_lookup_including_empty_edge_planes() {
    for step in [1u8, 2, 3, 4, 7, 255] {
        let d = u32::from(step);
        for start in [0, 1, 2, 7, 255, u32::MAX - 9] {
            let width = (start + 9).div_ceil(d) - start.div_ceil(d);
            let height = (start + 5).div_ceil(d) - start.div_ceil(d);
            let plane = ComponentPlane {
                width,
                height,
                precision: 8,
                signed: false,
                sampling: (step, step),
                samples: (1..=width * height).map(|v| v as u16).collect(),
            };
            let mut image = PlanarImage {
                width: 9,
                height: 5,
                origin: (start, start),
                components: vec![plane.clone()],
            };
            image.upsample(45).unwrap();
            for i in 0..45 {
                let expected = plane
                    .sample_at(image.origin, i % 9, i / 9)
                    .copied()
                    .unwrap_or_default();
                assert_eq!(image.components[0].samples[i as usize], expected);
            }
        }
    }
}

#[test]
fn expand_gray_preserves_signed_sampling_and_extra_planes() {
    let original = mixed();
    let mut image = original.clone();
    assert!(image.expand_gray_to_rgb(39).is_err());
    assert_eq!(image, original);
    image.expand_gray_to_rgb(40).unwrap();
    assert_eq!(image.origin, original.origin);
    assert_eq!(image.components.len(), 4);
    for plane in &image.components[..3] {
        assert_eq!(plane, &original.components[0]);
    }
    assert_eq!(image.components[3], original.components[1]);
    let mut malformed = original;
    malformed.components[1].samples.pop();
    assert!(malformed.expand_gray_to_rgb(40).is_err());
}
