#![cfg(feature = "encode")]
//! Check parallel tile assembly against OpenJPEG and the original sample grid.
use jpeg2k::{
    encode_planar64_parallel, tile_part_index, ComponentPlane, DecodeOptions, Jpeg2kOptions,
    PacketHeaders, PlanarImage,
};
use std::{fs, process::Command};

#[test]
fn openjpeg_reads_parallel_tiles() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }

    let image = PlanarImage {
        width: 37,
        height: 35,
        origin: (5, 7),
        components: vec![ComponentPlane {
            width: 37,
            height: 35,
            precision: 12,
            signed: false,
            sampling: (1, 1),
            samples: (0..37 * 35u64).map(|i| (i * 3571 + i * i) % 4096).collect(),
        }],
    };
    let expected: Vec<_> = image.components[0]
        .samples
        .iter()
        .flat_map(|&v| (v as u16).to_be_bytes())
        .collect();
    let mut opts = Jpeg2kOptions::default();
    opts.image_origin = image.origin;
    opts.tile_origin = (2, 3);
    opts.tile_width = 16;
    opts.tile_height = 16;
    opts.num_decomp_levels = 2;
    opts.tlm = true;
    for mode in [
        PacketHeaders::TilePart,
        PacketHeaders::Main,
        PacketHeaders::Inline,
    ] {
        opts.packet_headers = mode;
        let mut data = Vec::new();
        encode_planar64_parallel(&image, &opts, 4, &mut data).unwrap();
        assert_eq!(
            tile_part_index(&data, DecodeOptions::default())
                .unwrap()
                .len(),
            9
        );

        let dir = std::env::temp_dir().join(format!("dicos_j2k_parallel_{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("parallel.j2k"), data).unwrap();
        let output = Command::new("opj_decompress")
            .current_dir(&dir)
            .args(["-i", "parallel.j2k", "-o", "decoded.pgm"])
            .output()
            .unwrap();
        let decoded = fs::read(dir.join("decoded.pgm"));
        fs::remove_dir_all(dir).unwrap();
        assert!(output.status.success(), "{output:?}");
        let decoded = decoded.unwrap();
        let (header, pixels) = decoded.split_at(decoded.len() - expected.len());
        assert!(header.starts_with(b"P5\n"));
        assert!(header.ends_with(b"37 35\n4095\n"));
        assert_eq!(pixels, expected);
    }
}
