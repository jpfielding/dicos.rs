#![cfg(feature = "jpeg-extended")]

use dicos::{
    codec_registry::sniff_codec,
    jpeg_extended::{
        decode_hierarchical_planes, encode_hierarchical_planes,
        encode_hierarchical_planes_with_levels, encode_hierarchical_planes_with_schedule,
        encode_hierarchical_ybr, encode_hierarchical_ybr_with_levels,
        encode_hierarchical_ybr_with_schedule, Color,
    },
    transfer::*,
    GrayImage,
};

const SEQUENTIAL: [&str; 2] = [
    JPEG_EXTENDED_HIERARCHICAL,
    JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
];
const PROGRESSIVE: [&str; 4] = [
    JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
    JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
    JPEG_FULL_PROGRESSION_HIERARCHICAL,
    JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
];
const LOSSLESS: [&str; 2] = [
    JPEG_LOSSLESS_HIERARCHICAL,
    JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
];

fn planes(n: usize, width: u32, height: u32, bits: u8) -> Vec<GrayImage<u16>> {
    (0..n)
        .map(|c| {
            let pixels = (0..width * height)
                .map(|i| ((c as u32 * 91 + i * 257 + i * i * 37) % (1 << bits)) as u16)
                .collect();
            GrayImage::from_data(width, height, pixels).unwrap()
        })
        .collect()
}

#[test]
fn native_planes_keep_component_order_and_independent_predictions() {
    for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
        for n in [2, 4] {
            let bits = if LOSSLESS.contains(&uid) { 16 } else { 12 };
            let input = planes(n, 17, 11, bits);
            let encoded = encode_hierarchical_planes(&input, bits, 93, uid).unwrap();
            assert_eq!(sniff_codec(&encoded).unwrap().transfer_syntax_uid(), uid);
            let decoded = decode_hierarchical_planes(&encoded, 17, 11).unwrap();
            assert_eq!(decoded.len(), n);
            for (src, dst) in input.iter().zip(&decoded) {
                if LOSSLESS.contains(&uid) {
                    assert_eq!(src.data(), dst.data());
                } else {
                    let single =
                        encode_hierarchical_planes(std::slice::from_ref(src), bits, 93, uid)
                            .unwrap();
                    let expected = decode_hierarchical_planes(&single, 17, 11).unwrap();
                    assert_eq!(expected[0].data(), dst.data());
                }
            }
        }
    }
}

#[test]
fn sequential_and_predictive_frames_support_255_components() {
    let input = planes(255, 1, 1, 8);
    for uid in SEQUENTIAL.into_iter().chain(LOSSLESS) {
        let encoded = encode_hierarchical_planes(&input, 8, 100, uid).unwrap();
        let decoded =
            decode_hierarchical_planes(&encoded, 1, 1).unwrap_or_else(|e| panic!("{uid}: {e}"));
        assert_eq!(decoded.len(), 255);
        for (src, dst) in input.iter().zip(&decoded) {
            assert_eq!(src.data(), dst.data(), "{uid}");
        }
    }
}

#[test]
fn native_plane_encoder_checks_process_layout_and_precision() {
    let input = planes(256, 2, 3, 8);
    let uid = SEQUENTIAL[0];
    for n in [0, 256] {
        assert!(encode_hierarchical_planes(&input[..n], 8, 80, uid).is_err());
    }
    for uid in PROGRESSIVE {
        assert!(encode_hierarchical_planes(&input[..5], 8, 80, uid).is_err());
    }
    for (bits, q, syntax) in [
        (9, 80, uid),
        (8, 0, uid),
        (8, 101, uid),
        (8, 80, JPEG_EXTENDED),
        (4, 0, LOSSLESS[0]),
    ] {
        assert!(encode_hierarchical_planes(&input[..2], bits, q, syntax).is_err());
    }
    let mut mismatch = planes(1, 2, 3, 8);
    mismatch.extend(planes(1, 3, 2, 8));
    assert!(encode_hierarchical_planes(&mismatch, 8, 80, uid).is_err());
}

#[test]
fn scan_component_count_and_selectors_are_checked_independently_of_frame_count() {
    let input = planes(5, 5, 5, 8);
    for uid in SEQUENTIAL.into_iter().chain(LOSSLESS) {
        let encoded = encode_hierarchical_planes(&input, 8, 87, uid).unwrap();
        let sos = encoded.windows(2).position(|w| w == [255, 218]).unwrap();
        assert_eq!(encoded[sos + 4], 1);
        let mut invalid = encoded.clone();
        invalid[sos + 5] = 6;
        assert!(decode_hierarchical_planes(&invalid, 5, 5).is_err());
        let mut too_many = encoded;
        too_many[sos + 3] += 8;
        too_many[sos + 4] = 5;
        too_many.splice(sos + 7..sos + 7, [2, 0, 3, 0, 4, 0, 5, 0]);
        assert!(decode_hierarchical_planes(&too_many, 5, 5).is_err());
    }
}

