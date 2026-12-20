use super::{dataset, transcode};
use dicos::{transfer, RgbImage};
use jpegls::InterleaveMode;

#[test]
#[ignore = "requires DCMTK JPEG, JPEG-LS and RLE tools"]
fn lossless_rgb_both_directions() {
    for bits in [8, 12, 16] {
        let frames = [0, 1].map(|frame| {
            let pixels = (0..37 * 19u32)
                .map(|i| {
                    [251, 907, 40503]
                        .map(|step| ((i * step + frame * 257 + step) & ((1 << bits) - 1)) as u16)
                })
                .collect();
            RgbImage::from_data(37, 19, pixels).unwrap()
        });
        let mut native = dataset();
        native
            .set_rgb_frames(&frames, bits, transfer::EXPLICIT_VR_LITTLE_ENDIAN)
            .unwrap();
        for (uid, encoder, args, decoder, mode) in [
            (transfer::RLE_LOSSLESS, "dcmcrle", &[][..], "dcmdrle", None),
            (
                transfer::JPEG_LOSSLESS_FIRST_ORDER,
                "dcmcjpeg",
                &["+e1"][..],
                "dcmdjpeg",
                None,
            ),
            (
                transfer::JPEG_LOSSLESS,
                "dcmcjpeg",
                &["+el", "+sv", "6"][..],
                "dcmdjpeg",
                None,
            ),
            (
                transfer::JPEG_LS_LOSSLESS,
                "dcmcjpls",
                &["+el", "+il"][..],
                "dcmdjpls",
                Some(InterleaveMode::Line),
            ),
            (
                transfer::JPEG_LS_LOSSLESS,
                "dcmcjpls",
                &["+el", "+is"][..],
                "dcmdjpls",
                Some(InterleaveMode::Sample),
            ),
        ] {
            let from_dcmtk = transcode(encoder, args, &native);
            assert_eq!(from_dcmtk.transfer_syntax().uid(), uid);
            let mut rust = dataset();
            if let Some(mode) = mode {
                rust.set_jpegls_rgb_frames(&frames, bits, mode).unwrap();
            } else {
                rust.set_rgb_frames(&frames, bits, uid).unwrap();
            }
            assert_eq!(rust.transfer_syntax().uid(), uid);
            let from_rust = transcode(decoder, &[], &rust);
            assert!(!from_rust.is_encapsulated());
            for (i, expected) in frames.iter().enumerate() {
                if let Some(mode) = mode {
                    for ds in [&from_dcmtk, &rust] {
                        let data = ds.pixel_data().unwrap().encapsulated_frame(i).unwrap();
                        let header = jpegls::read_header(data).unwrap();
                        assert_eq!(header.first_scan.interleave_mode, mode);
                    }
                }
                assert_eq!(
                    &from_dcmtk.rgb_frame(i).unwrap(),
                    expected,
                    "{encoder} {args:?} {bits} frame {i}"
                );
                assert_eq!(
                    &from_rust.rgb_frame(i).unwrap(),
                    expected,
                    "{decoder} {args:?} {bits} frame {i}"
                );
            }
        }
    }
}
