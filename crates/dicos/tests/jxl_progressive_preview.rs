#![cfg(feature = "jpeg-xl-reference")]
use dicos::{img::Image, JpegXlBitDepth, JpegXlModularOptions, JpegXlProgressiveDecoder};

#[test]
fn embedded_preview_is_independent_of_visible_frames() {
    let blue = [0, 0, 255].map(|v| Image::new(41, 27, v));
    let red = [255, 0, 0].map(|v| Image::new(9, 5, v));
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let data = JpegXlModularOptions {
        preview: Some(&red),
        ..Default::default()
    }
    .encode(&blue, depth, &[])
    .unwrap();
    let plain = JpegXlModularOptions::default()
        .encode(&blue, depth, &[])
        .unwrap();
    let mut d = JpegXlProgressiveDecoder::with_preview();
    for bytes in [&data, &plain, &data] {
        d.reset();
        assert!(d.preview().is_none());
        let mut start = 0;
        let mut early = false;
        for end in 1..=bytes.len() {
            start += d.feed(&bytes[start..end]).unwrap();
            if !d.frame_complete() {
                d.flush().unwrap();
                if d.preview().is_some() {
                    assert_eq!(d.dimensions(), Some((41, 27)));
                    assert!(d.finish().is_err());
                    early = true;
                }
            }
        }
        d.finish().unwrap();
        assert_eq!(early, bytes == &data);
        assert_eq!(
            d.preview(),
            (bytes == &data)
                .then(|| Image::new(9, 5, [1., 0., 0., 1.]))
                .as_ref()
        );
        assert_eq!(d.image().unwrap(), &Image::new(41, 27, [0., 0., 1., 1.]));
    }
    let mut skip = JpegXlProgressiveDecoder::new();
    skip.feed(&data).unwrap();
    skip.finish().unwrap();
    assert!(skip.preview().is_none());
}

#[test]
fn embedded_preview_does_not_advance_animation() {
    let blue = [0, 0, 255].map(|v| Image::new(41, 27, v));
    let green = [0, 255, 0].map(|v| Image::new(41, 27, v));
    let red = [255, 0, 0].map(|v| Image::new(9, 5, v));
    let data = JpegXlModularOptions {
        preview: Some(&red),
        ..Default::default()
    }
    .encode_animation(
        dicos::JpegXlAnimation {
            ticks_per_second_numerator: 10,
            ticks_per_second_denominator: 1,
            loop_count: 1,
        },
        &[(&blue[..], 1.into()), (&green[..], 2.into())],
        JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
        &[],
    )
    .unwrap();
    let mut d = JpegXlProgressiveDecoder::with_preview();
    let n = d.feed(&data).unwrap();
    assert!(d.frame_complete() && !d.is_finished());
    assert_eq!(d.image().unwrap(), &Image::new(41, 27, [0., 0., 1., 1.]));
    d.feed(&data[n..]).unwrap();
    d.finish().unwrap();
    assert_eq!(d.image().unwrap(), &Image::new(41, 27, [0., 1., 0., 1.]));
    assert_eq!(d.preview().unwrap(), &Image::new(9, 5, [1., 0., 0., 1.]));
}
