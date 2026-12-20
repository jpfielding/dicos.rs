//! Run with DCMTK on PATH and --features rle,jpegli,jpegls,color-jpeg,jpeg-extended --test dcmtk -- --ignored.
use dicos::{parse, tag, transfer, write, Dataset, GrayImage, Vr};
use std::{fs, process::Command};

#[cfg(all(feature = "rle", feature = "jpegli", feature = "jpegls"))]
#[path = "dcmtk/color.rs"]
mod color;
#[cfg(feature = "jpegls")]
#[path = "dcmtk/near.rs"]
mod near;
#[cfg(all(feature = "rle", feature = "jpegli", feature = "jpegls"))]
#[path = "dcmtk/signed.rs"]
mod signed;

#[cfg(feature = "jpegli")]
#[path = "dcmtk/legacy.rs"]
mod legacy;
#[cfg(feature = "jpegli")]
#[path = "dcmtk/planar.rs"]
mod planar;

fn dataset() -> Dataset {
    let mut native = Dataset::new();
    for key in [tag::SOP_CLASS_UID, tag::MEDIA_STORAGE_SOP_CLASS_UID] {
        native.put_string(key, Vr::UI, "1.2.840.10008.5.1.4.1.1.7");
    }
    for key in [tag::SOP_INSTANCE_UID, tag::MEDIA_STORAGE_SOP_INSTANCE_UID] {
        native.put_string(key, Vr::UI, "2.25.123456789");
    }
    native.put_string(tag::IMPLEMENTATION_CLASS_UID, Vr::UI, "2.25.987654321");
    native
}

fn transcode(tool: &str, args: &[&str], ds: &Dataset) -> Dataset {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("dicos-{tool}-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut bytes = Vec::new();
    write(&mut bytes, ds).unwrap();
    fs::write(dir.join("in.dcm"), bytes).unwrap();
    let result = Command::new(tool)
        .current_dir(&dir)
        .args(args)
        .args(["in.dcm", "out.dcm"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let path = dir.join("out.dcm");
    let output = parse(fs::File::open(&path).unwrap()).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_file(dir.join("in.dcm")).unwrap();
    fs::remove_dir(dir).unwrap();
    output
}

#[cfg(feature = "rle")]
#[test]
#[ignore = "requires dcmcrle and dcmdrle"]
fn dcmtk_bidirectional_rle() {
    use std::io::Read;
    struct Bytewise<'a>(&'a [u8]);

    impl Read for Bytewise<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(1);
            self.0.read(&mut buf[..n])
        }
    }

    // Include literal and repeated runs longer than a PackBits control can hold.
    const WIDTH: usize = 271;
    let pixels: Vec<_> = (0..WIDTH * 9)
        .map(|i| {
            if i % WIDTH < 133 {
                0x1234
            } else {
                i.wrapping_mul(379) as u16
            }
        })
        .collect();
    let mut native = dataset();
    native
        .set_gray_frames(
            &[GrayImage::from_data(WIDTH as u32, 9, pixels.clone()).unwrap()],
            16,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        )
        .unwrap();
    let mut compressed = transcode("dcmcrle", &[], &native);
    assert!(compressed.transfer_syntax().is_rle());
    let frame = compressed
        .pixel_data()
        .unwrap()
        .encapsulated_frame(0)
        .unwrap();
    let word = |offset| u32::from_le_bytes(frame[offset..offset + 4].try_into().unwrap()) as usize;
    assert_eq!(word(0), 2);
    assert_eq!(word(4), 64);
    let mut source = Bytewise(&frame[64..]);
    for (index, len) in [word(8) - 64, frame.len() - word(8)]
        .into_iter()
        .enumerate()
    {
        let mut plane = vec![0; pixels.len()];
        jpegrle::decode_segment_into(&mut source, len as u64, WIDTH, &mut plane).unwrap();
        assert!(plane
            .iter()
            .copied()
            .eq(pixels.iter().map(|v| v.to_be_bytes()[index])));
    }
    assert!(source.0.is_empty());
    compressed.decompress_rle().unwrap();
    assert_eq!(
        compressed.pixel_data().unwrap().native_frame(0).unwrap(),
        pixels
    );
    native.compress_rle().unwrap();
    let decoded = transcode("dcmdrle", &[], &native);
    assert_eq!(
        decoded.pixel_data().unwrap().native_frame(0).unwrap(),
        pixels
    );
}

#[test]
#[ignore = "requires zlib-enabled dcmconv"]
fn dataset_deflate_both_directions() {
    let mut ds = dataset();
    let pixels = (0..=u16::MAX).map(|i| i.wrapping_mul(40503)).collect();
    let frames = [GrayImage::from_data(256, 256, pixels).unwrap()];
    let plain = transfer::EXPLICIT_VR_LITTLE_ENDIAN;
    let deflated = transfer::DEFLATED_EXPLICIT_VR;
    for (source, option, target) in [(plain, "+td", deflated), (deflated, "+te", plain)] {
        ds.set_gray_frames(&frames, 16, source).unwrap();
        let parsed = transcode("dcmconv", &[option], &ds);
        assert_eq!(parsed.get_string(tag::TRANSFER_SYNTAX_UID), Some(target));
        assert_eq!(parsed.gray_frame(0).unwrap(), frames[0]);
    }
}

