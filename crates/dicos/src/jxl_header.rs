//! JPEG XL image metadata checks independent of the optional pixel decoder.
use crate::{modality::invalid, tag, transfer, Dataset, DicosError, PixelData};

pub(crate) fn validate(ds: &Dataset, uid: &str, stored: u16) -> Result<(), DicosError> {
    let frames = ds
        .pixel_data()
        .and_then(PixelData::encapsulated_frames)
        .ok_or_else(|| invalid(tag::PIXEL_DATA, "missing JPEG XL frames"))?;
    let expected = (
        u32::from(ds.columns().unwrap_or_default()),
        u32::from(ds.rows().unwrap_or_default()),
        u32::from(stored),
        ds.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default(),
    );
    for (index, frame) in frames.iter().enumerate() {
        if metadata(frame, uid) != Some(expected) {
            return Err(invalid(
                tag::PIXEL_DATA,
                &format!("invalid JPEG XL header or metadata mismatch in frame {index}"),
            ));
        }
    }
    Ok(())
}

// A size header takes at most 68 bits. Even with intrinsic size and preview,
// the still-image fields through color space fit in the first 32 bytes.
fn metadata(frame: &[u8], uid: &str) -> Option<(u32, u32, u32, u16)> {
    let mut prefix = [0; 32];
    let data = if frame.starts_with(&[0xff, 0x0a]) {
        if uid == transfer::JPEG_XL_JPEG_RECOMPRESSION {
            return None;
        }
        frame
    } else {
        let len = container(
            frame,
            &mut prefix,
            uid == transfer::JPEG_XL_JPEG_RECOMPRESSION,
        )?;
        &prefix[..len]
    };
    let mut bits = Bits(data.strip_prefix(&[0xff, 0x0a])?, 0);
    let (mut w, mut h) = bits.size()?;
    let mut depth = 8;
    let mut channels = 3;
    let mut xyb = true;
    if bits.read(1)? == 0 {
        // explicit image metadata
        if bits.read(1)? != 0 {
            if bits.read(3)? >= 4 {
                std::mem::swap(&mut w, &mut h);
            }
            if bits.read(1)? != 0 {
                bits.size()?; // intrinsic display size
            }
            if bits.read(1)? != 0 {
                bits.preview()?;
            }
            if bits.read(1)? != 0 {
                return None; // animation
            }
        }
        if bits.read(1)? != 0 {
            return None; // floating point
        }
        depth = match bits.read(2)? {
            0 => 8,
            1 => 10,
            2 => 12,
            _ => 1 + bits.read(6)?,
        };
        bits.read(1)?; // Modular buffer size
        if bits.read(2)? != 0 {
            return None; // extra channels
        }
        xyb = bits.read(1)? != 0;
        if bits.read(1)? == 0 {
            bits.read(1)?; // ICC profile flag
            channels = match bits.read(2)? {
                0 => 3,
                1 => 1,
                2 if bits.read(4)? <= 1 => 3,
                _ => return None,
            };
        }
    }
    if uid == transfer::JPEG_XL_LOSSLESS && xyb {
        return None;
    }
    Some((w, h, depth, channels))
}

struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut value = 0;
        for shift in 0..n {
            let bit = (self.0.get(self.1 / 8)? >> (self.1 % 8)) & 1;
            value |= u32::from(bit) << shift;
            self.1 += 1;
        }
        Some(value)
    }

    fn size(&mut self) -> Option<(u32, u32)> {
        let small = self.read(1)? != 0;
        let dimension = |bits: &mut Self| {
            if small {
                Some(8 * (1 + bits.read(5)?))
            } else {
                let n = [9, 13, 18, 30][bits.read(2)? as usize];
                Some(1 + bits.read(n)?)
            }
        };
        let h = dimension(self)?;
        let w = match self.read(3)? {
            0 => dimension(self)?,
            i => {
                let (num, den) =
                    [(1, 1), (6, 5), (4, 3), (3, 2), (16, 9), (5, 4), (2, 1)][i as usize - 1];
                (u64::from(h) * num / den) as u32
            }
        };
        Some((w, h))
    }

    fn preview(&mut self) -> Option<()> {
        let lengths = if self.read(1)? != 0 {
            [0, 0, 5, 9]
        } else {
            [6, 8, 10, 12]
        };
        let y = self.read(2)? as usize;
        self.read(lengths[y])?;
        if self.read(3)? == 0 {
            let x = self.read(2)? as usize;
            self.read(lengths[x])?;
        }
        Some(())
    }
}

pub(crate) fn box_lengths(data: &[u8]) -> Option<(usize, usize)> {
    let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
    let (header, len) = match size {
        0 => (8, data.len()),
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        _ => (8, size as usize),
    };
    (header <= len && len <= data.len()).then_some((header, len))
}

pub(crate) fn container(frame: &[u8], prefix: &mut [u8], recompressed: bool) -> Option<usize> {
    let mut rest = frame.strip_prefix(b"\0\0\0\x0cJXL \r\n\x87\n")?;
    let (header, len) = box_lengths(rest)?;
    if &rest[4..8] != b"ftyp" || !rest[header..len].starts_with(b"jxl ") {
        return None;
    }
    rest = &rest[len..];
    let mut copied = 0;
    let mut next = 0;
    let mut last = false;
    let mut reconstruction = false;
    while !rest.is_empty() && !(rest == [0] && frame.len() % 2 == 0) {
        let (header, len) = box_lengths(rest)?;
        let (item, tail) = rest.split_at(len);
        rest = tail;
        let payload = &item[header..];
        let part = match &item[4..8] {
            b"jxlc" if !last && next == 0 => {
                last = true;
                payload
            }
            b"jxlp" if !last => {
                let id = u32::from_be_bytes(payload.get(..4)?.try_into().ok()?);
                if id & 0x7fff_ffff != next {
                    return None;
                }
                next += 1;
                last = id >> 31 != 0;
                &payload[4..]
            }
            b"jxlc" | b"jxlp" | b"ftyp" | b"JXL " => return None,
            b"jbrd" => {
                if reconstruction || payload.is_empty() {
                    return None;
                }
                reconstruction = true;
                continue;
            }
            _ => continue,
        };
        let n = part.len().min(prefix.len() - copied);
        prefix[copied..copied + n].copy_from_slice(&part[..n]);
        copied += n;
    }
    (last && (!recompressed || reconstruction)).then_some(copied)
}
