#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{encode_gray64, encode_jpx, Jpeg2kOptions, JpxFile, JpxLayer};
use std::{fs, process::Command, time::Duration};

// Independent parser for the fixture's ordinary length-prefixed JPX boxes.
// OpenJPEG decodes the codestreams only. The test composites straight alpha.
fn boxes<'a>(mut data: &'a [u8], kind: &[u8; 4]) -> Vec<&'a [u8]> {
    let mut selected = Vec::new();
    while !data.is_empty() {
        let length = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        assert!(length >= 8);
        let (head, tail) = data.split_at(length);
        if &head[4..8] == kind {
            selected.push(&head[8..]);
        }
        data = tail;
    }
    selected
}

fn stream(samples: &[u64], ht: bool) -> Vec<u8> {
    plane(samples, samples.len() as u32, ht)
}

fn plane(samples: &[u64], width: u32, ht: bool) -> Vec<u8> {
    let mut options = Jpeg2kOptions::default();
    options.high_throughput = ht;
    options.num_decomp_levels = 0;
    options.precision = 8;
    let mut out = Vec::new();
    encode_gray64(
        samples,
        width,
        samples.len() as u32 / width,
        &options,
        &mut out,
    )
    .unwrap();
    out
}

#[test]
fn mixed_jpx_matches_openjpeg_sources_over_opaque_background() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let bg = stream(&[150, 33, 77, 84, 200, 98], true);
    let fg = stream(&[107, 195, 0, 64], false);
    let alpha = stream(&[0, 85, 128, 255], true);
    let mut base = JpxLayer::new(&bg);
    base.duration = Some(Duration::from_millis(1));
    let mut overlay = JpxLayer::new(&fg);
    overlay.offset = (1, 0);
    overlay.alpha_codestream = Some(&alpha);
    overlay.duration = None;
    let mut out = Vec::new();
    encode_jpx(&[base, overlay], 6, 1, Some(0), &mut out).unwrap();

    let layers = boxes(&out, b"jplh");
    assert_eq!(layers.len(), 2);
    assert_eq!(
        boxes(layers[0], b"creg"),
        [&[0, 1, 0, 1, 0, 0, 1, 1, 0, 0][..]]
    );
    assert_eq!(
        boxes(layers[1], b"creg"),
        [&[0, 1, 0, 1, 0, 1, 1, 1, 0, 0, 0, 2, 1, 1, 0, 0][..]]
    );
    assert_eq!(boxes(layers[1], b"opct"), [&[0][..]]);
    let inst = boxes(boxes(&out, b"comp")[0], b"inst");
    assert_eq!(inst.len(), 2);
    assert_eq!(&inst[1][..4], &[0, 11, 0, 0]);
    let x = u32::from_be_bytes(inst[1][8..12].try_into().unwrap()) as usize;
    assert_eq!(x, 1);
    let streams = boxes(&out, b"jp2c");
    assert_eq!(streams, [&bg[..], &fg[..], &alpha[..]]);
    let planes = openjpeg(streams, "opaque");
    assert_eq!(planes.iter().map(Vec::len).collect::<Vec<_>>(), [6, 4, 4]);
    let file = JpxFile::parse(&out).unwrap().with_automatic_block_coding();
    let frames = file
        .animation_f32(out.len(), 2, Default::default())
        .unwrap()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 2);
    let mut canvas: Vec<_> = planes[0].iter().map(|&v| f32::from(v) / 255.).collect();
    for (n, frame) in frames.iter().enumerate() {
        if n == 1 {
            for (i, (&v, &a)) in planes[1].iter().zip(&planes[2]).enumerate() {
                let weight = f32::from(a) / 255.;
                canvas[x + i] = canvas[x + i] * (1. - weight) + weight * f32::from(v) / 255.;
            }
        }
        assert_eq!(frame.pixels.len(), canvas.len());
        for (pixel, &gray) in frame.pixels.iter().zip(&canvas) {
            assert_eq!(pixel[3], 1.);
            assert!(
                pixel[..3].iter().all(|v| (v - gray).abs() < 1e-6),
                "{pixel:?} vs {gray}"
            );
        }
    }
}

