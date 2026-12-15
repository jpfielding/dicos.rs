//! Raw RFC 1951 compression for DICOM datasets and individual frames.
use std::io::{self, BufRead, BufReader, Read, Write};

use flate2::{Crc, Decompress, FlushDecompress, Status};

use crate::{CodecError, DicosError};

/// Encode one frame of native little-endian pixel bytes (PS3.5 A.4.13).
/// Pass packed bytes for binary images. The Part 10 writer adds item padding.
pub fn encode_frame(bytes: &[u8], writer: &mut dyn Write) -> io::Result<()> {
    let mut encoder = flate2::write::DeflateEncoder::new(writer, flate2::Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()?;
    Ok(())
}

/// Decode one frame to its exact native byte length, excluding item padding.
/// For single-bit images, request the pixel count rounded up to whole bytes.
pub fn decode_frame(data: &[u8], expected_bytes: usize) -> Result<Vec<u8>, CodecError> {
    let bytes = inflate_frame(data, expected_bytes)?;
    if bytes.len() != expected_bytes {
        return Err(CodecError::InvalidData("short deflated frame".into()));
    }
    Ok(bytes)
}

fn inflate_frame(data: &[u8], limit: usize) -> Result<Vec<u8>, CodecError> {
    let mut stream = Inflater::new(data, false);
    let mut bytes = Vec::new();
    stream
        .by_ref()
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(CodecError::InvalidData("oversized deflated frame".into()));
    }
    // In memory, a frame can be unpadded (e.g. extended offset tables).
    let used = stream.decoder.total_in() as usize;
    let tail = &data[used..];
    if !(tail.is_empty() || used % 2 == 1 && tail == [0]) {
        return Err(CodecError::InvalidData(
            "invalid deflated frame padding".into(),
        ));
    }
    Ok(bytes)
}

pub(crate) fn encode_words(
    words: &[u16],
    bits: u16,
    writer: &mut dyn Write,
) -> Result<(), DicosError> {
    let mut encoder = flate2::write::DeflateEncoder::new(writer, flate2::Compression::default());
    crate::writer::write_words(&mut encoder, words, bits == 8)?;
    encoder.finish()?;
    Ok(())
}

pub(crate) fn decode_gray(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<(Vec<u16>, u32, u32), CodecError> {
    let count = u64::from(width) * u64::from(height);
    if !(1..=1 << 28).contains(&count) {
        return Err(CodecError::InvalidData(
            "invalid deflated image dimensions".into(),
        ));
    }
    let n = count as usize;
    let bytes = inflate_frame(data, n * 2)?;
    let words = if bytes.len() == n {
        bytes.into_iter().map(u16::from).collect()
    } else if bytes.len() == 2 * n {
        crate::native_frame::unpack_words(&bytes)
    } else {
        return Err(CodecError::InvalidData(
            "expected 8 or 16 bits per grayscale sample".into(),
        ));
    };
    Ok((words, width, height))
}

// Track StreamEnd explicitly. A truncated stream may still yield complete
// elements, so EOF from the underlying reader alone does not imply success.
pub(crate) struct Inflater<R> {
    source: BufReader<R>,
    decoder: Decompress,
    legacy_crc: Option<Crc>,
    finished: bool,
}

impl<R: Read> Inflater<R> {
    pub(crate) fn new(inner: R, allow_legacy_footer: bool) -> Self {
        Self {
            source: BufReader::new(inner),
            decoder: Decompress::new(false),
            legacy_crc: allow_legacy_footer.then(Crc::new),
            finished: false,
        }
    }

    pub(crate) fn check_dataset_trailer(self) -> Result<(), DicosError> {
        let mut tail = Vec::new();
        self.source.take(9).read_to_end(&mut tail)?;
        let pad = (self.decoder.total_in() % 2) as usize;
        if tail == [0][..pad] {
            return Ok(());
        }
        // Only recovery reads may accept the gzip footer retained by
        // image_dfl.dcm. PS3.5 A.5 permits only the padding checked above.
        if self.legacy_crc.is_some_and(|crc| {
            tail.len() == 8
                && tail[..4] == crc.sum().to_le_bytes()
                && tail[4..] == crc.amount().to_le_bytes()
        }) {
            return Ok(());
        }
        Err(DicosError::Validation(
            "invalid deflated dataset trailer".into(),
        ))
    }
}

impl<R: Read> Read for Inflater<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.finished || buf.is_empty() {
            return Ok(0);
        }
        loop {
            let input = self.source.fill_buf()?;
            let before = (self.decoder.total_in(), self.decoder.total_out());
            let status = self
                .decoder
                .decompress(input, buf, FlushDecompress::None)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let consumed = (self.decoder.total_in() - before.0) as usize;
            let produced = (self.decoder.total_out() - before.1) as usize;
            self.source.consume(consumed);
            self.finished = status == Status::StreamEnd;
            if self.finished || produced != 0 {
                if let Some(crc) = &mut self.legacy_crc {
                    crc.update(&buf[..produced]);
                }
                return Ok(produced);
            }
            if consumed == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete DEFLATE stream",
                ));
            }
        }
    }
}
