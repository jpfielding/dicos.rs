use dicos::{codec_registry::codec_for_transfer_syntax, transfer};

#[test]
fn independent_codec_registration() {
    for (uid, read, write) in [
        (
            transfer::JPEG_BASELINE,
            cfg!(feature = "color-jpeg-decode"),
            cfg!(feature = "color-jpeg"),
        ),
        (
            transfer::JPEG_EXTENDED,
            cfg!(feature = "jpeg-extended-decode"),
            cfg!(feature = "jpeg-extended"),
        ),
        (
            transfer::RLE_LOSSLESS,
            cfg!(feature = "rle-decode"),
            cfg!(feature = "rle"),
        ),
        (
            transfer::JPEG_LOSSLESS_FIRST_ORDER,
            cfg!(feature = "jpegli-decode"),
            cfg!(feature = "jpegli"),
        ),
        (
            transfer::JPEG_LOSSLESS,
            cfg!(feature = "jpegli-decode"),
            cfg!(feature = "jpegli"),
        ),
        (
            transfer::JPEG_LS_LOSSLESS,
            cfg!(feature = "jpegls-decode"),
            cfg!(feature = "jpegls"),
        ),
        (
            transfer::JPEG_LS_NEAR_LOSSLESS,
            cfg!(feature = "jpegls-decode"),
            cfg!(feature = "jpegls"),
        ),
        (
            transfer::JPEG_2000_LOSSLESS,
            cfg!(feature = "jpeg2k-decode"),
            cfg!(feature = "jpeg2k"),
        ),
        (
            transfer::HTJ2K_LOSSLESS,
            cfg!(feature = "htj2k-decode"),
            cfg!(feature = "htj2k"),
        ),
    ] {
        let codec = codec_for_transfer_syntax(uid);
        assert_eq!(codec.is_some(), read);
        if read && !write {
            let mut output = Vec::new();
            let image = dicos::GrayImage::new(32, 32, 7u16);
            assert!(matches!(
                codec.unwrap().encode(&image, &mut output),
                Err(dicos::CodecError::Unsupported(_))
            ));
            assert!(output.is_empty());
        }
    }
}

#[cfg(feature = "jpeg2k-decode")]
#[path = "reader_vectors/wavelet.rs"]
mod wavelet;

#[cfg(feature = "jpeg2k-decode")]
#[test]
#[ignore = "requires the workspace OpenJPEG fixture"]
fn openjpeg_part1_pixels() {
    let data = std::fs::read("../jpeg2k/tests/fixtures/interop/odd-61x47.j2k").unwrap();
    let samples = decode_frame(&data, 61, 47, transfer::JPEG_2000_LOSSLESS).unwrap();
    assert_eq!(samples, decode_frame_sniffed(&data, 61, 47).unwrap());
    assert!(samples
        .into_iter()
        .eq((0..47u32).flat_map(|y| (0..61).map(move |x| (x * 997 + y * 131) as u16))));
}

#[cfg(feature = "htj2k-decode")]
#[test]
#[ignore = "requires the OpenJPEG byte_causal fixture"]
fn ht_pixels() {
    let root = std::path::PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap());
    let data = std::fs::read(root.join("openjpeg/byte_causal.jhc")).unwrap();
    let samples = decode_frame(&data, 20, 20, transfer::HTJ2K_LOSSLESS).unwrap();
    assert_eq!(samples, decode_frame_sniffed(&data, 20, 20).unwrap());
    let hash = samples
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    assert_eq!(hash, 0x7377_4001_5a80_cdf3);
}

#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
use dicos::codec_registry::{decode_frame, decode_frame_sniffed};

#[cfg(feature = "rle-decode")]
#[test]
fn rle_pixels() {
    let mut frame = vec![0; 64];
    frame[0] = 1;
    frame[4] = 64;
    frame.extend_from_slice(&[2, 7, 8, 9]);
    assert_eq!(
        dicos::codec_registry::decode_frame(&frame, 3, 1, transfer::RLE_LOSSLESS).unwrap(),
        [7, 8, 9]
    );
}

#[cfg(feature = "jpegli-decode")]
#[path = "reader_vectors/lossless.rs"]
mod lossless;

#[cfg(feature = "jpegli-decode")]
#[test]
#[ignore = "requires the workspace cjpeg fixture"]
fn cjpeg_lossless_pixels() {
    let root = std::path::Path::new("../jpegli/tests/fixtures/interop");
    let frame = std::fs::read(root.join("g16_psv1.jpg")).unwrap();
    let pgm = std::fs::read(root.join("g16.pgm")).unwrap();
    for uid in [transfer::JPEG_LOSSLESS, transfer::JPEG_LOSSLESS_FIRST_ORDER] {
        let pixels = dicos::codec_registry::decode_frame(&frame, 16, 16, uid).unwrap();
        assert!(pixels.into_iter().flat_map(u16::to_be_bytes).eq(pgm
            .strip_prefix(b"P5\n16 16\n65535\n")
            .unwrap()
            .iter()
            .copied()));
    }
}

#[cfg(feature = "jpegls-decode")]
#[test]
fn ls_pixels() {
    let frame = [
        255, 216, 255, 247, 0, 11, 8, 0, 1, 0, 2, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 0, 0,
        90, 255, 217,
    ];
    for uid in [transfer::JPEG_LS_LOSSLESS, transfer::JPEG_LS_NEAR_LOSSLESS] {
        assert_eq!(
            dicos::codec_registry::decode_frame(&frame, 2, 1, uid).unwrap(),
            [1, 2]
        );
    }
}

#[cfg(any(feature = "color-jpeg-decode", feature = "jpeg-extended-decode"))]
#[test]
fn sequential_jpeg_pixels() {
    for (uid, sof, precision) in [
        #[cfg(feature = "color-jpeg-decode")]
        (transfer::JPEG_BASELINE, 0xc0, 8),
        #[cfg(feature = "jpeg-extended-decode")]
        (transfer::JPEG_EXTENDED, 0xc1, 12),
    ] {
        // One zero DCT block. DC category zero and AC EOB both use the one-bit code 0.
        let mut frame = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        frame.extend([1; 64]);
        frame.extend([0xff, sof, 0, 11, precision, 0, 8, 0, 8, 1, 1, 0x11, 0]);
        frame.extend([0xff, 0xc4, 0, 38]);
        for table in [0, 0x10] {
            frame.extend([table, 1]);
            frame.extend([0; 16]);
        }
        frame.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0x3f, 0xff, 0xd9]);
        let expected = [1u16 << (precision - 1); 64];
        assert_eq!(
            dicos::codec_registry::decode_frame(&frame, 8, 8, uid).unwrap(),
            expected
        );
        assert_eq!(
            dicos::codec_registry::decode_frame_sniffed(&frame, 8, 8).unwrap(),
            expected
        );
    }
}