#[test]
fn native_ybr_preserves_sample_grids_without_a_color_transform() {
    let y = planes(1, 17, 11, 8);
    for (color, w, h) in [
        (Color::Ycbcr444, 17, 11),
        (Color::Ycbcr422, 9, 11),
        (Color::Ycbcr420, 9, 6),
        (Color::Ycbcr440, 17, 6),
        (Color::Ycbcr411, 5, 11),
    ] {
        let chroma = planes(2, w, h, 8);
        let native = [&y[0], &chroma[0], &chroma[1]];
        for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
            let encoded = encode_hierarchical_ybr(native, 8, 91, color, uid).unwrap();
            let decoded = decode_hierarchical_planes(&encoded, 17, 11).unwrap();
            assert_eq!(decoded.len(), 3);
            for (src, plane) in native.iter().zip(decoded) {
                let reference =
                    encode_hierarchical_planes(std::slice::from_ref(*src), 8, 91, uid).unwrap();
                let expected =
                    decode_hierarchical_planes(&reference, src.width(), src.height()).unwrap();
                assert_eq!((plane.width(), plane.height()), (src.width(), src.height()));
                assert_eq!(plane.data(), expected[0].data());
            }
        }
    }
}

fn assert_depth(frame: &[u8], levels: u8, uid: &str) {
    assert_eq!(sniff_codec(frame).unwrap().transfer_syntax_uid(), uid);
    let differentials = frame
        .windows(4)
        .filter(|b| {
            b[0] == 255
                && matches!(b[1],0xc5..=0xc7 | 0xcd..=0xcf)
                && b[2] == 0
                && matches!(b[3], 11 | 17)
        })
        .count();
    assert_eq!(differentials, usize::from(levels - 1));
}

fn check_plane(src: &GrayImage<u16>, decoded: &GrayImage<u16>, uid: &str) {
    assert_eq!(
        (src.width(), src.height()),
        (decoded.width(), decoded.height())
    );
    let error = src
        .data()
        .iter()
        .zip(decoded.data())
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    let tolerance = if LOSSLESS.contains(&uid) { 0 } else { 6 };
    assert!(error <= tolerance, "{uid}: {error}");
}

#[test]
fn configurable_depth_includes_coarse_and_final_frames() {
    for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
        let bits = if LOSSLESS.contains(&uid) { 16 } else { 12 };
        let input = planes(1, 23, 13, bits);
        for levels in [2, 3, 5, 32, 33, 255] {
            let encoded =
                encode_hierarchical_planes_with_levels(&input, bits, 100, uid, levels).unwrap();
            assert_depth(&encoded, levels, uid);
            let decoded = decode_hierarchical_planes(&encoded, 23, 13).unwrap();
            check_plane(&input[0], &decoded[0], uid);
            if levels == 2 {
                assert_eq!(
                    encoded,
                    encode_hierarchical_planes(&input, bits, 100, uid).unwrap()
                );
            }
        }
        for levels in [0, 1] {
            assert!(
                encode_hierarchical_planes_with_levels(&input, bits, 100, uid, levels).is_err()
            );
        }
    }
}

#[test]
fn levels_follow_the_luma_grid_with_odd_subsampled_edges() {
    let y = planes(1, 23, 13, 8);
    let chroma = planes(2, 6, 13, 8);
    let input = [&y[0], &chroma[0], &chroma[1]];
    for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
        let encoded =
            encode_hierarchical_ybr_with_levels(input, 8, 100, Color::Ycbcr411, uid, 6).unwrap();
        assert_depth(&encoded, 6, uid);
        let decoded = decode_hierarchical_planes(&encoded, 23, 13).unwrap();
        assert_eq!(decoded.len(), 3);
        for (src, dst) in input.iter().zip(&decoded) {
            check_plane(src, dst, uid);
        }
    }
}

