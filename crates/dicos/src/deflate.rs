//! Raw RFC 1951 compression for DICOM datasets and individual frames.
use std::io::{self, BufRead, BufReader, Read, Write};

use flate2::{Compress, Crc, Decompress, FlushCompress, FlushDecompress, Status};

use crate::{CodecError, DicosError};

/// Encode one frame of native little-endian pixel bytes (PS3.5 A.4.13).
/// Pass packed bytes for binary images. The Part 10 writer adds item padding.
pub fn encode_frame(bytes: &[u8], writer: &mut dyn Write) -> io::Result<()> {
    encode_frame_with_level(bytes, flate2::Compression::default().level(), writer)
}

/// Encode a raw DEFLATE frame at level 0 (stored) through 9 (best compression).
/// Invalid levels return [io::ErrorKind::InvalidInput] before writing any bytes.
pub fn encode_frame_with_level(bytes: &[u8], level: u32, writer: &mut dyn Write) -> io::Result<()> {
    encode_frame_from(bytes, level, writer)
}

/// Stream one native frame through EOF at compression level 0 through 9.
/// The caller supplies item padding separately. Invalid levels fail before I/O.
pub fn encode_frame_from(
    mut source: impl Read,
    level: u32,
    writer: &mut dyn Write,
) -> io::Result<()> {
    let mut encoder = flate2::write::DeflateEncoder::new(writer, compression(level)?);
    io::copy(&mut source, &mut encoder)?;
    encoder.finish()?;
    Ok(())
}

fn compression(level: u32) -> io::Result<flate2::Compression> {
    if level > 9 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "DEFLATE compression level must be in 0..=9",
        ));
    }
    Ok(flate2::Compression::new(level))
}

/// Reuse compressor storage across independent raw DEFLATE frames.
pub struct FrameEncoder(Compress);

impl FrameEncoder {
    /// Select a compression level in 0..=9 for the whole sequence.
    pub fn new(level: u32) -> io::Result<Self> {
        Ok(Self(Compress::new(compression(level)?, false)))
    }

    /// Return the compressed byte count, excluding item padding. A short
    /// destination returns [io::ErrorKind::WriteZero] and may be partially
    /// written. Retry with a larger destination and the same input.
    pub fn encode_into(&mut self, bytes: &[u8], output: &mut [u8]) -> io::Result<usize> {
        self.0.reset();
        loop {
            let input = self.0.total_in() as usize;
            let written = self.0.total_out() as usize;
            let status = self
                .0
                .compress(
                    &bytes[input..],
                    &mut output[written..],
                    FlushCompress::Finish,
                )
                .map_err(io::Error::other)?;
            if status == Status::StreamEnd {
                return Ok(self.0.total_out() as usize);
            }
            if self.0.total_out() as usize == output.len()
                || (self.0.total_in() as usize == input && self.0.total_out() as usize == written)
            {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "short DEFLATE destination",
                ));
            }
        }
    }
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

/// Decode directly into an exact-length native frame buffer. The buffer
/// excludes item padding and may be partially or fully written on error.
pub fn decode_frame_into(data: &[u8], output: &mut [u8]) -> Result<(), CodecError> {
    FrameDecoder::default().decode_into(data, output)
}

/// Reuse decompressor storage across independent raw DEFLATE frames.
pub struct FrameDecoder(Decompress);

impl Default for FrameDecoder {
    fn default() -> Self {
        Self(Decompress::new(false))
    }
}

