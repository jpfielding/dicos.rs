//! Independent JPX layer and composition rendering against known pixels.
use jpeg2000_decoder::{
    inspect_jpx_layers, render_jpx_composition, render_jpx_frame, render_jpx_layer,
};
use jpeg2k::{
    encode_gray64, encode_jpx, encode_jpx_legacy_timing, encode_rgb64, Jpeg2kOptions, JpxFile,
    JpxLayer,
};
use std::time::Duration;

fn eight_bit() -> Jpeg2kOptions {
    let mut options = Jpeg2kOptions::default();
    options.precision = 8;
    options.num_decomp_levels = 0;
    options
}

fn gray(values: &[u64]) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode_gray64(values, values.len() as u32, 1, &eight_bit(), &mut bytes).unwrap();
    bytes
}

#[test]
fn registered_opacity_and_offset() {
    let base = gray(&[9, 20, 40]);
    for (premultiplied, white) in [(false, 255), (true, 128)] {
        let overlay = gray(&[white, 0]);
        let opacity = gray(&[128, 255]);
        let a = JpxLayer::new(&base);
        let mut b = JpxLayer::new(&overlay);
        b.alpha_codestream = Some(&opacity);
        b.premultiplied = premultiplied;
        b.offset = (1, 0);
        let mut out = Vec::new();
        encode_jpx(&[a, b], 3, 1, Some(1), &mut out).unwrap();

        let info = inspect_jpx_layers(&out, &Default::default()).unwrap();
        assert_eq!(info.layers().len(), 2);
        let opts = Default::default();
        let top = render_jpx_layer(&out, 1, &opts).unwrap();
        assert_eq!(top.precision(), 16);
        assert_eq!(top.channel(0).unwrap().samples(), [white as u16 * 257, 0]);
        assert_eq!(top.channel(1).unwrap().samples(), [128 * 257, 65535]);

        let result = render_jpx_composition(&out, &opts).unwrap();
        assert_eq!((result.width(), result.height()), (3, 1));
        // White at 128/255 over gray 20/255, rounded to 16 bits.
        let mix = ((255u32 * 128 + 20 * 127) * 257 + 127) / 255;
        assert_eq!(
            result.channel(0).unwrap().samples(),
            [9 * 257, mix as u16, 0]
        );
        assert_eq!(result.channel(1).unwrap().samples(), [65535; 3]);
    }
}

#[test]
fn cropped_and_scaled_rgb() {
    let mut stream = Vec::new();
    let pixels = [[255, 0, 0], [0, 3, 5], [7, 11, 13]];
    encode_rgb64(&pixels, 3, 1, &eight_bit(), &mut stream).unwrap();
    let mut layer = JpxLayer::new(&stream);
    layer.crop = Some((1, 0, 2, 1));
    layer.size = Some((4, 1));
    let mut out = Vec::new();
    encode_jpx(&[layer], 4, 1, Some(0), &mut out).unwrap();
    let image = render_jpx_composition(&out, &Default::default()).unwrap();
    assert_eq!((image.width(), image.height()), (4, 1));
    for c in 0..3 {
        let expected = [pixels[1], pixels[1], pixels[2], pixels[2]].map(|p| p[c] as u16 * 257);
        assert_eq!(image.channel(c as u16).unwrap().samples(), expected);
    }
}

#[test]
fn timed_overlay_matches_both_timing_encodings() {
    let base = gray(&[9, 20, 40]);
    let overlay = gray(&[255, 0]);
    let mut a = JpxLayer::new(&base);
    a.duration = Some(Duration::from_millis(10));
    let mut b = JpxLayer::new(&overlay);
    b.duration = Some(Duration::from_millis(20));
    b.offset = (1, 0);
    let mut out = Vec::new();
    encode_jpx(&[a, b], 3, 1, Some(1), &mut out).unwrap();

    // T.801 Table M.38 uses 0x08 for LIFE. jpeg2000-decoder 0.3.2
    // expects 0x04, so supply the legacy writer's output directly.
    let mut legacy = Vec::new();
    encode_jpx_legacy_timing(&[a, b], 3, 1, Some(1), &mut legacy).unwrap();
    // Check each complete current instruction against the expected wire
    // fields. Only the LIFE flag may differ anywhere in the legacy file.
    let mut adapted = out.clone();
    let mut positions = out
        .windows(4)
        .enumerate()
        .filter_map(|(i, tag)| (tag == b"inst").then_some(i));
    for (tick, x, width) in [(10u32, 0, 3), (20, 1, 2)] {
        let i = positions.next().unwrap();
        let fields = [
            40,
            u32::from_be_bytes(*b"inst"),
            0x000b_0000,
            tick,
            x,
            0,
            width,
            1,
            0x8000_0001,
            0,
        ];
        let expected: Vec<u8> = fields.into_iter().flat_map(u32::to_be_bytes).collect();
        assert_eq!(&out[i - 4..i + 36], expected);
        adapted[i + 5] = 0x07;
    }
    assert_eq!(positions.next(), None);
    assert_eq!(adapted, legacy);
    let local = [&out, &legacy].map(|bytes| {
        let file = JpxFile::parse(bytes).unwrap();
        let pass = file
            .animation(bytes.len(), 2, Default::default())
            .unwrap()
            .unwrap();
        assert_eq!(pass.dimensions(), (3, 1));
        assert_eq!(pass.repetitions(), Some(1));
        let frames = pass.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(frames.len(), 2);
        frames
    });

    let info = inspect_jpx_layers(&legacy, &Default::default()).unwrap();
    let frames = info.composition().unwrap().frames();
    assert_eq!(frames.len(), 2);
    for (i, (start, duration, expected)) in [(0, 10, [9, 20, 40]), (10, 20, [9, 255, 0])]
        .into_iter()
        .enumerate()
    {
        assert_eq!(frames[i].start_milliseconds(), start);
        assert_eq!(frames[i].duration_milliseconds(), duration);
        let image = render_jpx_frame(&legacy, i, &Default::default()).unwrap();
        assert_eq!(
            image.channel(0).unwrap().samples(),
            expected.map(|v| v * 257)
        );
        let alpha = image.channel(1).unwrap().samples();
        assert_eq!(alpha, [65535; 3]);
        let gray = image.channel(0).unwrap().samples();
        let rgba = std::array::from_fn::<_, 3, _>(|j| [gray[j], gray[j], gray[j], alpha[j]]);
        for decoded in &local {
            assert_eq!(decoded[i].start, Some(Duration::from_millis(start)));
            assert_eq!(
                decoded[i].duration,
                Some(Duration::from_millis(duration.into()))
            );
            assert_eq!(decoded[i].pixels, rgba);
        }
    }
}

