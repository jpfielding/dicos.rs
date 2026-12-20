//! Packet lengths for JPEG 2000 tiles and tile-parts.
#[cfg(any(feature = "encode", test))]
use crate::{markers::MARKER_PLT, CodecError};

#[derive(Default)]
#[cfg(any(feature = "encode", test))]
pub(crate) struct Writer {
    bytes: Vec<u8>,
    start: usize,
    next: u16,
}

#[cfg(any(feature = "encode", test))]
impl Writer {
    /// Nplm counts only encoded lengths, excluding the five-byte PLT header.
    /// A second PLT segment implies the first already exceeded this limit.
    pub(crate) fn would_exceed_plm(&self, length: usize) -> bool {
        let Ok(value) = u32::try_from(length) else {
            return true;
        };
        let used = self.bytes.len().saturating_sub(5);
        used + Self::encode_length(value, &mut [0; 5]).len() > usize::from(u8::MAX)
    }

    fn encode_length(mut value: u32, digits: &mut [u8; 5]) -> &[u8] {
        // Iplt is big-endian base 128. All but the final byte have bit 7 set.
        let mut first = 4;
        digits[first] = (value & 127) as u8;
        value >>= 7;
        while value != 0 {
            first -= 1;
            digits[first] = (value & 127) as u8 | 128;
            value >>= 7;
        }
        &digits[first..]
    }

