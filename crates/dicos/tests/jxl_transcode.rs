#![cfg(feature = "jpeg-xl")]

use dicos::{encode_jpeg_xl_gray, reconstruct_jpeg_from_jpeg_xl, GrayImage};

#[test]
fn reconstruction_requires_jpeg_data() {
    let image = GrayImage::new(9, 7, 112u16);
    let ordinary = encode_jpeg_xl_gray(&image, 8).unwrap();
    for invalid in [&ordinary[..], &[], &[0xff, 0x0a], b"not JPEG XL"] {
        assert!(reconstruct_jpeg_from_jpeg_xl(invalid).is_err());
    }
}

#[cfg(feature = "jpeg-xl-encode")]
#[test]
fn malformed_jpeg_is_rejected() {
    for invalid in [
        &[][..],
        b"not JPEG",
        &[0xff, 0xd8, 0xff, 0xd9],
        &[0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0xff, 0xff, 0xff, 0xff],
    ] {
        assert!(dicos::recompress_jpeg_to_jpeg_xl(invalid).is_err());
    }
}

#[cfg(all(feature = "jpeg-xl-encode", feature = "jpeg-extended"))]
#[test]
fn marked_baseline_and_progressive_survive_reframing() {
    use dicos::{
        jpeg_extended::{Color, DctOptions},
        jpeg_markers::write_marker,
        recompress_jpeg_to_jpeg_xl,
        transfer::{JPEG_BASELINE, JPEG_FULL_PROGRESSION},
        with_jpeg_xl_codestream_box, with_jpeg_xl_parts, RgbImage,
    };
    let pixels = (0..29 * 17u16)
        .map(|i| [i % 256, i * 37 % 256, i * 113 % 256])
        .collect();
    let image = RgbImage::from_data(29, 17, pixels).unwrap();
    for uid in [JPEG_BASELINE, JPEG_FULL_PROGRESSION] {
        let jpeg = DctOptions::new(8, 87)
            .encode_rgb(&image, uid, Color::Ycbcr420)
            .unwrap();
        let jpeg = write_marker(&jpeg, 0xfe, b"comment with embedded \0").unwrap();
        let jpeg = write_marker(&jpeg, 0xec, b"opaque\xff\xd9payload").unwrap();
        #[cfg(feature = "jpeg-xl-compression")]
        {
            use dicos::recompress_jpeg_to_jpeg_xl_with_effort as compress;
            let marked = write_marker(&jpeg, 0xfe, &[42; 4096]).unwrap();
            assert!(compress(&marked, 12).is_err());
            let fast = compress(&marked, 0).unwrap();
            let slow = compress(&marked, 11).unwrap();
            assert_ne!(fast, slow);
            for bytes in [fast, slow] {
                assert_eq!(reconstruct_jpeg_from_jpeg_xl(&bytes).unwrap(), marked);
            }
        }
        let boxed = recompress_jpeg_to_jpeg_xl(&jpeg).unwrap();
        let parts = with_jpeg_xl_parts(&boxed, 7).unwrap();
        let joined = with_jpeg_xl_codestream_box(&parts).unwrap();
        for stream in [&boxed, &parts, &joined] {
            assert_eq!(reconstruct_jpeg_from_jpeg_xl(stream).unwrap(), jpeg);
        }
        assert!(reconstruct_jpeg_from_jpeg_xl(&parts[..parts.len() - 1]).is_err());
    }
}