#[cfg(all(feature = "jpegli", feature = "jpegls"))]
#[test]
#[ignore = "requires dcmcjpeg, dcmdjpeg, dcmcjpls and dcmdjpls"]
fn lossless_jpeg_and_jpeg_ls_both_directions() {
    for bits in [8, 12, 16] {
        let frames = [0, 1].map(|frame| {
            let pixels = (0..37 * 19u32)
                .map(|i| ((i * 40503 + frame * 251) & ((1 << bits) - 1)) as u16)
                .collect();
            GrayImage::from_data(37, 19, pixels).unwrap()
        });
        let mut native = dataset();
        native
            .set_gray_frames(&frames, bits, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        for (uid, encoder, args, decoder) in [
            (
                transfer::JPEG_LOSSLESS_FIRST_ORDER,
                "dcmcjpeg",
                &["+e1"][..],
                "dcmdjpeg",
            ),
            (
                transfer::JPEG_LOSSLESS,
                "dcmcjpeg",
                &["+el", "+sv", "6"][..],
                "dcmdjpeg",
            ),
            (
                transfer::JPEG_LS_LOSSLESS,
                "dcmcjpls",
                &["+el"][..],
                "dcmdjpls",
            ),
        ] {
            let from_dcmtk = transcode(encoder, args, &native);
            assert_eq!(from_dcmtk.get_string(tag::TRANSFER_SYNTAX_UID), Some(uid));
            let mut rust = dataset();
            rust.set_gray_frames(&frames, bits, uid).unwrap();
            assert_eq!(rust.get_string(tag::TRANSFER_SYNTAX_UID), Some(uid));
            let from_rust = transcode(decoder, &[], &rust);
            assert!(!from_rust.is_encapsulated());
            for (i, expected) in frames.iter().enumerate() {
                assert_eq!(
                    &from_dcmtk.gray_frame(i).unwrap(),
                    expected,
                    "{encoder} {bits} frame {i}"
                );
                assert_eq!(
                    &from_rust.gray_frame(i).unwrap(),
                    expected,
                    "{decoder} {bits} frame {i}"
                );
            }
        }
    }
}

#[cfg(all(feature = "jpeg-extended", feature = "color-jpeg"))]
#[test]
#[ignore = "requires dcmcjpeg and dcmdjpeg"]
fn dct_jpeg_both_directions() {
    for bits in [8u8, 12] {
        let frames = [0, 1].map(|frame| {
            let pixels = (0..37 * 19u32)
                .map(|i| ((i * 40503 + frame * 251) & ((1 << bits) - 1)) as u16)
                .collect();
            GrayImage::from_data(37, 19, pixels).unwrap()
        });
        let mut native = dataset();
        native
            .set_gray_frames(&frames, bits.into(), transfer::EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        for (uid, mode) in [
            (transfer::JPEG_BASELINE, "+eb"),
            (transfer::JPEG_EXTENDED, "+ee"),
            (transfer::JPEG_SPECTRAL_SELECTION, "+es"),
            (transfer::JPEG_FULL_PROGRESSION, "+ep"),
        ] {
            if bits == 12 && uid == transfer::JPEG_BASELINE {
                continue;
            }
            let external = transcode(
                "dcmcjpeg",
                &[mode, if bits == 8 { "+be" } else { "+bt" }],
                &native,
            );
            let mut rust = dataset();
            rust.set_jpeg_dct_frames(&frames, bits, 90, uid).unwrap();
            for encoded in [external, rust] {
                assert_eq!(encoded.get_string(tag::TRANSFER_SYNTAX_UID), Some(uid));
                let reference = transcode("dcmdjpeg", &[], &encoded);
                assert!(!reference.is_encapsulated());
                for i in 0..frames.len() {
                    let actual = encoded.gray_frame(i).unwrap();
                    let expected = reference.gray_frame(i).unwrap();
                    assert_eq!(actual.data().len(), expected.data().len());
                    let delta = actual
                        .data()
                        .iter()
                        .zip(expected.data())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap();
                    assert_eq!(delta, 0, "{uid} bits {bits} frame {i}");
                }
            }
        }
    }
}

#[cfg(feature = "rle")]
#[test]
#[ignore = "requires dcmcrle and dcmdrle"]
fn wide_rle_both_directions() {
    use dicos::RgbImage32;
    let gray = [0u32, 1].map(|seed| {
        let data = (0..17 * 5u32)
            .map(|i| (i + seed).wrapping_mul(0x39ab_53ef))
            .collect();
        GrayImage::from_data(17, 5, data).unwrap()
    });
    let rgb = gray.each_ref().map(|frame| {
        let data = frame
            .data()
            .iter()
            .map(|&x| [x, !x, x.rotate_left(13)])
            .collect();
        RgbImage32::from_data(17, 5, data).unwrap()
    });
    for color in [false, true] {
        let mut ds = dataset();
        if color {
            ds.set_rgb32_frames(&rgb, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
                .unwrap();
        } else {
            ds.set_gray32_frames(&gray, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
                .unwrap();
        }
        let compressed = transcode("dcmcrle", &[], &ds);
        assert!(compressed.transfer_syntax().is_rle());
        ds.compress_rle().unwrap();
        let native = transcode("dcmdrle", &[], &ds);
        assert!(!native.transfer_syntax().is_rle());
        for decoded in [compressed, native] {
            for i in 0..2 {
                if color {
                    assert_eq!(decoded.rgb32_frame(i).unwrap(), rgb[i]);
                } else {
                    assert_eq!(decoded.gray32_frame(i).unwrap(), gray[i]);
                }
            }
        }
    }
}