fn openjpeg(streams: Vec<&[u8]>, case: &str) -> Vec<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("jpx-openjpeg-{case}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut planes = Vec::new();
    for stream in streams {
        fs::write(dir.join("input.j2k"), stream).unwrap();
        let result = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "input.j2k", "-o", "output.raw"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        planes.push(fs::read(dir.join("output.raw")).unwrap());
        fs::remove_file(dir.join("output.raw")).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
    planes
}

#[test]
fn cropped_scaled_layers_match_openjpeg_sources_over_translucent_background() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let bg = plane(&(0..24).map(|n| n * 9).collect::<Vec<_>>(), 6, true);
    let opacity = plane(&[0, 43, 84, 118, 195, 255].repeat(4), 6, false);
    let fg = plane(
        &[1, 2, 3, 4, 5, 6, 234, 112, 90, 7, 8, 23, 76, 201, 9],
        5,
        false,
    );
    let mask = plane(
        &[
            255, 255, 255, 255, 255, 255, 0, 106, 255, 255, 255, 93, 182, 4, 255,
        ],
        5,
        true,
    );
    let mut base = JpxLayer::new(&bg);
    base.alpha_codestream = Some(&opacity);
    base.duration = Some(Duration::from_millis(2));
    let mut overlay = JpxLayer::new(&fg);
    overlay.alpha_codestream = Some(&mask);
    overlay.crop = Some((1, 1, 3, 2));
    overlay.offset = (1, 1);
    overlay.size = Some((5, 3));
    overlay.duration = None;
    let mut out = Vec::new();
    encode_jpx(&[base, overlay], 6, 4, Some(0), &mut out).unwrap();
    let inst = boxes(boxes(&out, b"comp")[0], b"inst");
    let fields: Vec<_> = inst[1]
        .chunks_exact(4)
        .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
        .collect();
    assert_eq!(&fields[2..6], &[1, 1, 5, 3]);
    assert_eq!(&fields[8..], &[1, 1, 3, 2]);
    let streams = boxes(&out, b"jp2c");
    assert_eq!(streams, [&bg[..], &opacity[..], &fg[..], &mask[..]]);
    let planes = openjpeg(streams, "translucent");
    let sample = |c: usize, i: usize| f64::from(planes[c][i]) / 255.;
    let file = JpxFile::parse(&out).unwrap().with_automatic_block_coding();
    let ints = file
        .animation(out.len(), 2, Default::default())
        .unwrap()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let floats = file
        .animation_f32(out.len(), 2, Default::default())
        .unwrap()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!((ints.len(), floats.len()), (2, 2));
    for frame in 0..2 {
        for i in 0..24 {
            let (x, y) = (i % 6, i / 6);
            // Pixel centers in the 5 × 3 destination select these source coordinates.
            let (front, a) = if frame == 1 && x > 0 && y > 0 {
                let j = [1, 2, 2][y - 1] * 5 + [1, 1, 2, 3, 3][x - 1];
                (sample(2, j), sample(3, j))
            } else {
                (0., 0.)
            };
            let b = sample(1, i) * (1. - a);
            let alpha = a + b;
            let gray = if alpha == 0. {
                0.
            } else {
                (a * front + b * sample(0, i)) / alpha
            };
            let expected = [gray, gray, gray, alpha];
            assert_eq!(
                ints[frame].pixels[i],
                expected.map(|v| (v * 65535.).round() as u16),
                "frame {frame} at {x},{y}"
            );
            for (actual, want) in floats[frame].pixels[i].iter().zip(expected) {
                assert!(
                    (f64::from(*actual) - want).abs() < 1e-6,
                    "frame {frame} at {x},{y}: {actual} vs {want}"
                );
            }
        }
    }
}

