#![cfg(feature = "encode")]
//! Set CPLUS_INCLUDE_PATH and LIBRARY_PATH for a non-system CharLS 3 build.
use jpegls::{encode_image, read_header, EncodeOptions, InterleaveMode::*, Region};
use std::{fs, path::PathBuf, process::Command};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires CharLS 3 and a C++17 compiler"]
fn destination_spans_match_charls() {
    let temp = Temp(std::env::temp_dir().join(format!("dicos-charls-span-{}", std::process::id())));
    fs::create_dir(&temp.0).unwrap();
    let src = temp.0.join("size.cpp");
    let exe = temp.0.join("size");
    let input = temp.0.join("frame.jls");
    fs::write(
        &src,
        r#"
#include <charls/charls.hpp>
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <vector>
static_assert(CHARLS_VERSION_MAJOR >= 3);
int main(int, char** argv) {
    std::ifstream file(argv[1], std::ios::binary);
    const std::vector<char> frame{std::istreambuf_iterator<char>{file}, {}};
    charls::jpegls_decoder decoder;
    decoder.source(frame).read_header();
    std::cout << decoder.get_destination_size() << ' '
              << decoder.get_destination_size(std::stoul(argv[2]));
}
"#,
    )
    .unwrap();
    assert!(Command::new("c++")
        .arg("-std=c++17")
        .arg(&src)
        .args(["-lcharls", "-o"])
        .arg(&exe)
        .status()
        .unwrap()
        .success());

    let region = Region {
        x: 2,
        y: 1,
        width: 3,
        height: 2,
    };
    for bits in [8u8, 12, 16] {
        let bytes = usize::from(bits.div_ceil(8));
        for (channels, layout) in [(1, Planar), (3, Planar), (3, Line), (3, Sample)] {
            let mut options = EncodeOptions::default();
            options.precision = Some(bits);
            options.interleave_mode = layout;
            let frame = |w: u32, h: u32| {
                let mut data = Vec::new();
                let pixels = vec![17; (w * h) as usize * usize::from(channels)];
                encode_image(&pixels, w, h, channels, &options, &mut data).unwrap();
                data
            };
            let full = frame(7, 5);
            let header = read_header(&full).unwrap();
            // CharLS sizes whole frames. Use an equivalent smaller frame for the crop.
            // Line and sample output have the same number of samples per row.
            for crop in [false, true] {
                let width = if crop { region.width } else { header.width };
                let row = width as usize
                    * if layout == Planar {
                        1
                    } else {
                        usize::from(channels)
                    };
                let padded = row + 5;
                if crop {
                    fs::write(&input, frame(region.width, region.height)).unwrap();
                } else {
                    fs::write(&input, &full).unwrap();
                }
                let output = Command::new(&exe)
                    .arg(&input)
                    .arg((padded * bytes).to_string())
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let span = |stride| {
                    if crop {
                        header.region_destination_len(region, layout, stride)
                    } else {
                        header.destination_len(layout, stride)
                    }
                    .unwrap()
                        * bytes
                };
                assert_eq!(span(None), span(Some(row)));
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    format!("{} {}", span(None), span(Some(padded))),
                    "{bits} bits, {channels} channels, {layout:?}, crop={crop}"
                );
            }
        }
    }
}
