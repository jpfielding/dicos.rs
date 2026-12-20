#![cfg(feature = "encode")]
//! OpenJPEG's extended enumerated colour spaces in JP2 containers.
use jpeg2k::{
    decode_rgb, decode_rgba, encode_jp2_planar, encode_jpx, ComponentPlane, Jp2ColorSpace,
    Jpeg2kOptions, JpxFile, JpxLayer, PlanarImage,
};
use std::{fs, process::Command};

fn fixture<const N: usize>(color: u8, pixels: &[[u16; N]]) -> Vec<u8> {
    let image = PlanarImage {
        width: 16,
        height: 16,
        origin: (0, 0),
        components: (0..N)
            .map(|c| ComponentPlane {
                width: 16,
                height: 16,
                sampling: (1, 1),
                precision: 8,
                signed: false,
                samples: pixels.iter().cycle().take(256).map(|p| p[c]).collect(),
            })
            .collect(),
    };
    let mut bytes = Vec::new();
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 2;
    encode_jp2_planar(&image, Jp2ColorSpace::Srgb, &options, &mut bytes).unwrap();
    let colr = bytes.windows(4).position(|w| w == b"colr").unwrap();
    bytes[colr + 10] = color;
    // The fourth sample is black ink. Remove the RGBA channel definitions.
    if N == 4 {
        let cdef = bytes.windows(4).position(|w| w == b"cdef").unwrap();
        bytes[cdef..cdef + 4].copy_from_slice(b"free");
    }
    bytes
}

// The fixed vectors below were decoded by OpenJPEG 2.5.4.
fn check(color: u8, data: &[u8], expected: &[[u16; 3]]) {
    // Rewrap the same bytes as a single JPX layer. OpenJPEG interprets
    // only its default image, so the layer is checked independently below.
    let raw = &data[data.windows(4).position(|w| w == b"jp2c").unwrap() + 4..];
    let mut layer = JpxLayer::new(raw);
    layer.cmyk = color == 12;
    layer.eycc = color == 24;
    let mut jpx = Vec::new();
    encode_jpx(&[layer], 16, 16, None, &mut jpx).unwrap();
    let file = JpxFile::parse(&jpx).unwrap();
    assert_eq!(file.codestream(0, jpx.len()).unwrap().as_ref(), raw);
    let rendered = file
        .decode_layer_rgba(0, jpx.len(), Default::default())
        .unwrap();
    if std::env::var_os("DICOS_INTEROP").is_some() {
        for input in [data, jpx.as_slice()] {
            check_openjpeg(color, input, expected);
        }
    }
    let rgb = decode_rgb(data, 16, 16, Default::default()).unwrap();
    let rgba = decode_rgba(data, 16, 16, Default::default()).unwrap();
    for (i, &[r, g, b]) in expected.iter().cycle().take(256).enumerate() {
        assert_eq!(rgb[i], [r, g, b]);
        assert_eq!(rgba[i], [r, g, b, 255]);
        assert_eq!(rendered[i], [r, g, b, 255]);
    }
}

fn check_openjpeg(color: u8, data: &[u8], expected: &[[u16; 3]]) {
    let dir = std::env::temp_dir().join(format!("dicos_color_{}_{}", std::process::id(), color));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("input.jp2"), data).unwrap();
    let result = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "input.jp2", "-o", "output.ppm"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let bytes = fs::read(dir.join("output.ppm")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(bytes.starts_with(b"P6"));
    let rgb = &bytes[bytes.len() - 256 * 3..];
    for (p, reference) in rgb.chunks_exact(3).zip(expected.iter().cycle()) {
        assert_eq!(p, reference.map(|v| v as u8));
    }
}

#[test]
fn cmyk() {
    let data = fixture(
        12,
        &[
            [0, 0, 0, 0],
            [255, 0, 0, 0],
            [0, 255, 0, 0],
            [0, 0, 255, 0],
            [0, 0, 0, 255],
            [42, 86, 175, 61],
            [201, 7, 13, 85],
        ],
    );
    check(
        12,
        &data,
        &[
            [255, 255, 255],
            [0, 255, 255],
            [255, 0, 255],
            [255, 255, 0],
            [0, 0, 0],
            [162, 128, 60],
            [35, 165, 161],
        ],
    );
}

#[test]
fn eycc() {
    let data = fixture(
        24,
        &[
            [0, 128, 128],
            [255, 128, 128],
            [115, 0, 255],
            [133, 255, 0],
            [73, 54, 67],
            [191, 125, 159],
        ],
    );
    check(
        24,
        &data,
        &[
            [0, 0, 0],
            [255, 255, 255],
            [255, 68, 0],
            [0, 181, 255],
            [0, 142, 0],
            [234, 170, 186],
        ],
    );
}
