//! ISO 18181-1 ICC header prediction followed by one literal insertion.
use super::{Bits, CodecError};

fn varint(mut n: usize, bytes: &mut Vec<u8>) {
    while n >= 128 {
        bytes.push(n as u8 | 128);
        n >>= 7;
    }
    bytes.push(n as u8);
}

impl Bits {
    pub(super) fn icc(&mut self, profile: &[u8]) -> Result<(), CodecError> {
        super::validate_icc_header(profile)?;
        let mut predicted = [0u8; 128];
        predicted[..4].copy_from_slice(&profile[..4]);
        predicted[8] = 4;
        predicted[12..24].copy_from_slice(b"mntrRGB XYZ ");
        predicted[36..40].copy_from_slice(b"acsp");
        match &profile[40..42] {
            [b'A', _] => predicted[41..44].copy_from_slice(b"PPL"),
            [b'M', _] => predicted[41..44].copy_from_slice(b"SFT"),
            b"SG" => predicted[42..44].copy_from_slice(b"I "),
            b"SU" => predicted[42..44].copy_from_slice(b"NW"),
            _ => {}
        }
        predicted[70..80].copy_from_slice(&[246, 214, 0, 1, 0, 0, 0, 0, 211, 45]);
        predicted[80..84].copy_from_slice(&profile[4..8]);

        let mut commands = vec![0, 1]; // no tag list, insert remaining bytes
        varint(profile.len() - 128, &mut commands);
        let mut prefix = Vec::new();
        varint(profile.len(), &mut prefix);
        varint(commands.len(), &mut prefix);
        prefix.extend(commands);
        prefix.extend(
            profile
                .iter()
                .zip(predicted)
                .map(|(a, b)| a.wrapping_sub(b)),
        );
        let len = prefix.len() + profile.len() - 128;
        self.put(2, 3); // U64 long form
        self.put(12, len as u32 & 4095);
        let mut rest = len >> 12;
        while rest > 0 {
            self.put(1, 1);
            self.put(8, rest as u32 & 255);
            rest >>= 8;
        }
        self.put(1, 0);
        self.put(1, 0); // no LZ77
        self.put(3, 1); // one cluster for all 41 contexts
        self.put(1, 1); // prefix coding
        self.put(4, 0); // HybridUint(0,0,0)
        self.put(1, 1);
        self.put(4, 3);
        self.put(3, 0); // alphabet size 9

        let bytes = prefix.iter().chain(&profile[128..]);
        let mut counts = [0; super::SYMBOLS];
        for value in bytes.clone() {
            counts[(8 - value.leading_zeros()) as usize] += 1;
        }
        let codes = super::huffman(&counts);
        self.prefix_lengths(&codes);
        for &value in bytes {
            let token = 8 - value.leading_zeros();
            let code = codes[token as usize];
            self.put(code.len, code.word);
            if token > 1 {
                self.put(token - 1, u32::from(value) ^ (1 << (token - 1)));
            }
        }
        Ok(())
    }
}