    pub(crate) fn push(&mut self, length: usize) -> Result<(), CodecError> {
        let value = u32::try_from(length)
            .map_err(|_| CodecError::Unsupported("packet exceeds tile-part size".into()))?;
        let mut digits = [0; 5];
        let packet = Self::encode_length(value, &mut digits);
        // Lplt counts its own two bytes and Zplt, excluding the marker code.
        if self.bytes.is_empty() || self.bytes.len() - self.start + packet.len() > 65537 {
            let index = u8::try_from(self.next)
                .map_err(|_| CodecError::Unsupported("too many PLT segments".into()))?;
            self.start = self.bytes.len();
            self.bytes.extend(MARKER_PLT.to_be_bytes());
            self.bytes.extend([0, 0, index]);
            self.next += 1;
        }
        self.bytes.extend_from_slice(packet);
        let length = (self.bytes.len() - self.start - 2) as u16;
        self.bytes[self.start + 2..self.start + 4].copy_from_slice(&length.to_be_bytes());
        Ok(())
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// PLM records follow codestream tile-part order. Nplm counts encoded
/// bytes, and a marker may end inside a record but never inside a length.
#[derive(Default)]
pub(crate) struct Main {
    bytes: Vec<u8>,
    next: u16,
    remaining: usize,
    count: usize,
    invalid: bool,
}

impl Main {
    pub(crate) fn push_segment(&mut self, bytes: &[u8]) {
        if self.invalid {
            return;
        }
        self.invalid = true;
        if !(3..=65533).contains(&bytes.len()) || u16::from(bytes[0]) != self.next {
            return;
        }
        self.next += 1;
        let mut data = &bytes[1..];
        while !data.is_empty() {
            if self.remaining == 0 {
                self.remaining = usize::from(data[0]);
                self.count += 1;
                data = &data[1..];
            }
            let (fragment, tail) = data.split_at(self.remaining.min(data.len()));
            if read_lengths(fragment, |_| Some(())).is_none() {
                return;
            }
            self.remaining -= fragment.len();
            data = tail;
        }
        self.bytes.extend_from_slice(&bytes[1..]);
        self.invalid = false;
    }

    pub(crate) fn parts(&self, expected: usize) -> Option<impl Iterator<Item = &[u8]>> {
        if self.invalid || self.remaining != 0 || self.count != expected || self.next == 0 {
            return None;
        }
        let mut data = self.bytes.as_slice();
        Some(std::iter::from_fn(move || {
            let (&size, rest) = data.split_first()?;
            let (record, tail) = rest.split_at(usize::from(size));
            data = tail;
            Some(record)
        }))
    }
}

fn read_lengths(bytes: &[u8], mut push: impl FnMut(u32) -> Option<()>) -> Option<()> {
    let mut value = 0u32;
    for &byte in bytes {
        if value == 0 && byte == 0x80 {
            return None;
        }
        value = value.checked_mul(128)? | u32::from(byte & 127);
        if byte & 128 == 0 {
            push(value)?;
            value = 0;
        }
    }
    (value == 0).then_some(())
}

/// Optional packet body boundaries. A bad part disqualifies the whole tile.
#[derive(Default)]
pub(crate) struct Lengths {
    packets: Vec<u32>,
    next: u16,
    sum: usize,
    invalid: bool,
}

impl Lengths {
    pub(crate) fn push_segment(&mut self, bytes: &[u8]) {
        if self.invalid {
            return;
        }
        self.invalid = true;
        if bytes.len() < 2 || bytes.len() > 65533 || u16::from(bytes[0]) != self.next {
            return;
        }
        self.append(&bytes[1..]);
    }

    pub(crate) fn push_main(&mut self, record: &[u8]) {
        if self.invalid || self.next != 0 || record.len() > 255 {
            self.invalid = true;
            return;
        }
        self.append(record);
    }

    fn append(&mut self, bytes: &[u8]) {
        self.next += 1;
        self.invalid = read_lengths(bytes, |value| {
            if self.packets.len() >= 524_288 {
                return None;
            }
            self.sum = self.sum.checked_add(value as usize)?;
            self.packets.push(value);
            Some(())
        })
        .is_none();
    }

    pub(crate) fn finish_part(&mut self, payload_len: usize) {
        self.invalid |= self.next == 0 || self.sum != payload_len;
        self.next = 0;
        self.sum = 0;
    }

    pub(crate) fn get(&self, expected_count: u64) -> Option<&[u32]> {
        (!self.invalid
            && self.next == 0
            && !self.packets.is_empty()
            && self.packets.len() as u64 == expected_count)
            .then_some(self.packets.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_lengths_span_segments() {
        let mut main = Main::default();
        main.push_segment(&[0, 3, 129, 0]);
        assert!(main.parts(1).is_none());
        main.push_segment(&[1, 2, 1, 0]);
        assert!(main.parts(1).is_none());
        let mut parts = main.parts(2).unwrap();
        let mut lengths = Lengths::default();
        lengths.push_main(parts.next().unwrap());
        lengths.finish_part(130);
        lengths.push_main(parts.next().unwrap());
        lengths.finish_part(0);
        assert_eq!(parts.next(), None);
        assert_eq!(lengths.get(3), Some([128, 2, 0].as_slice()));
    }

    #[test]
    fn main_rejects_invalid_segments() {
        for bytes in [
            &[1, 1, 0][..],
            &[0, 2, 129],
            &[0, 2, 128, 1],
            &[0, 5, 144, 128, 128, 128, 1],
            &[0, 1, 129, 1, 0],
        ] {
            let mut main = Main::default();
            main.push_segment(bytes);
            main.push_segment(&[1, 0, 1, 1]);
            assert!(main.parts(main.count).is_none());
        }
    }

    #[test]
    fn checked_parts() {
        let mut lengths = Lengths::default();
        assert_eq!(lengths.get(0), None);
        lengths.push_segment(&[0, 1, 129, 0]);
        lengths.push_segment(&[1, 2]);
        assert_eq!(lengths.get(3), None);
        lengths.finish_part(131);
        lengths.push_segment(&[0, 143, 255, 255, 255, 127]);
        lengths.finish_part(u32::MAX as usize);
        assert_eq!(lengths.get(3), None);
        assert_eq!(lengths.get(4), Some([1, 128, 2, u32::MAX].as_slice()));
    }

    #[test]
    fn empty_packed_body() {
        let mut lengths = Lengths::default();
        lengths.push_segment(&[0, 0, 1]);
        lengths.finish_part(1);
        assert_eq!(lengths.get(2), Some([0, 1].as_slice()));
    }

    #[test]
    fn bad_part_disables_tile() {
        for segment in [
            &[][..],
            &[0],
            &[1, 1],
            &[0, 1, 129],
            &[0, 128, 1],
            &[0, 144, 128, 128, 128, 1],
            &[0, 2],
        ] {
            let mut lengths = Lengths::default();
            lengths.push_segment(segment);
            lengths.finish_part(1);
            lengths.push_segment(&[0, 1]);
            lengths.finish_part(1);
            assert_eq!(lengths.get(lengths.packets.len() as u64), None);
        }
        let mut lengths = Lengths::default();
        lengths.finish_part(0);
        lengths.push_segment(&[0, 1]);
        lengths.finish_part(1);
        assert_eq!(lengths.get(1), None);
    }

    #[test]
    fn bounded_packet_count() {
        let mut lengths = Lengths::default();
        let mut bytes = vec![1; 32769];
        for index in 0..16 {
            bytes[0] = index;
            lengths.push_segment(&bytes);
        }
        lengths.finish_part(524_288);
        assert!(lengths.get(524_288).is_some());
        lengths.push_segment(&[0, 1]);
        lengths.finish_part(1);
        assert_eq!(lengths.packets.len(), 524_288);
        assert!(lengths.get(524_288).is_none());
    }

    #[test]
    fn plm_limit_counts_encoded_length_bytes() {
        let mut writer = Writer::default();
        for length in 0..255 {
            let left = 255 - length;
            for (value, bytes) in [
                (0, 1),
                (127, 1),
                (128, 2),
                (16383, 2),
                (16384, 3),
                (u32::MAX as usize, 5),
            ] {
                assert_eq!(writer.would_exceed_plm(value), bytes > left);
            }
            writer.push(0).unwrap();
        }
        assert!(writer.would_exceed_plm(0));
        let mut writer = Writer::default();
        for _ in 0..127 {
            writer.push(128).unwrap();
        }
        assert!(!writer.would_exceed_plm(127));
        assert!(writer.would_exceed_plm(128));
    }

    #[test]
    fn variable_packet_lengths() {
        assert!(Writer::default().finish().is_empty());
        let mut writer = Writer::default();
        for length in [0, 1, 127, 128, 16383, 16384, u32::MAX as usize] {
            writer.push(length).unwrap();
        }
        assert_eq!(
            writer.finish(),
            [
                255, 88, 0, 18, 0, 0, 1, 127, 129, 0, 255, 127, 129, 128, 0, 143, 255, 255, 255,
                127,
            ]
        );
    }

    #[test]
    fn segments_keep_complete_lengths() {
        let mut writer = Writer::default();
        for _ in 0..65531 {
            writer.push(0).unwrap();
        }
        writer.push(128).unwrap();
        let bytes = writer.finish();
        assert_eq!(&bytes[..5], &[255, 88, 255, 254, 0]);
        assert_eq!(&bytes[65536..], &[255, 88, 0, 5, 1, 129, 0]);
    }

    #[test]
    fn final_index_does_not_wrap() {
        let mut writer = Writer {
            next: 255,
            ..Default::default()
        };
        for _ in 0..65532 {
            writer.push(1).unwrap();
        }
        assert!(writer.push(1).is_err());
        let bytes = writer.finish();
        assert_eq!(bytes.len(), 65537);
        assert_eq!(&bytes[..5], &[255, 88, 255, 255, 255]);
    }
}