#[test]
fn jpeg_xt_reads_multilevel_streams() {
    use std::{fs, process::Command};
    let Some(jpeg) = std::env::var_os("DICOS_JPEG_XT") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("dicos-depth-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (bits, levels) in [(8, 4), (8, 255), (12, 4), (12, 255)] {
        let input = planes(1, 65, 37, bits);
        let header = format!("P5\n65 37\n{}\n", (1 << bits) - 1);
        let bytes = if bits == 8 { 1 } else { 2 };
        for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
            let encoded =
                encode_hierarchical_planes_with_levels(&input, bits, 91, uid, levels).unwrap();
            let expected = decode_hierarchical_planes(&encoded, 65, 37).unwrap();
            fs::write(dir.join("frame.jpg"), encoded).unwrap();
            let result = Command::new(&jpeg)
                .current_dir(&dir)
                .args(["-c", "frame.jpg", "out.pgm"])
                .output()
                .unwrap();
            assert!(
                result.status.success() && result.stderr.is_empty(),
                "{uid} bits={bits} levels={levels} {result:?}"
            );
            let pnm = fs::read(dir.join("out.pgm")).unwrap();
            fs::remove_file(dir.join("out.pgm")).unwrap();
            let pixels = pnm.strip_prefix(header.as_bytes()).unwrap();
            // JPEG XT and the Rust IDCT round differently. All six DCT processes
            // reach a five-code difference on the deep 12-bit fixture.
            let limit = match (LOSSLESS.contains(&uid), bits, levels) {
                (true, _, _) => 0,
                (false, 12, 255) => 5,
                _ => 4,
            };
            assert_eq!(pixels.len(), 65 * 37 * bytes);
            let delta = expected[0]
                .data()
                .iter()
                .zip(pixels.chunks_exact(bytes))
                .map(|(a, b)| {
                    a.abs_diff(if bits == 8 {
                        u16::from(b[0])
                    } else {
                        u16::from_be_bytes([b[0], b[1]])
                    })
                })
                .max()
                .unwrap();
            assert!(delta <= limit, "{uid} bits={bits} levels={levels}: {delta}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scheduled_planes_match_independent_encodings() {
    let grouped: &[&[usize]] = &[&[0], &[2, 1], &[0], &[1, 0, 2]];
    let staggered: &[&[usize]] = &[&[0], &[0], &[0], &[1, 2], &[2, 1]];
    let single_base: &[&[usize]] = &[&[1], &[1], &[2, 0]];
    for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
        let bits = if LOSSLESS.contains(&uid) { 16 } else { 12 };
        let input = planes(3, 37, 19, bits);
        for schedule in [grouped, staggered, single_base] {
            let encoded =
                encode_hierarchical_planes_with_schedule(&input, bits, 91, uid, schedule).unwrap();
            assert_eq!(sniff_codec(&encoded).unwrap().transfer_syntax_uid(), uid);
            let result = decode_hierarchical_planes(&encoded, 37, 19).unwrap();
            assert_eq!(result.len(), 3);
            for (c, (src, decoded)) in input.iter().zip(result).enumerate() {
                let levels = schedule.iter().filter(|f| f.contains(&c)).count();
                let one = vec![&[0usize][..]; levels];
                let frame = encode_hierarchical_planes_with_schedule(
                    std::slice::from_ref(src),
                    bits,
                    91,
                    uid,
                    &one,
                )
                .unwrap();
                let expected = decode_hierarchical_planes(&frame, 37, 19).unwrap();
                assert_eq!(
                    decoded.data(),
                    expected[0].data(),
                    "{uid} {schedule:?} component {c}"
                );
                if LOSSLESS.contains(&uid) {
                    assert_eq!(decoded.data(), src.data());
                }
            }
        }
    }
}

#[test]
fn scheduled_ybr_regroups_native_chroma_at_odd_edges() {
    let y = planes(1, 37, 19, 8);
    let chroma = planes(2, 19, 10, 8);
    let input = [&y[0], &chroma[0], &chroma[1]];
    let schedule: &[&[usize]] = &[&[0], &[1, 2], &[0], &[2], &[1, 0]];
    for uid in SEQUENTIAL.into_iter().chain(PROGRESSIVE).chain(LOSSLESS) {
        let encoded =
            encode_hierarchical_ybr_with_schedule(input, 8, 100, Color::Ycbcr420, uid, schedule)
                .unwrap();
        let result = decode_hierarchical_planes(&encoded, 37, 19).unwrap();
        assert_eq!(result.len(), 3);
        for (src, dst) in input.iter().zip(&result) {
            check_plane(src, dst, uid);
        }
    }
}

#[test]
fn scheduled_frames_reject_missing_duplicate_and_incompatible_members() {
    let input = planes(2, 17, 11, 8);
    let encode = |schedule: &[&[usize]]| {
        encode_hierarchical_planes_with_schedule(&input, 8, 90, SEQUENTIAL[0], schedule)
    };
    assert!(encode(&[]).is_err());
    assert!(encode(&[&[], &[0, 1]]).is_err());
    assert!(encode(&[&[0]]).is_err());
    assert!(encode(&[&[0, 2]]).is_err());
    assert!(encode(&[&[0, 1], &[1, 1]]).is_err());
    assert!(encode(&[&[0], &[0, 1]]).is_err());
    assert!(encode(&[&[0, 1], &[0]]).is_err());
    assert!(encode(&[&[0, 1][..]; 256]).is_err());
}

#[test]
fn same_grid_predictive_refinements_reach_maximum_depth() {
    let input = planes(1, 3, 2, 8);
    for uid in LOSSLESS {
        let bytes = dicos::jpeg_extended::encode_hierarchical_planes_with_expansions(
            &input, 8, 90, uid, &[0; 254], false,
        )
        .unwrap();
        let output = decode_hierarchical_planes(&bytes, 3, 2).unwrap();
        assert_eq!(output[0].data(), input[0].data());
    }
}

#[test]
fn full_progression_compacts_only_above_scan_limit() {
    let input = planes(1, 3, 2, 8);
    for &uid in &PROGRESSIVE[2..] {
        for (levels, scans) in [(170, 1020), (171, 6 + 170 * 3)] {
            let bytes = encode_hierarchical_planes_with_levels(&input, 8, 95, uid, levels).unwrap();
            assert_eq!(bytes.windows(2).filter(|w| *w == [255, 218]).count(), scans);
            assert_depth(&bytes, levels, uid);
            decode_hierarchical_planes(&bytes, 3, 2).unwrap();
        }
    }
}
