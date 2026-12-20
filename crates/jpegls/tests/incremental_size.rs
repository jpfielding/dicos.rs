#![cfg(feature = "encode")]
use jpegls::{encode_image, ColorTransform, EncodeOptions, InterleaveMode, PlanarEncoder};
use std::io::{self, Write};

struct ShortWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for ShortWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(3).min(self.limit - self.bytes.len());
        if n == 0 {
            return Err(io::Error::other("limit reached"));
        }
        self.bytes.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn counts_only_accepted_frame_bytes() {
    let samples: Vec<u16> = (0..768).map(|v| v * 71 % 256).collect();
    for transform in [ColorTransform::None, ColorTransform::Hp1] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.color_transform = transform;
        opts.interleave_mode = InterleaveMode::Sample;
        opts.even_destination_size = true;
        let mut expected = vec![];
        encode_image(&samples, 16, 16, 3, &opts, &mut expected).unwrap();
        assert_eq!(expected.len() % 2, 0);
        for limit in [100, usize::MAX] {
            let mut output = ShortWriter {
                bytes: vec![42],
                limit,
            };
            let mut encoder = PlanarEncoder::new(16, 16, 3, &opts, &mut output).unwrap();
            let initial = encoder.bytes_written();
            assert_eq!(initial == 0, transform == ColorTransform::Hp1);
            assert!(encoder.encode_scan(&samples[..2]).is_err());
            assert_eq!(encoder.bytes_written(), initial);
            let result = encoder.encode_scan(&samples);
            if limit == 100 {
                assert!(result.is_err());
                assert_eq!(encoder.bytes_written(), 99);
                assert!(encoder.finish_with_size().is_err());
                assert_eq!(output.bytes[1..], expected[..99]);
            } else {
                result.unwrap();
                let before = encoder.bytes_written();
                let size = encoder.finish_with_size().unwrap();
                assert_eq!(size, expected.len() as u64);
                if transform == ColorTransform::None {
                    assert!((2..=3).contains(&(size - before)));
                } else {
                    assert_eq!(size, before);
                }
                assert_eq!(output.bytes[1..], expected);
            }
        }
    }
}