#[test]
fn oriented_crop_matches_openjpeg_source_at_nonuniform_scale() {
    use jpeg2k::JpxOrientation::*;
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let src = plane(&(0..20).map(|i| i * 13).collect::<Vec<_>>(), 5, false);
    let samples = openjpeg(vec![&src], "oriented").pop().unwrap();
    // Source indices in display order after orienting the 3 × 2 crop.
    for (orientation, code, width, indices) in [
        (Identity, 1, 3, [6, 7, 8, 11, 12, 13]),
        (Rotate90, 2, 2, [11, 6, 12, 7, 13, 8]),
        (Rotate180, 3, 3, [13, 12, 11, 8, 7, 6]),
        (Rotate270, 4, 2, [8, 13, 7, 12, 6, 11]),
        (FlipHorizontal, 17, 3, [8, 7, 6, 13, 12, 11]),
        (Transpose, 18, 2, [6, 11, 7, 12, 8, 13]),
        (FlipVertical, 19, 3, [11, 12, 13, 6, 7, 8]),
        (Transverse, 20, 2, [13, 8, 12, 7, 11, 6]),
    ] {
        let mut layer = JpxLayer::new(&src);
        layer.orientation = orientation;
        layer.crop = Some((1, 1, 3, 2));
        layer.size = Some((5, 4));
        layer.duration = None;
        let mut out = Vec::new();
        encode_jpx(&[layer], 5, 4, Some(0), &mut out).unwrap();
        assert_eq!(boxes(&out, b"jp2c"), [src.as_slice()]);
        let inst = boxes(boxes(&out, b"comp")[0], b"inst")[0];
        let fields: Vec<_> = inst
            .chunks_exact(4)
            .map(|v| u32::from_be_bytes(v.try_into().unwrap()))
            .collect();
        assert_eq!(fields[0], if code == 1 { 0x002b0000 } else { 0x006b0000 });
        assert_eq!(&fields[2..6], &[0, 0, 5, 4]);
        assert_eq!(&fields[8..12], &[1, 1, 3, 2]);
        if code == 1 {
            assert!(fields[12..].is_empty());
        } else {
            assert_eq!(&fields[12..], &[code]);
        }
        let file = JpxFile::parse(&out).unwrap();
        let frame = file
            .animation(out.len(), 1, Default::default())
            .unwrap()
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        let (cols, rows) = if width == 3 {
            ([0, 0, 1, 2, 2], [0, 0, 1, 1])
        } else {
            ([0, 0, 1, 1, 1], [0, 1, 1, 2])
        };
        assert_eq!(frame.pixels.len(), 20);
        for (i, pixel) in frame.pixels.iter().enumerate() {
            let index = indices[rows[i / 5] * width + cols[i % 5]];
            let gray = u16::from(samples[index]) * 257;
            assert_eq!(
                *pixel,
                [gray, gray, gray, 65535],
                "{orientation:?} pixel {i}"
            );
        }
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert and opj_decompress"]
fn iso_reboxed_gray_matches_independent_fragment_assembly() {
    let root = std::path::PathBuf::from(std::env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let bytes = fs::read(root.join("testfiles_jpx/reboxing.jpx")).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    // Second ftbl in descriptions_jpx/reboxing.txt. Assemble independently
    // of the JPX reader, including the one-byte final fragment.
    use jpeg2k::{externalize_jpx, JpxFragment, JpxFragmentStorage};
    use std::io::{Read, Seek, SeekFrom};
    let mut stream = Vec::new();
    let mut ranges = Vec::new();
    for (start, len) in [
        (31253, 7424),
        (30749, 351),
        (44113, 907),
        (39943, 3388),
        (31121, 89),
        (43438, 128),
        (39778, 25),
        (30719, 1),
    ] {
        stream.extend_from_slice(&bytes[start..start + len]);
        ranges.push(JpxFragment {
            url: "reboxing.jpx",
            offset: start as u64,
            length: len as u32,
        });
    }
    assert!(file.codestream(1, bytes.len()).unwrap().as_ref() == stream);
    // Store only the index in a new JPX, with ranges into the ISO file.
    let mut inline = Vec::new();
    encode_jpx(&[JpxLayer::new(&stream)], 240, 135, None, &mut inline).unwrap();
    let index = externalize_jpx(&inline, &[&ranges], JpxFragmentStorage::Local).unwrap();
    let mut resource = fs::File::open(root.join("testfiles_jpx/reboxing.jpx")).unwrap();
    let index = JpxFile::parse(&index).unwrap();
    let restored = index
        .codestream_with_ranges(0, stream.len(), |name, offset, part| {
            assert_eq!(name, "reboxing.jpx");
            resource.seek(SeekFrom::Start(offset))?;
            resource.read_exact(part)
        })
        .unwrap();
    assert!(restored.as_ref() == stream);
    let reference = openjpeg(vec![&restored], "iso-gray").pop().unwrap();
    let rgba = file
        .decode_layer_rgba(1, bytes.len(), Default::default())
        .unwrap();
    assert_eq!(reference.len(), 240 * 135);
    assert_eq!(rgba.len(), reference.len());
    let mut peak = 0;
    for (pixel, gray) in rgba.iter().zip(reference) {
        assert_eq!(*pixel, [pixel[0], pixel[0], pixel[0], 255]);
        peak = peak.max(pixel[0].abs_diff(u16::from(gray)));
    }
    assert_eq!(peak, 0);
}
