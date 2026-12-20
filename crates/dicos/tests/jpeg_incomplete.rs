#![cfg(feature = "jpegli")]

use dicos::{parse, tag, transfer, write, Dataset, GrayImage, PixelData, Value};

#[test]
fn incomplete_process_14_scan_cannot_consume_the_next_frame() {
    let images = [0, 1].map(|i| {
        GrayImage::from_data(17, 9, (0..153).map(|v| (v * 37 + i) % 256).collect()).unwrap()
    });
    for uid in [transfer::JPEG_LOSSLESS, transfer::JPEG_LOSSLESS_FIRST_ORDER] {
        for basic_table in [false, true] {
            let mut ds = Dataset::new();
            ds.set_gray_frames(&images, 8, uid).unwrap();
            let Value::PixelData(PixelData::Encapsulated { frames, offsets }) =
                &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
            else {
                panic!("expected encapsulated frames");
            };
            // Keep a complete SOS and a few entropy bytes, with no EOI.
            let first = &mut frames[0];
            let sos = first.windows(2).position(|b| b == [0xff, 0xda]).unwrap();
            let len = u16::from_be_bytes([first[sos + 2], first[sos + 3]]);
            let cut = (sos + 2 + usize::from(len) + 4).next_multiple_of(2);
            assert!(cut < first.len() - 2);
            first.truncate(cut);
            offsets.clear();
            if basic_table {
                offsets.extend([0, 8 + cut as u32]);
            }
            let mut file = Vec::new();
            write(&mut file, &ds).unwrap();
            let parsed = parse(file.as_slice()).unwrap();
            let data = parsed.pixel_data().unwrap();
            assert_eq!(data.offsets(), ds.pixel_data().unwrap().offsets());
            assert_eq!(data.encapsulated_frame(0).unwrap().len(), cut);
            assert!(parsed.gray_frame(0).is_err());
            let preview = parsed.jpeg_lossless_preview(0).unwrap();
            assert!(preview.incomplete);
            assert!(preview.valid[0][0]);
            assert!(!preview.valid[0][152]);
            for (i, &valid) in preview.valid[0].iter().enumerate() {
                assert_eq!(
                    preview.image.planes[0].samples[i],
                    if valid { images[0].data()[i] } else { 0 }
                );
            }
            assert!(!parsed.jpeg_lossless_preview(1).unwrap().incomplete);
            assert_eq!(parsed.gray_frame(1).unwrap(), images[1]);
        }
    }
}

#[test]
fn preview_resumes_after_empty_restart_interval() {
    let image =
        GrayImage::from_data(17, 9, (0..153).map(|i| (i * 37 + 1) % 256).collect()).unwrap();
    for predictor in [1, 6] {
        let mut options = jpegli::EncodeOptions::default();
        options.precision = 8;
        options.predictor = predictor;
        options.restart_interval_rows = 2;
        let mut ds = Dataset::new();
        ds.set_jpeg_lossless_gray_frames(std::slice::from_ref(&image), &options)
            .unwrap();
        let Value::PixelData(PixelData::Encapsulated { frames, .. }) =
            &mut ds.get_mut(tag::PIXEL_DATA).unwrap().value
        else {
            panic!("expected encapsulated frames");
        };
        let jpeg = &mut frames[0];
        let rst = |id| jpeg.windows(2).position(|b| b == [0xff, id]).unwrap();
        let missing = rst(0xd0) + 2..rst(0xd1);
        assert!(!missing.is_empty());
        jpeg.drain(missing);
        assert!(ds.gray_frame(0).is_err());
        let preview = ds.jpeg_lossless_preview(0).unwrap();
        assert!(preview.incomplete);
        for (i, &sample) in image.data().iter().enumerate() {
            let valid = !(2..4).contains(&(i / 17));
            assert_eq!(
                preview.valid[0][i], valid,
                "predictor {predictor}, sample {i}"
            );
            assert_eq!(
                preview.image.planes[0].samples[i],
                if valid { sample } else { 0 }
            );
        }
    }
}
