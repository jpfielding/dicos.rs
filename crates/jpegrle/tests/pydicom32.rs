//! Independent RLE checks with the locally installed pydicom 2.4.4 test data.
use jpegrle::{decode_gray32, decode_rgb32, encode_gray32, encode_rgb32};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn python(code: &str, input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("python3")
        .args(["-c", code])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

#[test]
#[ignore = "requires python3 and pydicom 2.4.4 with bundled test files"]
fn multiframe_rgb32_matches_pydicom() {
    let data = python(
        r#"
from pathlib import Path
import pydicom, sys, struct
from pydicom.encaps import generate_pixel_data_frame
from pydicom.pixel_data_handlers.rle_handler import _rle_decode_frame
path = Path(pydicom.__file__).parent / "data/test_files/SC_rgb_rle_32bit_2frame.dcm"
ds = pydicom.dcmread(path)
assert (ds.Columns, ds.Rows, ds.SamplesPerPixel, ds.BitsAllocated, ds.NumberOfFrames) == (100,100,3,32,2)
for frame in generate_pixel_data_frame(ds.PixelData, 2):
    sys.stdout.buffer.write(struct.pack("<I", len(frame)) + frame)
    sys.stdout.buffer.write(_rle_decode_frame(frame, 100, 100, 3, 32))
"#,
        &[],
    );
    let mut rest = data.as_slice();
    for _ in 0..2 {
        let len = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        let pixels = decode_rgb32(&rest[4..4 + len], 100, 100).unwrap();
        let (reference, tail) = rest[4 + len..].split_at(120000);
        rest = tail;
        assert_eq!(pixels.len(), 10000);
        // pydicom returns separate little-endian color planes.
        for (c, plane) in reference.chunks_exact(40000).enumerate() {
            for (p, word) in pixels.iter().zip(plane.chunks_exact(4)) {
                assert_eq!(p[c].to_le_bytes(), word);
            }
        }
    }
    assert!(rest.is_empty());
}

#[test]
#[ignore = "requires python3 and pydicom 2.4.4"]
fn gray_and_rgb32_bidirectional() {
    // Mix runs longer than 128 with literals and distinct bytes in every channel.
    let pixels: Vec<[u32; 3]> = (0..259 * 5u32)
        .map(|i| {
            let v = if i % 259 < 131 { i / 259 } else { i };
            [0x10203040, 0xf1e2d3c4, 0xabcdef01].map(|seed| seed ^ v.wrapping_mul(0x01030711))
        })
        .collect();
    for channels in [1, 3] {
        let mut rust = Vec::new();
        let gray: Vec<_> = pixels.iter().map(|p| p[0]).collect();
        if channels == 1 {
            encode_gray32(&gray, 259, 5, &mut rust).unwrap();
        } else {
            encode_rgb32(&pixels, 259, 5, &mut rust).unwrap();
        }
        let mut input = vec![channels as u8];
        for pixel in &pixels {
            for sample in &pixel[..channels] {
                input.extend(sample.to_le_bytes());
            }
        }
        input.extend(rust);
        let peer = python(
            r#"
import sys
from pydicom.encoders.native import _encode_frame
from pydicom.pixel_data_handlers.rle_handler import _rle_decode_frame
n = sys.stdin.buffer.read(1)[0]
raw = sys.stdin.buffer.read(259*5*4*n)
decoded = _rle_decode_frame(sys.stdin.buffer.read(),5,259,n,32)
planes = b"".join(raw[i:i+4] for c in range(n) for i in range(4*c,len(raw),4*n))
assert decoded == planes
sys.stdout.buffer.write(_encode_frame(raw,rows=5,columns=259,samples_per_pixel=n,bits_allocated=32))
"#,
            &input,
        );
        if channels == 1 {
            assert_eq!(decode_gray32(&peer, 259, 5).unwrap(), gray);
        } else {
            assert_eq!(decode_rgb32(&peer, 259, 5).unwrap(), pixels);
        }
    }
}
