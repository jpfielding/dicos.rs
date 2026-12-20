#![cfg(feature = "encode")]
use jpegls::{
    decode_image, encode_image, ColorTransform, EncodeOptions, InterleaveMode, LiftingStep,
    LiftingTransform, PlanarEncoder, ScanSpec,
};

fn lifting() -> LiftingTransform {
    LiftingTransform {
        maximum: 255,
        steps: [
            (2, true, 2, vec![1, 1]),
            (1, false, 0, vec![1, 0]),
            (3, false, 0, vec![1, 0]),
        ]
        .map(|(component, centered, shift, weights)| LiftingStep {
            component,
            centered,
            shift,
            weights,
        })
        .into(),
    }
}

#[test]
fn transformed_scans_preserve_frame_order() {
    use ColorTransform::{Hp1, Hp2, Hp3};
    use InterleaveMode::{Line, Planar, Sample};
    for transform in [Hp1, Hp2, Hp3, ColorTransform::None] {
        if transform == ColorTransform::None && !cfg!(feature = "part2") {
            continue;
        }
        for layout in [
            vec![(vec![2], Planar), (vec![0], Planar), (vec![1], Planar)],
            vec![(vec![1, 2], Line), (vec![0], Planar)],
            vec![(vec![0, 1, 2], Line)],
            vec![(vec![2, 1, 0], Sample)],
        ] {
            if transform != ColorTransform::None && layout.len() > 1 {
                continue;
            }
            let mut opts = EncodeOptions::default();
            opts.color_transform = transform;
            let bits = if transform == ColorTransform::None {
                opts.lifting_transform = Some(lifting());
                8
            } else {
                16
            };
            opts.precision = Some(bits);
            opts.restart_interval_rows = 2;
            opts.scans = layout
                .into_iter()
                .map(|(components, interleave_mode)| ScanSpec {
                    components,
                    interleave_mode,
                    near: 0,
                    point_transform: 0,
                })
                .collect();
            let pixels: Vec<u16> = (0..105u32)
                .map(|n| (n * 3917 % (1 << bits)) as u16)
                .collect();
            let mut expected = vec![];
            encode_image(&pixels, 7, 5, 3, &opts, &mut expected).unwrap();
            assert_eq!(decode_image(&expected).unwrap().samples, pixels);
            let mut actual = vec![];
            let mut encoder = PlanarEncoder::new(7, 5, 3, &opts, &mut actual).unwrap();
            for scan in &opts.scans {
                let samples: Vec<_> = scan
                    .components
                    .iter()
                    .flat_map(|&c| pixels[c * 35..c * 35 + 35].iter().copied())
                    .collect();
                assert!(encoder.encode_scan(&samples[1..]).is_err());
                if scan.components.len() == 1 {
                    encoder.encode_plane(&samples).unwrap();
                } else {
                    encoder.encode_scan(&samples).unwrap();
                }
            }
            encoder.finish().unwrap();
            assert_eq!(actual, expected, "{transform:?} {:?}", opts.scans);
        }
    }
}

#[test]
#[cfg(feature = "part2")]
fn incomplete_color_transform_cannot_finish() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.lifting_transform = Some(lifting());
    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new(2, 2, 3, &opts, &mut output).unwrap();
    encoder.encode_plane(&[1; 4]).unwrap();
    assert!(encoder.finish().is_err());
}

#[test]
fn invalid_transforms_rejected_without_output() {
    for (hp, lift, near) in [
        (ColorTransform::Hp2, None, 1),
        (ColorTransform::Hp3, Some(lifting()), 0),
    ] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.color_transform = hp;
        opts.lifting_transform = lift;
        opts.near = near;
        opts.interleave_mode = InterleaveMode::Line;
        let mut output = Vec::new();
        let result = PlanarEncoder::new(2, 2, 3, &opts, &mut output).and_then(|mut encoder| {
            encoder.encode_scan(&[1; 12])?;
            encoder.finish()
        });
        assert!(result.is_err());
        assert!(output.is_empty());
    }
}

#[test]
fn hp_requires_interleaved_scans() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.color_transform = ColorTransform::Hp1;
    let mut output = Vec::new();
    let result = PlanarEncoder::new(2, 2, 3, &opts, &mut output).and_then(|mut encoder| {
        for _ in 0..3 {
            encoder.encode_plane(&[1; 4])?;
        }
        encoder.finish()
    });
    assert!(result.is_err());
    assert!(output.is_empty());
}
