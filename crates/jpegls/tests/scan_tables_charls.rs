#![cfg(feature = "encode")]
//! Check a mapping definition between planar scans against CharLS 3.
use jpegls::{encode_image, visit_mapping_tables, EncodeOptions, InterleaveMode, MappingTable};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires CharLS 3 and a C++17 compiler"]
fn second_scan_table_in_both_directions() {
    let pixels: Vec<u16> = (0..3 * 17 * 9).map(|i| (i * 113) % 256).collect();
    let table = MappingTable::new(
        7,
        3,
        (0..=255u8).flat_map(|x| [x, 255 - x, x ^ 37]).collect(),
    )
    .unwrap();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.interleave_mode = InterleaveMode::Planar;
    opts.mapping_tables = vec![None, Some(table.clone()), None];
    opts.mapping_tables_at_scan = true;
    let mut bytes = vec![];
    encode_image(&pixels, 17, 9, 3, &opts, &mut bytes).unwrap();
    let mut definitions = vec![];
    visit_mapping_tables(&bytes, |scan, t| definitions.push((scan, t))).unwrap();
    assert_eq!(definitions, [(1, table.clone())]);

    let dir = std::env::temp_dir().join(format!("dicos-charls-table-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("peer");
    let build = Command::new("c++")
        .args([
            "-std=c++17",
            "tests/scan_tables_charls.cpp",
            "-lcharls",
            "-o",
        ])
        .arg(&exe)
        .status()
        .unwrap();
    assert!(build.success());
    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let result = child.wait_with_output().unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success(), "{:?}", result.status);
    let expected: Vec<_> = pixels.iter().map(|&v| v as u8).collect();
    assert_eq!(&result.stdout[..pixels.len()], expected);
    let (data, stream) = result.stdout[pixels.len()..].split_at(table.as_bytes().len());
    assert_eq!(data, table.as_bytes());
    definitions.clear();
    visit_mapping_tables(stream, |scan, t| definitions.push((scan, t))).unwrap();
    assert_eq!(definitions, [(1, table)]);
    let decoded =
        jpegls::decode_mapped_image_with_options(stream, &Default::default(), &[]).unwrap();
    assert_eq!(decoded.image().samples, pixels);
    assert_eq!(decoded.tables(), opts.mapping_tables);
}
