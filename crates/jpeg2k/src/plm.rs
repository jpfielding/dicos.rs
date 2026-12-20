//! Packet lengths in the JPEG 2000 main header.
use crate::{markers::MARKER_PLM, CodecError};

#[derive(Default)]
pub(crate) struct Writer {
    bytes: Vec<u8>,
    start: usize,
    next: u16,
}

impl Writer {
    /// Reuse the packet lengths already encoded by the tile's PLT writer.
    pub(crate) fn push_part(&mut self, plt: &[u8]) -> Result<(), CodecError> {
        // A representable tile-part always fits in one PLT segment. Strip
        // its marker, Lplt and Zplt, leaving the identical Iplm encoding.
        let lengths = plt
            .get(5..)
            .ok_or_else(|| CodecError::InvalidData("missing packet lengths for PLM".into()))?;
        let n = u8::try_from(lengths.len()).map_err(|_| {
            CodecError::Unsupported("PLM exceeds 255 length bytes per tile-part".into())
        })?;

        // Keep each Nplm and its entire Iplm list in the same marker.
        if self.bytes.is_empty() || self.bytes.len() - self.start + 1 + lengths.len() > 65537 {
            let index = u8::try_from(self.next)
                .map_err(|_| CodecError::Unsupported("too many PLM segments".into()))?;
            self.start = self.bytes.len();
            self.bytes.extend(MARKER_PLM.to_be_bytes());
            self.bytes.extend([0, 0, index]);
            self.next += 1;
        }
        self.bytes.push(n);
        self.bytes.extend_from_slice(lengths);
        let length = (self.bytes.len() - self.start - 2) as u16;
        self.bytes[self.start + 2..self.start + 4].copy_from_slice(&length.to_be_bytes());
        Ok(())
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(lengths: impl IntoIterator<Item = usize>) -> Vec<u8> {
        let mut plt = crate::plt::Writer::default();
        for length in lengths {
            plt.push(length).unwrap();
        }
        plt.finish()
    }

    #[test]
    fn counts_encoded_bytes_per_part() {
        let mut writer = Writer::default();
        writer.push_part(&part([0, 127, 128])).unwrap();
        assert!(writer.push_part(&part([128; 128])).is_err());
        writer.push_part(&part([1])).unwrap();
        assert_eq!(
            writer.finish(),
            [255, 87, 0, 10, 0, 4, 0, 127, 129, 0, 1, 1]
        );
    }

    #[test]
    fn full_segment_keeps_next_part_intact() {
        let mut writer = Writer::default();
        let full = part([1; 255]);
        for _ in 0..255 {
            writer.push_part(&full).unwrap();
        }
        writer.push_part(&part([1; 251])).unwrap();
        writer.push_part(&part([128])).unwrap();
        let bytes = writer.finish();
        assert_eq!(&bytes[..6], &[255, 87, 255, 255, 0, 255]);
        assert_eq!(&bytes[65537..], &[255, 87, 0, 6, 1, 2, 129, 0]);
    }

    #[test]
    fn segment_index_does_not_wrap() {
        let mut writer = Writer {
            next: 255,
            ..Writer::default()
        };
        let full = part([1; 255]);
        for _ in 0..255 {
            writer.push_part(&full).unwrap();
        }
        assert!(writer.push_part(&full).is_err());
        assert_eq!(writer.finish()[4], 255);
    }
}