impl FrameDecoder {
    /// Decode the first raw DEFLATE stream and return its compressed byte
    /// count. Stop at the final block, leaving any padding or subsequent
    /// streams available on the same buffered reader. The caller must
    /// validate any framing. Use [decode_frame_to] for strict item padding.
    ///
    /// Each call resets the decoder. On error the reader may have advanced
    /// and up to `expected_bytes` may have been written.
    pub fn decode_prefix(
        &mut self,
        source: &mut impl BufRead,
        expected_bytes: u64,
        writer: &mut dyn Write,
    ) -> Result<u64, CodecError> {
        self.0.reset(false);
        let mut buffer = [0; 8192];
        loop {
            let remaining = expected_bytes - self.0.total_out();
            // Probe for a missing end marker or more pixels after an exact fit.
            let size = remaining.clamp(1, buffer.len() as u64) as usize;
            let (n, end) = match inflate_read(&mut self.0, source, &mut buffer[..size]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if n as u64 > remaining {
                return Err(CodecError::InvalidData("oversized deflated frame".into()));
            }
            writer.write_all(&buffer[..n])?;
            if end {
                if self.0.total_out() != expected_bytes {
                    return Err(CodecError::InvalidData("short deflated frame".into()));
                }
                return Ok(self.0.total_in());
            }
        }
    }

    /// Decode exactly one frame, including validation of optional item padding.
    /// Errors may leave partial output. Each call starts a fresh stream.
    pub fn decode_into(
        &mut self,
        mut data: &[u8],
        mut output: &mut [u8],
    ) -> Result<(), CodecError> {
        self.0.reset(false);
        loop {
            let (n, end) = if output.is_empty() {
                let result = inflate_read(&mut self.0, &mut data, &mut [0])?;
                if result.0 != 0 {
                    return Err(CodecError::InvalidData("oversized deflated frame".into()));
                }
                result
            } else {
                inflate_read(&mut self.0, &mut data, output)?
            };
            output = &mut output[n..];
            if end {
                if !output.is_empty() {
                    return Err(CodecError::InvalidData("short deflated frame".into()));
                }
                return check_padding(self.0.total_in(), data);
            }
        }
    }
}

/// Stream a raw DEFLATE frame into a writer, checking the exact native byte count.
/// Limit the source to one frame including any item padding (for example with
/// [Read::take]). Errors can leave up to `expected_bytes` written.
pub fn decode_frame_to(
    source: impl Read,
    expected_bytes: u64,
    writer: &mut dyn Write,
) -> Result<(), CodecError> {
    let mut stream = Inflater::new(source, false);
    if io::copy(&mut stream.by_ref().take(expected_bytes), writer)? != expected_bytes {
        return Err(CodecError::InvalidData("short deflated frame".into()));
    }
    finish_frame(stream)
}

fn inflate_frame(data: &[u8], limit: usize) -> Result<Vec<u8>, CodecError> {
    let mut stream = Inflater::new(data, false);
    let mut bytes = Vec::new();
    stream.by_ref().take(limit as u64).read_to_end(&mut bytes)?;
    finish_frame(stream)?;
    Ok(bytes)
}

fn finish_frame<R: Read>(mut stream: Inflater<R>) -> Result<(), CodecError> {
    // Filling the buffer does not prove that the final block terminated.
    if stream.read(&mut [0])? != 0 {
        return Err(CodecError::InvalidData("oversized deflated frame".into()));
    }
    // In memory, a frame can be unpadded (e.g. extended offset tables).
    let used = stream.decoder.total_in();
    let mut tail = Vec::new();
    stream.source.take(2).read_to_end(&mut tail)?;
    check_padding(used, &tail)
}

fn check_padding(used: u64, tail: &[u8]) -> Result<(), CodecError> {
    if !(tail.is_empty() || used % 2 == 1 && tail == [0]) {
        return Err(CodecError::InvalidData(
            "invalid deflated frame padding".into(),
        ));
    }
    Ok(())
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
        // dcmconv 3.7.1 can omit the pad after a complete odd-length
        // stream. Only recovery readers have a legacy CRC accumulator.
        if tail == [0][..pad] || (self.legacy_crc.is_some() && tail.is_empty()) {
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
        let (n, end) = inflate_read(&mut self.decoder, &mut self.source, buf)?;
        self.finished = end;
        if let Some(crc) = &mut self.legacy_crc {
            crc.update(&buf[..n]);
        }
        Ok(n)
    }
}

fn inflate_read(
    decoder: &mut Decompress,
    source: &mut impl BufRead,
    buf: &mut [u8],
) -> io::Result<(usize, bool)> {
    loop {
        let input = source.fill_buf()?;
        let before = (decoder.total_in(), decoder.total_out());
        let status = decoder
            .decompress(input, buf, FlushDecompress::None)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let consumed = (decoder.total_in() - before.0) as usize;
        let produced = (decoder.total_out() - before.1) as usize;
        source.consume(consumed);
        if status == Status::StreamEnd || produced != 0 {
            return Ok((produced, status == Status::StreamEnd));
        }
        if consumed == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete DEFLATE stream",
            ));
        }
    }
}
