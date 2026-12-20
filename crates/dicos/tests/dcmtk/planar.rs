use super::{dataset, transcode};
use dicos::{transfer, GrayImage, RgbImage};
use std::process::Command;

fn check(reference: bool) {
    for bits in [8, 16] {
        for count in [2, 3, 5] {
            let frames: Vec<_> = (0..count)
                .map(|f| {
                    let pixels = (0..35)
                        .map(|i| {
                            [11, 47, 103]
                                .map(|k| (((35 * f + i) * k + 3 * k) & ((1 << bits) - 1)) as u16)
                        })
                        .collect();
                    RgbImage::from_data(7, 5, pixels).unwrap()
                })
                .collect();
            // DCMTK treated the concatenated per-frame planar buffer as
            // three image-wide planes during encoding.
            let mut words = Vec::new();
            for image in &frames {
                for channel in 0..3 {
                    words.extend(image.data().iter().map(|pixel| pixel[channel]));
                }
            }
            let planes: Vec<_> = words.chunks_exact(35 * count).collect();
            let scrambled: Vec<_> = (0..count)
                .map(|f| {
                    let pixels = (35 * f..35 * (f + 1))
                        .map(|i| [planes[0][i], planes[1][i], planes[2][i]])
                        .collect();
                    RgbImage::from_data(7, 5, pixels).unwrap()
                })
                .collect();
            let mut ds = dataset();
            ds.set_rgb_frames(&scrambled, bits, transfer::JPEG_LOSSLESS_FIRST_ORDER)
                .unwrap();
            let external = reference.then(|| transcode("dcmdjpeg", &["+wp"], &ds));
            for (i, expected) in frames.iter().enumerate() {
                let recovered = ds.rgb_frame_dcmtk_planar(i).unwrap();
                assert_eq!(&recovered, expected);
                assert_eq!(ds.rgb_frame(i).unwrap(), scrambled[i]);
                if let Some(output) = &external {
                    assert_eq!(output.rgb_frame(i).unwrap(), recovered);
                }
            }
            assert!(ds.rgb_frame_dcmtk_planar(count).is_err());
            assert!(ds.rgb_frame_dcmtk_planar(usize::MAX).is_err());
        }
    }
}

#[test]
fn recover_multiframe_planes() {
    check(false);
}

#[test]
fn reject_unrelated_layouts() {
    let mut ds = dataset();
    let frames = [
        RgbImage::new(3, 2, [1, 2, 3]),
        RgbImage::new(3, 2, [4, 5, 6]),
    ];
    ds.set_rgb_frames(&frames, 8, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    assert!(ds.rgb_frame_dcmtk_planar(0).is_err());
    ds.set_rgb_frames(&frames[..1], 8, transfer::JPEG_LOSSLESS)
        .unwrap();
    assert!(ds.rgb_frame_dcmtk_planar(0).is_err());
    ds.set_gray_frames(
        &[GrayImage::new(3, 2, 7), GrayImage::new(3, 2, 8)],
        8,
        transfer::JPEG_LOSSLESS,
    )
    .unwrap();
    assert!(ds.rgb_frame_dcmtk_planar(0).is_err());
}

#[test]
#[ignore = "requires dcmdjpeg with +wp"]
fn compare_planar_workaround() {
    let help = Command::new("dcmdjpeg").arg("--help").output().unwrap();
    assert!(help.status.success());
    if !String::from_utf8_lossy(&help.stdout).contains("--workaround-planar") {
        eprintln!("Skipping +wp comparison on older DCMTK");
        return;
    }
    check(true);
}
