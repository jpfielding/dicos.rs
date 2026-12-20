#![cfg(feature = "encode")]
//! Extended integer color spaces in JPX compositing layers.
use jpeg2k::{
    encode_jpx, encode_planar, ComponentPlane, Jpeg2kOptions, JpxFile, JpxLayer, JpxSource,
    PlanarImage,
};

fn stream(planes: &[[u16; 2]]) -> Vec<u8> {
    let image = PlanarImage {
        origin: (0, 0),
        width: 2,
        height: 1,
        components: planes
            .iter()
            .map(|samples| ComponentPlane {
                width: 2,
                height: 1,
                sampling: (1, 1),
                signed: false,
                precision: 8,
                samples: samples.to_vec(),
            })
            .collect(),
    };
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    let mut bytes = vec![];
    encode_planar(&image, &options, &mut bytes).unwrap();
    bytes
}

fn check(layer: JpxLayer<'_>, color: u8, expected: [[u16; 4]; 2]) {
    let mut bytes = vec![];
    encode_jpx(&[layer], 2, 1, None, &mut bytes).unwrap();
    let colr = bytes.windows(4).position(|w| w == b"colr").unwrap();
    assert_eq!(&bytes[colr + 4..colr + 11], &[1, 0, 0, 0, 0, 0, color]);
    // The reader requirements must advertise the selected color space.
    let start = bytes.windows(4).position(|w| w == b"rreq").unwrap() + 4;
    let width = usize::from(bytes[start]);
    let count = start + 1 + 2 * width;
    let n = usize::from(u16::from_be_bytes([bytes[count], bytes[count + 1]]));
    let flag = if color == 12 { 55 } else { 71 };
    assert!(bytes[count + 2..]
        .chunks_exact(2 + width)
        .take(n)
        .any(|entry| entry[..2] == [0, flag]));
    let file = JpxFile::parse(&bytes).unwrap();
    assert_eq!(
        file.decode_layer_rgba(0, bytes.len(), Default::default())
            .unwrap(),
        expected
    );
}

#[test]
fn cmyk_black_is_an_ink_and_opacity_is_optional() {
    let inks = [[255, 0], [0, 0], [0, 0], [0, 255]];
    let data = stream(&inks);
    let mut layer = JpxLayer::new(&data);
    layer.cmyk = true;
    check(layer, 12, [[0, 255, 255, 255], [0, 0, 0, 255]]);
    let alpha = stream(&[[50, 100]]);
    layer.alpha_codestream = Some(&alpha);
    let expected = [[0, 255, 255, 50], [0, 0, 0, 100]];
    check(layer, 12, expected);
    let mut planes = inks.to_vec();
    planes.push([50, 100]);
    let data = stream(&planes);
    let mut layer = JpxLayer::new(&data);
    layer.cmyk = true;
    check(layer, 12, expected);

    let streams: Vec<_> = planes.iter().map(|p| stream(&[*p])).collect();
    let sources: Vec<_> = streams
        .iter()
        .map(|codestream| JpxSource {
            codestream,
            step: (1, 1),
            offset: (0, 0),
        })
        .collect();
    let mut layer = JpxLayer::registered((1, 1), &sources);
    layer.cmyk = true;
    check(layer, 12, expected);
}

#[test]
fn cmyk_key_uses_all_inks_before_conversion() {
    let data = stream(&[[255; 2], [255; 2], [255; 2], [0, 1]]);
    let mut layer = JpxLayer::new(&data);
    layer.cmyk = true;
    layer.chroma_key = Some(&[255, 255, 255, 0]);
    check(layer, 12, [[0; 4], [0, 0, 0, 255]]);
}

#[test]
fn eycc_matches_openjpeg_rounding_with_and_without_alpha() {
    let data = stream(&[[100, 112], [30, 128], [175, 128]]);
    let mut layer = JpxLayer::new(&data);
    layer.eycc = true;
    check(layer, 24, [[166, 100, 0, 255], [112, 112, 112, 255]]);
    let alpha = stream(&[[92, 64]]);
    layer.alpha_codestream = Some(&alpha);
    check(layer, 24, [[166, 100, 0, 92], [112, 112, 112, 64]]);
}

#[test]
fn reject_inconsistent_color_layouts_before_writing() {
    let reject = |layer| {
        let mut bytes = vec![];
        assert!(encode_jpx(&[layer], 2, 1, None, &mut bytes).is_err());
        assert!(bytes.is_empty());
    };
    let rgb = stream(&[[0; 2]; 3]);
    let four = stream(&[[0; 2]; 4]);
    let gray = stream(&[[0; 2]]);
    let mut layer = JpxLayer::new(&rgb);
    layer.cmyk = true;
    reject(layer);
    layer.codestream = &four;
    layer.premultiplied = true;
    reject(layer);
    layer.premultiplied = false;
    layer.chroma_key = Some(&[0, 0, 0]);
    reject(layer);
    layer.chroma_key = None;
    layer.eycc = true;
    reject(layer);
    layer.cmyk = false;
    layer.sycc = true;
    reject(layer);
    layer.sycc = false;
    layer.codestream = &gray;
    reject(layer);
}

#[test]
fn cielab_uses_each_layers_parameters_before_composition() {
    use jpeg2k::JpxLab;
    let default = stream(&[[0, 255], [128; 2], [96; 2]]);
    let custom = stream(&[[0, 255], [128; 2], [128; 2], [37, 149]]);
    let mut first = JpxLayer::new(&default);
    first.cielab = Some(JpxLab::Default);
    first.chroma_key = Some(&[0, 128, 96]);
    let mut second = JpxLayer::new(&custom);
    second.cielab = Some(JpxLab::Custom {
        ranges: [100, 255, 255],
        offsets: [0, 128, 128],
        illuminant: *b"\0D65",
    });
    let mut bytes = vec![];
    encode_jpx(&[first, second], 2, 1, None, &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    for (i, alpha) in [[0, 255], [37, 149]].into_iter().enumerate() {
        let pixels = file
            .decode_layer_rgba(i, bytes.len(), Default::default())
            .unwrap();
        assert_eq!(pixels, [[0, 0, 0, alpha[0]], [255, 255, 255, alpha[1]]]);
    }
}

#[test]
fn cielab_unpremultiplies_before_removing_channel_offsets() {
    let data = stream(&[[85, 0], [43, 0], [32, 0], [85, 0]]);
    let mut layer = JpxLayer::new(&data);
    layer.cielab = Some(jpeg2k::JpxLab::Default);
    layer.premultiplied = true;
    let mut bytes = vec![];
    encode_jpx(&[layer], 2, 1, None, &mut bytes).unwrap();
    let file = JpxFile::parse(&bytes).unwrap();
    let pixels = file
        .decode_layer_rgba(0, bytes.len(), Default::default())
        .unwrap();
    // a* quantizes to 129 after expansion. Neutral white stays near white.
    assert!(pixels[0][..3].iter().all(|&v| v >= 253));
    assert_eq!(pixels[0][3], 85);
    assert_eq!(pixels[1], [0; 4]);
}
