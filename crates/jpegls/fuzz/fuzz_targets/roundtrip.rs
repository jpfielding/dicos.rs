#![no_main]

//! Fuzz target: `encode_image` → `decode_image` round-trips.
//!
//! The input is interpreted as an image description
//! ([`jpegls_fuzz::ImageSpec`]), so every input is a valid encode request.
//! The encoder must accept the request, the decoder must accept the encoder's
//! output, the geometry must survive, and every sample must come back exactly
//! (lossless) or within ±NEAR (near-lossless). Anything else is a finding.

use jpegls_fuzz::{assert_within_near, ImageSpec};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some(spec) = ImageSpec::from_bytes(data) else {
        return;
    };
    let stream = spec.encode();

    let img = jpegls::decode_image(&stream).expect("decode_image rejected encode_image output");
    assert_eq!(
        (
            img.width,
            img.height,
            img.components,
            img.bits_per_sample,
            img.near
        ),
        (
            spec.width,
            spec.height,
            spec.components,
            spec.precision,
            spec.near
        ),
        "frame metadata did not survive the round-trip"
    );
    assert_eq!(img.interleave_mode, spec.interleave_mode as u8);
    assert_within_near(&img.samples, &spec.samples, spec.near);

    // Mix scan layouts and error bounds independently of frame order.
    if spec.components >= 3 {
        use jpegls::{InterleaveMode::*, ScanSpec};
        let mut opts = spec.encode_options();
        let mut order: Vec<_> = (0..usize::from(spec.components)).rev().collect();
        order.rotate_left(usize::from(data[1] % spec.components));
        for (i, ids) in order.chunks(2 + usize::from(data[2] % 3)).enumerate() {
            opts.scans.push(ScanSpec {
                point_transform: data[(i + 3) % data.len()] & 15,
                components: ids.to_vec(),
                interleave_mode: match (ids.len(), (i + usize::from(data[0])) % 2) {
                    (1, _) => Planar,
                    (_, 0) => Line,
                    _ => Sample,
                },
                near: if i == 0 { 0 } else { spec.near },
            });
        }
        let mut data = Vec::new();
        jpegls::encode_image(
            &spec.samples,
            spec.width,
            spec.height,
            spec.components,
            &opts,
            &mut data,
        )
        .unwrap();
        let decoded = jpegls::decode_sampled_image(&data).unwrap();
        assert_eq!(decoded.scans, opts.scans);
        assert_eq!(decoded.near, opts.max_near());
        let area = (spec.width * spec.height) as usize;
        for scan in decoded.scans {
            let bound = scan.max_error();
            for c in scan.components {
                let range = c * area..(c + 1) * area;
                for (&out, &input) in decoded.samples[range.clone()]
                    .iter()
                    .zip(&spec.samples[range])
                {
                    assert!(input.abs_diff(out) <= bound);
                    assert!(u32::from(out) < (1 << spec.precision));
                }
            }
        }
    }

    // Exercise native plane sizes, partial MCU rows and preset resets together.
    if spec.interleave_mode != jpegls::InterleaveMode::Sample {
        let factors: Vec<_> = data
            .iter()
            .cycle()
            .take(usize::from(spec.components))
            .map(|&b| (1 + (b & 3), 1 + ((b >> 2) & 3)))
            .collect();
        let max_h = factors.iter().map(|f| f.0).max().unwrap();
        let max_v = factors.iter().map(|f| f.1).max().unwrap();
        let count: usize = factors
            .iter()
            .map(|&(h, v)| {
                let width = (spec.width * u32::from(h)).div_ceil(u32::from(max_h));
                let height = (spec.height * u32::from(v)).div_ceil(u32::from(max_v));
                (width * height) as usize
            })
            .sum();
        let mut opts = spec.encode_options();
        opts.presets = Some(jpegls::PresetParameters {
            reset: 3 + u16::from(data[0] % 253),
            ..Default::default()
        });
        let source = &spec.samples[..count];
        let mut sampled = Vec::new();
        jpegls::encode_sampled_image(
            source,
            spec.width,
            spec.height,
            &factors,
            &opts,
            &mut sampled,
        )
        .unwrap();
        let native = jpegls::decode_sampled_image(&sampled).unwrap();
        assert_within_near(&native.samples, source, spec.near);
        let expanded = jpegls::decode_image(&sampled).unwrap();
        assert_eq!(expanded.samples.len(), spec.samples.len());
    }
});