// jpeg2000-decoder 0.3.2 rejects the orientation flag (0x40). Give its
// compositor a physically oriented crop with the same scaling and offset.
#[test]
fn oriented_rgb_and_alpha_match_preoriented_composition() {
    use jpeg2k::JpxOrientation::*;
    let pixels = std::array::from_fn::<_, 8, _>(|i| [i as u64 * 33, 255 - i as u64 * 30, 80]);
    let alpha = [0, 255, 128, 64, 0, 32, 192, 255];
    let streams = |indices: &[usize], width| {
        let mut rgb = Vec::new();
        let mut mask = Vec::new();
        let height = indices.len() as u32 / width;
        let colors: Vec<_> = indices.iter().map(|&i| pixels[i]).collect();
        let opacity: Vec<_> = indices.iter().map(|&i| alpha[i]).collect();
        encode_rgb64(&colors, width, height, &eight_bit(), &mut rgb).unwrap();
        encode_gray64(&opacity, width, height, &eight_bit(), &mut mask).unwrap();
        (rgb, mask)
    };
    let (rgb, mask) = streams(&[0, 1, 2, 3, 4, 5, 6, 7], 4);
    let mut base = Vec::new();
    encode_rgb64(&[[5, 9, 15]; 49], 7, 7, &eight_bit(), &mut base).unwrap();
    for (code, orientation, width, order) in [
        (0u32, Identity, 3, [1, 2, 3, 5, 6, 7]),
        (2u32, Rotate90, 2, [5, 1, 6, 2, 7, 3]),
        (3u32, Rotate180, 3, [7, 6, 5, 3, 2, 1]),
        (4u32, Rotate270, 2, [3, 7, 2, 6, 1, 5]),
        (17u32, FlipHorizontal, 3, [3, 2, 1, 7, 6, 5]),
        (18u32, Transpose, 2, [1, 5, 2, 6, 3, 7]),
        (19u32, FlipVertical, 3, [5, 6, 7, 1, 2, 3]),
        (20u32, Transverse, 2, [7, 3, 6, 2, 5, 1]),
    ] {
        let mut top = JpxLayer::new(&rgb);
        top.alpha_codestream = Some(&mask);
        top.offset = (1, 1);
        top.size = Some((width * 2, 12 / width));
        top.crop = Some((1, 0, 3, 2));
        top.orientation = orientation;
        let mut original = Vec::new();
        encode_jpx(&[JpxLayer::new(&base), top], 7, 7, Some(1), &mut original).unwrap();
        // Verify the actual ROT field as well as the resulting image. The
        // identity draw omits ROT. Both instructions lack a LIFE field.
        let i = original
            .windows(4)
            .enumerate()
            .filter(|(_, tag)| *tag == b"inst")
            .nth(1)
            .unwrap()
            .0;
        if code == 0 {
            assert_eq!(&original[i + 4..i + 6], &[0, 0x23]);
        } else {
            assert_eq!(&original[i + 4..i + 6], &[0, 0x63]);
            assert_eq!(&original[i + 44..i + 48], &code.to_be_bytes());
        }
        let file = JpxFile::parse(&original).unwrap();
        let actual = file
            .animation(original.len(), 2, Default::default())
            .unwrap()
            .unwrap()
            .next()
            .unwrap()
            .unwrap();

        let (color, opacity) = streams(&order, width);
        let mut flat = JpxLayer::new(&color);
        flat.alpha_codestream = Some(&opacity);
        flat.offset = top.offset;
        flat.size = top.size;
        let mut reference = Vec::new();
        encode_jpx(&[JpxLayer::new(&base), flat], 7, 7, Some(1), &mut reference).unwrap();
        let image = render_jpx_composition(&reference, &Default::default()).unwrap();
        assert_eq!(actual.pixels.len(), 49);
        for (i, rgba) in actual.pixels.iter().enumerate() {
            let expected = std::array::from_fn(|c| image.channel(c as u16).unwrap().samples()[i]);
            assert_eq!(*rgba, expected, "{orientation:?} pixel {i}");
        }
    }
}
