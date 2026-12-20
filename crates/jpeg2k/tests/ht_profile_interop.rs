#![cfg(feature = "encode")]
#![cfg(feature = "htj2k")]

use jpeg2k::{
    decode_planar, profile::HtProfile, read_header, ComponentPlane, DecodeOptions, PlanarImage,
    ProgressionOrder,
};
use std::{fs, process::Command};

fn check_profile(bytes: &[u8]) {
    let header = read_header(bytes).unwrap();
    assert!(header.high_throughput);
    assert_eq!(header.capabilities, 0x4000);
    assert_eq!(header.layers, 1);
    assert_eq!(header.progression, ProgressionOrder::Cprl);
    assert_eq!(header.num_decomp_levels, 3);
    assert_eq!(header.code_block_size, (32, 32));
    // Check the COD precincts and TLM before the first SOT. The two
    // encoders can choose different tile-index widths in TLM.
    let mut offset = 2;
    let mut tlm = false;
    while bytes[offset..offset + 2] != [0xff, 0x90] {
        let len = usize::from(u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]));
        assert!(len >= 2);
        match bytes[offset + 1] {
            0x52 => assert_eq!(
                &bytes[offset + 14..offset + 2 + len],
                &[0x77, 0x88, 0x88, 0x88]
            ),
            0x55 => tlm = true,
            _ => {}
        }
        offset += 2 + len;
    }
    assert!(tlm);
    for part in 0..3 {
        assert_eq!(&bytes[offset..offset + 2], &[0xff, 0x90]);
        assert_eq!(&bytes[offset + 10..offset + 12], &[part, 3]);
        offset += u32::from_be_bytes(bytes[offset + 6..offset + 10].try_into().unwrap()) as usize;
    }
    assert_eq!(&bytes[offset..], &[0xff, 0xd9]);
}

#[test]
fn reversible_profiles_match_openjph_in_both_directions() {
    if std::env::var_os("DICOS_OPENJPH_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("jpeg2k-ht-profile-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (preset, name, dx) in [
        (HtProfile::Broadcast, "BROADCAST", 2u8),
        (HtProfile::Imf, "IMF", 1),
    ] {
        let image = PlanarImage {
            width: 65,
            height: 49,
            origin: (0, 0),
            components: [1, dx, dx]
                .into_iter()
                .zip(0..)
                .map(|(step, c)| {
                    let width = 65u32.div_ceil(u32::from(step));
                    ComponentPlane {
                        width,
                        height: 49,
                        precision: 8,
                        signed: false,
                        sampling: (step, 1),
                        samples: (0..width * 49)
                            .map(|i| ((i * (17 + c * 6) + i / width + c * 71) % 256) as u16)
                            .collect(),
                    }
                })
                .collect(),
        };
        let pixels: Vec<_> = image
            .components
            .iter()
            .flat_map(|p| p.samples.iter().map(|&s| s as u8))
            .collect();
        fs::write(dir.join("input.yuv"), &pixels).unwrap();
        let options = preset.options(3).unwrap();
        let rust = preset.encode(&image, &options).unwrap();
        fs::write(dir.join("rust.j2c"), &rust).unwrap();
        let expand = Command::new("ojph_expand")
            .current_dir(&dir)
            .args(["-i", "rust.j2c", "-o", "decoded.yuv"])
            .output()
            .unwrap();
        assert!(expand.status.success(), "{name}: {expand:?}");
        let reference = fs::read(dir.join("decoded.yuv")).unwrap();
        fs::remove_file(dir.join("decoded.yuv")).unwrap();
        assert!(
            reference == pixels,
            "{name}: OpenJPH decoded different samples"
        );
        let compress = Command::new("ojph_compress")
            .current_dir(&dir)
            .args([
                "-i",
                "input.yuv",
                "-o",
                "peer.j2c",
                "-dims",
                "{65,49}",
                "-num_comps",
                "3",
                "-signed",
                "false,false,false",
                "-bit_depth",
                "8,8,8",
                "-downsamp",
                &format!("{{1,1}},{{{dx},1}},{{{dx},1}}"),
                "-reversible",
                "true",
                "-prog_order",
                "CPRL",
                "-num_decomps",
                "3",
                "-precincts",
                "{128,128},{256,256}",
                "-block_size",
                "{32,32}",
                "-profile",
                name,
            ])
            .output()
            .unwrap();
        assert!(compress.status.success(), "{name}: {compress:?}");
        let peer = fs::read(dir.join("peer.j2c")).unwrap();
        fs::remove_file(dir.join("peer.j2c")).unwrap();
        let mut decode = DecodeOptions::default();
        decode.high_throughput = true;
        let decoded = decode_planar(&peer, decode).unwrap();
        assert!(decoded == image, "{name}: Rust decoded a different image");
        check_profile(&peer);
        check_profile(&rust);
    }
    fs::remove_dir_all(dir).unwrap();
}
