#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{read_coefficients, Color, ComponentQuantization, DctOptions},
    jpeg_markers::read_header,
    transfer::JPEG_EXTENDED,
    RgbImage,
};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn quantization() -> ComponentQuantization {
    ComponentQuantization {
        tables: (0..3)
            .map(|slot| std::array::from_fn(|i| (i % 23 + slot * 27 + 3) as u16))
            .collect(),
        slots: vec![2, 0, 1],
    }
}

fn slots(data: &[u8]) -> Vec<u8> {
    read_header(data)
        .unwrap()
        .components
        .into_iter()
        .map(|c| c.quantization_table)
        .collect()
}

#[test]
fn component_tables_match_cjpeg() {
    let base = quantization();
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let image = RgbImage::from_data(
            31,
            19,
            (0..31 * 19u32)
                .map(|i| [83, 237, 719].map(|n| ((n * i + i * i) as u16) & max))
                .collect(),
        )
        .unwrap();
        for color in [Color::Rgb, Color::Ycbcr420] {
            for (qualities, baseline) in
                [(&[][..], false), (&[7, 93], false), (&[0, 63, 100], true)]
            {
                let q = if qualities.is_empty() {
                    base.clone()
                } else {
                    base.scaled_for_qualities(qualities, baseline).unwrap()
                };
                let mut opts = DctOptions::new(bits, 93);
                opts.component_quantization = Some(q.clone());
                let jpeg = opts.encode_rgb(&image, JPEG_EXTENDED, color).unwrap();
                assert_eq!(slots(&jpeg), q.slots);
                let planes = read_coefficients(&jpeg).unwrap();
                for (p, &slot) in planes.iter().zip(&q.slots) {
                    assert_eq!(p.quantization, q.tables[slot as usize]);
                }
                if std::env::var_os("DICOS_INTEROP").is_none() {
                    continue;
                }
                let path =
                    std::env::temp_dir().join(format!("dicos-qslots-{}.txt", std::process::id()));
                let mut file = fs::File::create_new(&path).unwrap();
                for table in &base.tables {
                    for entry in table {
                        writeln!(file, "{entry}").unwrap();
                    }
                }
                drop(file);
                let mut ppm = format!("P6\n31 19\n{max}\n").into_bytes();
                for sample in image.data().as_flattened() {
                    ppm.extend(&sample.to_be_bytes()[usize::from(bits == 8)..]);
                }
                let mut cmd = Command::new("cjpeg");
                if matches!(color, Color::Rgb) {
                    cmd.arg("-rgb");
                }
                if baseline {
                    cmd.arg("-baseline");
                }
                if !qualities.is_empty() {
                    cmd.arg("-quality").arg(
                        qualities
                            .iter()
                            .map(u8::to_string)
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                }
                let mut child = cmd
                    .args(["-precision", &bits.to_string(), "-qtables"])
                    .arg(&path)
                    .args(["-qslots", "2,0,1"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&ppm).unwrap();
                let out = child.wait_with_output().unwrap();
                fs::remove_file(path).unwrap();
                assert!(out.status.success());
                assert_eq!(slots(&out.stdout), q.slots);
                assert!(
                    planes == read_coefficients(&out.stdout).unwrap(),
                    "{bits} {color:?} {qualities:?}"
                );
            }
        }
    }
}

#[test]
fn reject_invalid_component_tables() {
    let image = RgbImage::new(8, 8, [35, 60, 97]);
    for case in 0..7 {
        let mut opts = DctOptions::new(8, 90);
        let mut q = quantization();
        match case {
            0 => q.tables[2][37] = 0,
            1 => q.slots[1] = 3,
            2 => q.slots.truncate(2),
            3 => q.slots.push(1),
            4 => opts.quant_tables = Some([[1; 64]; 2]),
            5 => q.tables.clear(),
            _ => q.tables.resize(5, [1; 64]),
        }
        opts.component_quantization = Some(q);
        assert!(
            opts.encode_rgb(&image, JPEG_EXTENDED, Color::Rgb).is_err(),
            "case {case}"
        );
    }
}

#[test]
fn sparse_and_duplicate_slots_survive_process_changes() {
    use dicos::transfer::*;
    let image = RgbImage::from_data(
        29,
        19,
        (0..29 * 19u16)
            .map(|x| [x % 256, x * 7 % 256, x * 31 % 256])
            .collect(),
    )
    .unwrap();
    let mut opts = DctOptions::new(8, 90);
    opts.component_quantization = Some(ComponentQuantization {
        tables: vec![[8; 64], [13; 64], [8; 64], [41; 64]],
        slots: vec![2, 0, 3],
    });
    opts.restart_interval = 2;
    let mut reference = None;
    for uid in [
        JPEG_BASELINE,
        JPEG_EXTENDED,
        JPEG_EXTENDED_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION,
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    ] {
        let bytes = opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
        assert_eq!(slots(&bytes), [2, 0, 3]);
        let planes = read_coefficients(&bytes).unwrap();
        if let Some(expected) = &reference {
            assert_eq!(expected, &planes);
        } else {
            reference = Some(planes);
        }
        dicos::jpeg_extended::decode_rgb(&bytes, 29, 19).unwrap();
    }
}

#[test]
fn arithmetic_and_quantization_selectors_are_independent() {
    use dicos::jpeg_extended::ComponentConditioning;
    use dicos::jpeg_markers::read_arithmetic_tables;
    use dicos::transfer::*;
    let rgb = RgbImage::from_data(
        29,
        19,
        (0..29 * 19u16)
            .map(|x| [x % 256, x * 7 % 256, x * 31 % 256])
            .collect(),
    )
    .unwrap();
    for layout in [None, Some(quantization())] {
        let mut opts = DctOptions::new(8, 89);
        opts.component_quantization = layout;
        opts.restart_interval = 4;
        let reference = opts
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let mut tables = ComponentConditioning {
            selectors: vec![(3, 0), (2, 3), (2, 3)],
            ..Default::default()
        };
        tables.slots[3].dc_upper = 8;
        tables.slots[3].ac_k = 23;
        opts.arithmetic_tables = Some(tables);
        assert!(opts
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .is_err());
        for uid in [
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let bytes = opts.encode_rgb(&rgb, uid, Color::Ycbcr420).unwrap();
            let dac = read_arithmetic_tables(&bytes).unwrap();
            assert_eq!(dac.dc, [None, None, Some((0, 1)), Some((0, 8))]);
            assert_eq!(dac.ac, [Some(5), None, None, Some(23)]);
            assert_eq!(slots(&bytes), slots(&reference));
            assert!(read_coefficients(&bytes).unwrap() == read_coefficients(&reference).unwrap());
        }
    }
}

#[test]
fn quality_scales_by_table_number_and_repeats_last() {
    let base = quantization();
    let scaled = base.scaled_for_qualities(&[0, 100], true).unwrap();
    assert_eq!(scaled.slots, base.slots);
    assert_eq!(scaled.tables[0][0], 150);
    assert_eq!(scaled.tables[0][10], 255);
    assert_eq!(scaled.tables[1..], [[1; 64]; 2]);
    assert_eq!(base.scaled_for_qualities(&[50], false).unwrap(), base);
    for invalid in [&[][..], &[101], &[1, 2, 3, 4]] {
        assert!(base.scaled_for_qualities(invalid, false).is_err());
    }
}
