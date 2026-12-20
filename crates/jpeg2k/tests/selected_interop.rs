#![cfg(feature = "encode")]
//! Compare coded planes before inverse RCT with OpenJPEG's component selection.
use jpeg2k::{decode_components64, encode_rgb, Jpeg2kOptions};
use std::{fs, process::Command};

const PIXELS: [[u16; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [12, 20, 30]];
// floor((R+2G+B)/4), B-G and R-G. Both differences get the unsigned
// level shift of 128 and clip to the nominal eight bits of the SIZ entry.
const PLANES: [[u8; 4]; 3] = [[63, 127, 63, 20], [128, 0, 255, 138], [255, 0, 128, 120]];

#[test]
fn rct_components_in_requested_order() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 8;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 0;
    let mut data = Vec::new();
    encode_rgb(&PIXELS, 4, 1, &opts, &mut data).unwrap();
    for indices in [&[1][..], &[2, 0], &[1, 2, 0]] {
        let image = decode_components64(&data, Default::default(), indices).unwrap();
        assert_eq!(image.components.len(), indices.len());
        for (plane, &index) in image.components.iter().zip(indices) {
            assert_eq!(plane.samples, PLANES[index].map(u64::from));
        }
    }
}

#[test]
fn openjpeg_selects_components_before_inverse_rct() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_j2k_select_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut ppm = b"P6\n4 1\n255\n".to_vec();
    ppm.extend(PIXELS.into_iter().flatten().map(|v| v as u8));
    fs::write(dir.join("source.ppm"), ppm).unwrap();
    let run = |name: &str, args: &[&str]| {
        let result = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{name}: {result:?}");
    };
    run(
        "opj_compress",
        &[
            "-i",
            "source.ppm",
            "-o",
            "source.j2k",
            "-mct",
            "1",
            "-n",
            "1",
        ],
    );
    run(
        "opj_decompress",
        &["-i", "source.j2k", "-o", "planes.raw", "-c", "2,0,1"],
    );
    let stream = fs::read(dir.join("source.j2k")).unwrap();
    let reference = fs::read(dir.join("planes.raw")).unwrap();
    run(
        "opj_decompress",
        &[
            "-i",
            "source.j2k",
            "-o",
            "crop.raw",
            "-c",
            "2,0,1",
            "-d",
            "1,0,3,1",
        ],
    );
    let crop = fs::read(dir.join("crop.raw")).unwrap();
    run(
        "opj_compress",
        &[
            "-i",
            "source.ppm",
            "-o",
            "tiled.j2k",
            "-mct",
            "1",
            "-n",
            "1",
            "-t",
            "2,1",
        ],
    );
    run(
        "opj_decompress",
        &[
            "-i",
            "tiled.j2k",
            "-o",
            "right.raw",
            "-c",
            "2,0",
            "-d",
            "2,0,4,1",
        ],
    );
    let tiled = fs::read(dir.join("tiled.j2k")).unwrap();
    let right = fs::read(dir.join("right.raw")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let selected =
        jpeg2k::decode_tile_components64(&tiled, Default::default(), 1, &[2, 0]).unwrap();
    assert_eq!(selected.origin, (2, 0));
    assert_eq!(
        selected
            .components
            .iter()
            .flat_map(|p| p.samples.iter().copied())
            .collect::<Vec<_>>(),
        right.into_iter().map(u64::from).collect::<Vec<_>>()
    );
    let parallel = jpeg2k::decode_planar64_parallel(&tiled, Default::default(), 2).unwrap();
    for (c, plane) in parallel.components.iter().enumerate() {
        assert_eq!(plane.samples, PIXELS.map(|p| u64::from(p[c])));
    }
    let partial =
        jpeg2k::decode_partial_planar64(&tiled[..tiled.len() - 2], Default::default()).unwrap();
    assert_eq!(partial, parallel);
    let order = [2, 0, 1];
    let region =
        jpeg2k::decode_window_components64(&stream, Default::default(), &order, 1..3, 0..1)
            .unwrap();
    assert_eq!(crop.len(), 6);
    for (plane, expected) in region.components.iter().zip(crop.chunks_exact(2)) {
        assert!(plane
            .samples
            .iter()
            .copied()
            .eq(expected.iter().copied().map(u64::from)));
    }
    assert_eq!(reference, order.map(|i| PLANES[i]).concat());
    let image = decode_components64(&stream, Default::default(), &order).unwrap();
    let samples: Vec<_> = image
        .components
        .into_iter()
        .flat_map(|c| c.samples)
        .collect();
    assert_eq!(
        samples,
        reference.into_iter().map(u64::from).collect::<Vec<_>>()
    );
}
