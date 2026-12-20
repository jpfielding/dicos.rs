use crate::{jpeg_markers::HuffmanTable, CodecError};

/// A canonical JPEG Huffman definition independent of its class and slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HuffmanDefinition {
    /// Number of codes of each length from one to sixteen bits.
    pub counts: [u8; 16],
    /// Symbols in increasing code length and canonical code order.
    pub symbols: Vec<u8>,
}

impl From<HuffmanTable<'_>> for HuffmanDefinition {
    fn from(table: HuffmanTable<'_>) -> Self {
        Self {
            counts: *table.counts,
            symbols: table.symbols.to_vec(),
        }
    }
}

impl HuffmanDefinition {
    pub(super) fn codes(
        &self,
        ac: bool,
        precision: u8,
        progressive: bool,
        required: &[u64; 256],
    ) -> Result<[(u16, u8); 256], CodecError> {
        let invalid = || CodecError::InvalidData("invalid JPEG DCT Huffman definition".into());
        if !matches!(precision, 8 | 12) || !(1..=256).contains(&self.symbols.len()) {
            return Err(invalid());
        }
        let mut codes = [(0, 0); 256];
        let mut symbols = self.symbols.iter();
        let mut code = 0u32;
        for (i, &count) in self.counts.iter().enumerate() {
            let length = i + 1;
            code <<= 1;
            // Reserve the all-ones code for byte alignment.
            if code + u32::from(count) >= 1 << length {
                return Err(invalid());
            }
            for _ in 0..count {
                let &symbol = symbols.next().ok_or_else(invalid)?;
                let valid = if ac {
                    // Progressive EOB runs also use zero-size symbols.
                    let size = symbol & 15;
                    size <= precision + 2
                        && (size != 0 || progressive || matches!(symbol, 0 | 0xf0))
                } else {
                    symbol <= precision + 3
                };
                let entry = &mut codes[usize::from(symbol)];
                if !valid || entry.1 != 0 {
                    return Err(invalid());
                }
                *entry = (code as u16, length as u8);
                code += 1;
            }
        }
        if symbols.next().is_some() {
            return Err(invalid());
        }
        if required
            .iter()
            .zip(&codes)
            .any(|(&n, &(_, len))| n != 0 && len == 0)
        {
            return Err(CodecError::InvalidData(
                "JPEG Huffman table lacks a required symbol".into(),
            ));
        }
        Ok(codes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_luminance_dc() {
        let table = HuffmanDefinition::from(HuffmanTable {
            ac: false,
            slot: 0,
            counts: &[0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
            symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        });
        let mut required = [0; 256];
        required[11] = 1;
        let codes = table.codes(false, 8, false, &required).unwrap();
        assert_eq!(codes[0], (0, 2));
        assert_eq!(codes[5], (6, 3));
        assert_eq!(codes[11], (510, 9));
        required[12] = 1;
        assert!(table.codes(false, 12, false, &required).is_err());
    }

    #[test]
    fn invalid_shapes_and_duplicate_symbols() {
        for (one, two, symbols) in [
            (0, 0, vec![]),
            (2, 0, vec![0, 1]),
            (1, 3, vec![0, 1, 2, 3]),
            (0, 2, vec![1, 1]),
            (0, 2, vec![0]),
            (0, 1, vec![0, 1]),
        ] {
            let mut counts = [0; 16];
            counts[..2].copy_from_slice(&[one, two]);
            assert!(HuffmanDefinition { counts, symbols }
                .codes(false, 8, false, &[0; 256])
                .is_err());
        }
    }

    #[test]
    fn symbol_boundaries() {
        let valid = |symbol, ac, precision, progressive| {
            let mut counts = [0; 16];
            counts[15] = 1;
            HuffmanDefinition {
                counts,
                symbols: vec![symbol],
            }
            .codes(ac, precision, progressive, &[0; 256])
            .is_ok()
        };
        for bits in [8, 12] {
            assert!(valid(bits + 3, false, bits, false));
            assert!(!valid(bits + 4, false, bits, false));
            assert!(valid(0xf0 | (bits + 2), true, bits, false));
            assert!(!valid(bits + 3, true, bits, true));
            assert!(valid(0xf0, true, bits, false));
            assert!(valid(0, true, bits, false));
            assert!(!valid(0x10, true, bits, false));
            assert!(valid(0x10, true, bits, true));
        }
    }
}
