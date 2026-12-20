use dicos::deflate::{decode_frame, decode_frame_to, encode_frame_from};
use std::io::{self, Read, Write};

struct Short<T>(T);

impl Read for Short<&[u8]> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(1);
        self.0.read(&mut buf[..n])
    }
}

impl Write for Short<Vec<u8>> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(&buf[..buf.len().min(3)])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn short_reads_and_writes() {
    let data: Vec<_> = (0..=255u8).cycle().take(70001).collect();
    for level in [0, 6, 9] {
        let mut encoded = Short(Vec::new());
        encode_frame_from(Short(&data[..]), level, &mut encoded).unwrap();
        assert_eq!(decode_frame(&encoded.0, data.len()).unwrap(), data);
        let mut out = Short(Vec::new());
        decode_frame_to(Short(&encoded.0[..]), data.len() as u64, &mut out).unwrap();
        assert_eq!(out.0, data);
    }
}

#[test]
fn invalid_level_precedes_io() {
    let mut input = &b"abc"[..];
    let mut out = Vec::new();
    assert_eq!(
        encode_frame_from(&mut input, 10, &mut out)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(input, b"abc");
    assert!(out.is_empty());
}

#[test]
fn exact_length_and_stream_end() {
    let frame = &[1, 2, 0, 253, 255, 7, 8][..];
    let mut out = Vec::new();
    assert!(decode_frame_to(frame, 1, &mut out).is_err());
    assert_eq!(out, [7]);
    assert!(decode_frame_to(frame, 3, &mut io::sink()).is_err());
    let mut truncated = frame.to_vec();
    truncated[0] = 0;
    assert!(decode_frame_to(&truncated[..], 2, &mut io::sink()).is_err());
    for tail in [&[][..], &[0], &[1], &[0, 0]] {
        let bytes = [frame, tail].concat();
        assert_eq!(
            decode_frame_to(Short(&bytes[..]), 2, &mut io::sink()).is_ok(),
            tail.is_empty() || tail == [0]
        );
    }
    assert!(decode_frame_to(&[3, 0][..], 0, &mut io::sink()).is_ok());
    assert!(decode_frame_to(&[3, 0, 0][..], 0, &mut io::sink()).is_err());
}

#[test]
fn reuse_after_failed_frames() {
    use dicos::deflate::{FrameDecoder, FrameEncoder};
    assert!(FrameEncoder::new(10).is_err());
    let big: Vec<_> = (0..170_000u32)
        .map(|i| i.wrapping_mul(2_654_435_761).rotate_left(i % 32) as u8)
        .collect();
    let mut decoder = FrameDecoder::default();
    for level in [0, 1, 6, 9] {
        let mut encoder = FrameEncoder::new(level).unwrap();
        for pixels in [&big[..], &[][..], b"one frame", &big[..2000]] {
            let mut buffer = vec![0; pixels.len() + 1024];
            let n = encoder.encode_into(pixels, &mut buffer).unwrap();
            let encoded = &buffer[..n];
            assert_eq!(decode_frame(encoded, pixels.len()).unwrap(), pixels);
            let mut exact = vec![0; n];
            for size in [0, n - 1] {
                assert_eq!(
                    encoder
                        .encode_into(pixels, &mut exact[..size])
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::WriteZero
                );
            }
            assert_eq!(encoder.encode_into(pixels, &mut exact).unwrap(), n);
            assert_eq!(encoded, exact);
            let mut output = vec![0; pixels.len() + 1];
            assert!(decoder.decode_into(encoded, &mut output).is_err());
            output.pop();
            assert!(decoder.decode_into(&encoded[..n - 1], &mut output).is_err());
            decoder.decode_into(encoded, &mut output).unwrap();
            assert_eq!(output, pixels);
            exact.push(0);
            assert_eq!(decoder.decode_into(&exact, &mut output).is_ok(), n % 2 == 1);
            exact[n] = 1;
            assert!(decoder.decode_into(&exact, &mut output).is_err());
        }
    }
}

#[test]
fn buffered_prefix_preserves_unconsumed_bytes() {
    let mut decoder = dicos::deflate::FrameDecoder::default();
    let raw: Vec<_> = (0..=255).cycle().take(65536).collect();
    for level in [0, 1, 6, 9] {
        let mut compressed = Vec::new();
        encode_frame_from(&raw[..], level, &mut compressed).unwrap();
        let len = compressed.len() as u64;
        compressed.extend([3, 0, 0, 42]);
        for capacity in [1, 17, compressed.len()] {
            let mut source = io::BufReader::with_capacity(capacity, &compressed[..]);
            let mut output = Short(Vec::new());
            assert_eq!(
                decoder
                    .decode_prefix(&mut source, raw.len() as u64, &mut output)
                    .unwrap(),
                len
            );
            assert_eq!(output.0, raw);
            assert_eq!(
                decoder
                    .decode_prefix(&mut source, 0, &mut io::sink())
                    .unwrap(),
                2
            );
            let mut tail = Vec::new();
            source.read_to_end(&mut tail).unwrap();
            assert_eq!(tail, [0, 42]);
        }
        assert!(decode_frame_to(&compressed[..], raw.len() as u64, &mut io::sink()).is_err());
    }
}

#[test]
fn prefix_limits_output_and_resets_after_failure() {
    let mut decoder = dicos::deflate::FrameDecoder::default();
    let valid = [1, 2, 0, 253, 255, 7, 8];
    let mut output = Vec::new();
    assert!(decoder
        .decode_prefix(&mut &valid[..], 1, &mut output)
        .is_err());
    assert_eq!(output, [7]);
    assert!(decoder
        .decode_prefix(&mut &valid[..], 3, &mut io::sink())
        .is_err());
    for bad in [&[0, 2, 0, 253, 255, 7, 8][..], &[7], &[3], &[]] {
        assert!(decoder
            .decode_prefix(&mut &bad[..], 2, &mut io::sink())
            .is_err());
    }
    assert!(decoder
        .decode_prefix(&mut &valid[..], 2, &mut &mut [0; 1][..])
        .is_err());
    let mut input = &valid[..];
    assert_eq!(
        decoder
            .decode_prefix(&mut input, 2, &mut io::sink())
            .unwrap(),
        7
    );
    assert!(input.is_empty());
}
