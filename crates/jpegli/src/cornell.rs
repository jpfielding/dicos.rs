//! Opt-in repair for Cornell's 16-bit lossless Huffman overflow.
use super::{decode_huffman, extend, BitReader, HuffmanTable};
use std::io::{self, Read};

pub(super) fn read_difference<R: Read>(
    br: &mut BitReader<R>,
    ht: &HuffmanTable,
    precision: u8,
    predictor: u8,
    restart_interval: usize,
) -> io::Result<i32> {
    if precision != 16 {
        return super::read_difference(br, ht, precision, predictor, restart_interval);
    }
    match decode_huffman(br, ht) {
        Ok(0) => return Ok(0),
        Ok(n @ 1..=15) => return Ok(extend(br.read_bits(n)?, n)),
        Ok(16) => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid lossless category",
            ))
        }
        // The legacy encoder could emit a 17-bit Huffman code for the
        // half-range difference. The normal decoder consumed 16 unmatched bits.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            br.read_bits(1)?;
        }
        Err(e) => return Err(e),
    }
    // The encoder sometimes also emitted the amplitude for +32768 or
    // -32768. Both differences produce the same 16-bit reconstructed word.
    // Never match against the zero padding peek_bits supplies at a marker.
    let amplitude = br.peek_bits(16)?;
    if br.bits >= 16 && matches!(amplitude, 0x8000 | 0x7fff) {
        br.consume_bits(16);
    }
    Ok(32768)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::BitWriter;

    fn table() -> HuffmanTable {
        let mut bits = [0; 17];
        bits[1] = 1;
        bits[2] = 1;
        HuffmanTable::from_bits_values(bits, vec![16, 0])
    }

    #[test]
    fn optional_amplitude_and_overflow_code() {
        for (code, size) in [(0, 1), (0x1fffe, 17)] {
            for amplitude in [None, Some(0x8000), Some(0x7fff)] {
                let mut out = BitWriter::new(Vec::new());
                out.write_bits(code, size).unwrap();
                if let Some(value) = amplitude {
                    out.write_bits(value, 16).unwrap();
                }
                out.write_bits(0b1010101010101010, 16).unwrap();
                let bytes = out.flush().unwrap();
                let mut br = BitReader::new(bytes.as_slice());
                assert_eq!(read_difference(&mut br, &table(), 16, 1, 0).unwrap(), 32768);
                assert_eq!(br.read_bits(16).unwrap(), 0xaaaa);
            }
        }
    }

    #[test]
    fn marker_does_not_complete_amplitude_or_overflow_code() {
        let mut br = BitReader::new(&[0x40, 0xff, 0xd0][..]);
        assert_eq!(read_difference(&mut br, &table(), 16, 1, 2).unwrap(), 32768);
        assert_eq!(read_difference(&mut br, &table(), 16, 1, 2).unwrap(), 0);
        br.read_restart(0).unwrap();
        let mut br = BitReader::new(&[0xff, 0, 0xff, 0, 0xff, 0xd9][..]);
        assert_eq!(
            read_difference(&mut br, &table(), 16, 1, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
