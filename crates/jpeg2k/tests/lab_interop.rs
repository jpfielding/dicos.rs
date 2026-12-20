#![cfg(feature = "encode")]
//! CIELab color enumeration 14 with and without explicit parameters.
use jpeg2k::{
    decode_rgb, encode_jp2_planar, encode_jpx, ComponentPlane, Jp2ColorSpace, Jpeg2kOptions,
    JpxFile, JpxLab, JpxLayer, PlanarImage,
};
use std::{fs, process::Command};

const LAB: [[u16; 3]; 8] = [
    [0, 128, 96],
    [255, 128, 96],
    [128, 128, 96],
    [110, 170, 155],
    [155, 74, 63],
    [224, 99, 123],
    [127, 0, 255],
    [110, 255, 0],
];

fn d50() -> Vec<u8> {
    [100u32, 0, 255, 128, 255, 128, 0x443530]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect()
}

fn fixture(ep: &[u8]) -> Vec<u8> {
    let image = PlanarImage {
        width: 8,
        height: 1,
        origin: (0, 0),
        components: (0..3)
            .map(|c| ComponentPlane {
                width: 8,
                height: 1,
                sampling: (1, 1),
                precision: 8,
                signed: false,
                samples: LAB.iter().map(|p| p[c]).collect(),
            })
            .collect(),
    };
    let mut bytes = Vec::new();
    let mut options = Jpeg2kOptions::default();
    options.num_decomp_levels = 0;
    encode_jp2_planar(&image, Jp2ColorSpace::Srgb, &options, &mut bytes).unwrap();
    for tag in [b"jp2h", b"colr"] {
        let i = bytes.windows(4).position(|w| w == tag).unwrap();
        let len = u32::from_be_bytes(bytes[i - 4..i].try_into().unwrap());
        bytes[i - 4..i].copy_from_slice(&(len + ep.len() as u32).to_be_bytes());
        if tag == b"colr" {
            bytes[i + 10] = 14;
            bytes.splice(i + 11..i + 11, ep.iter().copied());
        }
    }
    bytes
}

fn check(rgb: &[[u16; 3]], reference: &[[u16; 3]]) {
    assert_eq!(rgb.len(), LAB.len());
    assert_eq!(reference.len(), LAB.len());
    // OpenJPEG renders Lab through Little CMS to 16 bits. Round to
    // the original 8-bit precision and compare every channel exactly.
    for (i, (pixel, expected)) in rgb.iter().zip(reference).enumerate() {
        let expected = expected.map(|v| ((u32::from(v) + 128) / 257) as u16);
        assert_eq!(*pixel, expected, "pixel {i}");
    }
}

fn verify(ep: &[u8], reference: &[[u16; 3]]) {
    let data = fixture(ep);
    let rgb = decode_rgb(&data, 8, 1, Default::default()).unwrap();
    check(&rgb, reference);
    let start = data.windows(4).position(|tag| tag == b"jp2c").unwrap() + 4;
    let mut layer = JpxLayer::new(&data[start..]);
    layer.cielab = Some(if ep.is_empty() {
        JpxLab::Default
    } else {
        JpxLab::Custom {
            ranges: [100, 255, 255],
            offsets: [0, 128, 128],
            illuminant: *b"\0D50",
        }
    });
    let mut jpx = Vec::new();
    encode_jpx(&[layer], 8, 1, None, &mut jpx).unwrap();
    let file = JpxFile::parse(&jpx).unwrap();
    let pixels = file
        .decode_layer_rgba(0, jpx.len(), Default::default())
        .unwrap();
    assert_eq!(pixels.len(), rgb.len());
    for (pixel, &[r, g, b]) in pixels.iter().zip(&rgb) {
        assert_eq!(*pixel, [r, g, b, 255]);
    }
    if std::env::var_os("DICOS_INTEROP").is_some() {
        // OpenJPEG decodes the default image in the JPX header.
        for input in [&data, &jpx] {
            check_openjpeg(input, &rgb, ep.len());
        }
    }
}

fn check_openjpeg(data: &[u8], rgb: &[[u16; 3]], id: usize) {
    let dir = std::env::temp_dir().join(format!("dicos_lab_{}_{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("lab.jp2"), data).unwrap();
    let result = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "lab.jp2", "-o", "lab.ppm"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let bytes = fs::read(dir.join("lab.ppm")).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let (header, body) = bytes.split_at(bytes.len() - LAB.len() * 6);
    assert!(
        header.starts_with(b"P6\n") && header.ends_with(b"8 1\n65535\n"),
        "requires OpenJPEG with Little CMS"
    );
    let pixels: Vec<_> = body
        .chunks_exact(6)
        .map(|p| std::array::from_fn(|i| u16::from_be_bytes([p[2 * i], p[2 * i + 1]])))
        .collect();
    check(rgb, &pixels);
}

// Reference pixels from opj_decompress 2.5.4 with Little CMS.
#[test]
fn default_lab() {
    verify(
        &[],
        &[
            [0, 0, 0],
            [65535, 65535, 65535],
            [30688, 30688, 30688],
            [39646, 20972, 5275],
            [0, 42374, 49150],
            [49870, 59238, 45947],
            [0, 37688, 0],
            [45991, 0, 59352],
        ],
    );
}

#[test]
fn explicit_d50() {
    verify(
        &d50(),
        &[
            [0, 618, 12583],
            [58500, 65535, 65535],
            [23230, 31117, 44689],
            [43452, 17467, 15430],
            [0, 44650, 65535],
            [38128, 60765, 58735],
            [0, 39436, 0],
            [48919, 0, 65535],
        ],
    );
}

#[test]
fn invalid_lab_parameters() {
    let mut ep = d50();
    ep.push(0);
    for n in [1, 24, 27, 29] {
        assert!(decode_rgb(&fixture(&ep[..n]), 8, 1, Default::default()).is_err());
    }
    ep[24..28].copy_from_slice(b"????");
    assert!(decode_rgb(&fixture(&ep[..28]), 8, 1, Default::default()).is_err());
}
