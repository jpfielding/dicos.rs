#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_rgba, encode_jpeg_xl_gray, img::Image, JpegXlAnimation, JpegXlProgressiveDecoder,
};

fn animation() -> Vec<u8> {
    let layer = |v| Image::new(13, 7, [v, 121u8, 175, 93]);
    JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    }
    .encode_rgba(&[(&layer(23), 1), (&layer(109), 2), (&layer(251), 3)], 8)
    .unwrap()
}

#[test]
fn split_headers_and_entropy_at_every_byte() {
    let pixels = Image::from_data(11, 7, (0..77u16).map(|i| i * 53).collect()).unwrap();
    let bytes = encode_jpeg_xl_gray(&pixels, 12).unwrap();
    let expected = decode_jpeg_xl_rgba(&bytes, 0).unwrap();
    for end in 0..bytes.len() {
        let mut dec = JpegXlProgressiveDecoder::new();
        assert!(dec.image().is_none());
        assert!(!dec.flush().unwrap());
        let used = dec.feed(&bytes[..end]).unwrap();
        assert!(used <= end);
        assert!(!dec.frame_complete());
        assert!(dec.finish().is_err());
        if dec.flush().unwrap() {
            let preview = dec.image().unwrap();
            assert_eq!((preview.width(), preview.height()), (11, 7));
        }
        let rest = &bytes[used..];
        assert_eq!(dec.feed(rest).unwrap(), rest.len());
        assert!(dec.frame_complete());
        assert!(dec.is_finished());
        assert!(!dec.flush().unwrap());
        assert_eq!(dec.image().unwrap(), &expected);
        dec.finish().unwrap();
    }
}

#[test]
fn incremental_and_whole_animation_stop_at_each_frame() {
    let data = animation();
    let start = data.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let fragments = dicos::with_jpeg_xl_parts(&data, 13).unwrap();
    let joined = dicos::with_jpeg_xl_codestream_box(&fragments).unwrap();
    assert_eq!(joined, data);
    for input in [&data[..], &data[start..], &fragments] {
        check_animation(input);
    }
}

fn check_animation(data: &[u8]) {
    let frames = dicos::decode_jpeg_xl_frames(data, 0..3).unwrap();
    for step in [1, 7, 31, data.len()] {
        let mut dec = JpegXlProgressiveDecoder::new();
        let (mut start, mut end, mut frame) = (0, 0, 0);
        let mut buffer = None;
        while !dec.is_finished() {
            end = (end + step).min(data.len());
            let used = dec.feed(&data[start..end]).unwrap();
            assert!(used <= end - start);
            start += used;
            if dec.frame_complete() {
                let image = dec.image().unwrap();
                assert_eq!(image, &frames[frame].rgba);
                assert_eq!(dec.dimensions(), Some((13, 7)));
                assert_eq!(dec.frame_name(), Some(""));
                assert_eq!(dec.animation().unwrap().ticks_per_second_numerator, 24);
                assert_eq!(
                    dec.frame_duration(),
                    Some(std::time::Duration::from_secs_f64(
                        (frame + 1) as f64 / 24.0
                    ))
                );
                // The borrow ends before feeding the next frame.
                assert_eq!(
                    *buffer.get_or_insert(image.data().as_ptr()),
                    image.data().as_ptr()
                );
                frame += 1;
                assert_eq!(dec.finish().is_ok(), frame == 3);
            } else {
                assert!(used > 0 || end < data.len(), "decoder stalled at {start}");
                dec.flush().unwrap();
            }
        }
        assert_eq!(frame, 3);
        assert_eq!(dec.feed(&[1, 2, 3]).unwrap(), 0);
        assert_eq!(dec.image().unwrap(), &frames[2].rgba);
    }
}

#[test]
fn malformed_input_cannot_complete() {
    let mut decoder = JpegXlProgressiveDecoder::new();
    assert!(decoder.feed(&[0; 128]).is_err());
    assert!(decoder.feed(&animation()).is_err());
    assert!(decoder.flush().is_err());
    assert!(!decoder.is_finished());
    assert!(decoder.finish().is_err());
    assert!(decoder.image().is_none());
}