#[cfg(all(feature = "jpeg-xl-encode", feature = "jpeg-extended"))]
#[test]
fn preserve_deferred_height() {
    use dicos::transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_FULL_PROGRESSION};
    for (uid, marker) in [
        (JPEG_BASELINE, 0xc0),
        (JPEG_EXTENDED, 0xc1),
        (JPEG_FULL_PROGRESSION, 0xc2),
    ] {
        let mut jpeg = dicos::jpeg_extended::DctOptions::new(8, 87)
            .encode_gray(&GrayImage::new(17, 13, 51), uid)
            .unwrap();
        let sof = jpeg.windows(2).position(|w| w == [0xff, marker]).unwrap();
        let mut duplicate = jpeg.clone();
        let length = usize::from(u16::from_be_bytes([jpeg[sof + 2], jpeg[sof + 3]]));
        duplicate.splice(sof..sof, jpeg[sof..sof + length + 2].iter().copied());
        assert!(dicos::recompress_jpeg_to_jpeg_xl(&duplicate).is_err());
        jpeg[sof + 5..sof + 7].fill(0);
        assert!(dicos::recompress_jpeg_to_jpeg_xl(&jpeg).is_err());
        // DNL follows the first scan, before the next table or scan header.
        let sos = jpeg.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        let start = sos + 2 + usize::from(u16::from_be_bytes([jpeg[sos + 2], jpeg[sos + 3]]));
        let end = start
            + jpeg[start..]
                .windows(2)
                .position(|w| w[0] == 0xff && w[1] != 0)
                .unwrap();
        jpeg.splice(end..end, [0xff, 0xdc, 0, 4, 0, 13]);
        let stream = dicos::transcode_jpeg_to_jpeg_xl(&jpeg).unwrap();
        assert_eq!(
            dicos::JpegXlDecoder::new(&stream).unwrap().dimensions(),
            (17, 13)
        );
        if marker == 0xc2 {
            // The reconstruction backend needs a structural SOF2 to select
            // progressive entropy coding and writes the actual height there.
            assert!(matches!(
                dicos::recompress_jpeg_to_jpeg_xl(&jpeg),
                Err(dicos::CodecError::Unsupported(_))
            ));
            jpeg[sof + 5..sof + 7].copy_from_slice(&13u16.to_be_bytes());
        }
        #[cfg(feature = "jpeg-xl-compression")]
        for effort in [0, 11] {
            let bytes = dicos::recompress_jpeg_to_jpeg_xl_with_effort(&jpeg, effort).unwrap();
            assert_eq!(reconstruct_jpeg_from_jpeg_xl(&bytes).unwrap(), jpeg);
        }
        let boxed =
            dicos::recompress_jpeg_to_jpeg_xl(&jpeg).unwrap_or_else(|e| panic!("{uid}: {e}"));
        assert_eq!(reconstruct_jpeg_from_jpeg_xl(&boxed).unwrap(), jpeg);
    }
}

#[cfg(all(
    feature = "jpeg-xl-encode",
    feature = "jpeg-extended",
    feature = "color-jpeg"
))]
#[test]
fn coefficient_transcoding_matches_huffman_rendering() {
    use dicos::{
        jpeg_extended::{Color, DctOptions},
        transcode_jpeg_to_jpeg_xl,
        transfer::*,
        JpegXlDecoder, RgbImage,
    };
    let pixels = (0..29 * 17u32)
        .map(|i| {
            [
                (i % 256) as u16,
                (i * 37 % 256) as u16,
                (i * 113 % 256) as u16,
            ]
        })
        .collect();
    let image = RgbImage::from_data(29, 17, pixels).unwrap();
    let gray = GrayImage::from_data(29, 17, image.data().iter().map(|p| p[1]).collect()).unwrap();
    let opts = DctOptions::new(8, 87);
    for color in [false, true] {
        let encode = |uid| {
            if color {
                opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap()
            } else {
                opts.encode_gray(&gray, uid).unwrap()
            }
        };
        let render = |data: &[u8]| JpegXlDecoder::new(data).unwrap().rgba_frame(0).unwrap();
        let reference = render(&dicos::recompress_jpeg_to_jpeg_xl(&encode(JPEG_BASELINE)).unwrap());
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let jpeg = encode(uid);
            let data = transcode_jpeg_to_jpeg_xl(&jpeg)
                .unwrap_or_else(|e| panic!("{uid} rgb={color}: {e}"));
            assert!(reconstruct_jpeg_from_jpeg_xl(&data).is_err());
            assert!(render(&data) == reference, "{uid} rgb={color}");
        }
    }
}
