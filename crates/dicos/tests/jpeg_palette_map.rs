#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, PaletteDither, PaletteMode},
    transfer::JPEG_EXTENDED,
};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn external_palette_dithering() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let palette: Vec<_> = (0..23u32)
            .map(|i| [17, 113, 73].map(|m| ((i * m * 257) as u16) & max))
            .collect();
        let src = Image::from_data(
            47,
            19,
            (0..47 * 19u32)
                .map(|i| [211, 29, 67].map(|m| ((i * m + i * i) as u16) & max))
                .collect(),
        )
        .unwrap();
        let jpeg = DctOptions::new(bits, 93)
            .encode_rgb(&src, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let mut previous = None;
        for (dither, flag) in [
            (PaletteDither::None, "none"),
            (PaletteDither::FloydSteinberg, "fs"),
            (PaletteDither::Ordered, "ordered"),
        ] {
            let result = DctDecodeOptions::default()
                .decode_indexed(&jpeg, 47, 19, PaletteMode::External(&palette), dither)
                .unwrap();
            assert_eq!(result.palette, palette);
            let indices = result.indices.data();
            assert_eq!(indices.len(), 47 * 19);
            assert!(indices.iter().all(|&i| usize::from(i) < palette.len()));
            if let Some(prev) = previous {
                assert_eq!(indices == prev, flag == "ordered");
            }
            previous = Some(indices.to_vec());
            if std::env::var_os("DICOS_INTEROP").is_none() {
                continue;
            }
            let map =
                std::env::temp_dir().join(format!("dicos-palette-{}.ppm", std::process::id()));
            let mut ppm = format!("P3\n{} 1\n{max}\n", palette.len());
            for [r, g, b] in &palette {
                ppm.push_str(&format!("{r} {g} {b}\n"));
            }
            fs::File::create_new(&map)
                .unwrap()
                .write_all(ppm.as_bytes())
                .unwrap();
            let mut child = Command::new("djpeg")
                .args(["-strict", "-dither", flag, "-map"])
                .arg(&map)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&jpeg).unwrap();
            let out = child.wait_with_output().unwrap();
            fs::remove_file(map).unwrap();
            assert!(out.status.success());
            let header = format!("P6\n47 19\n{max}\n");
            let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
            let mut cursor = raw;
            for (i, &index) in indices.iter().enumerate() {
                for sample in palette[usize::from(index)] {
                    let bytes = sample.to_be_bytes();
                    cursor = cursor
                        .strip_prefix(&bytes[usize::from(bits == 8)..])
                        .unwrap_or_else(|| panic!("bits={bits} dither={flag} pixel={i}"));
                }
            }
            assert!(cursor.is_empty());
        }
    }
}
