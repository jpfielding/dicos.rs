//! Recode stored samples directly, retaining palette indices and YBR components.
use crate::{color::backend, tag, transfer, Dataset, DicosError, PixelData, Vr};

fn invalid() -> DicosError {
    DicosError::Validation("invalid RLE pixel layout or frame count".into())
}

struct Layout {
    w: u32,
    h: u32,
    bits: u16,
    channels: usize,
    planar: bool,
}

impl Layout {
    fn read(ds: &Dataset) -> Result<Self, DicosError> {
        let w = u32::from(ds.columns().ok_or_else(invalid)?);
        let h = u32::from(ds.rows().ok_or_else(invalid)?);
        let bits = ds.bits_allocated().ok_or_else(invalid)?;
        let stored = ds.get_u16(tag::BITS_STORED).ok_or_else(invalid)?;
        let channels = usize::from(ds.get_u16(tag::SAMPLES_PER_PIXEL).ok_or_else(invalid)?);
        let planar = ds.get_u16(tag::PLANAR_CONFIGURATION);
        let photo = ds
            .get_string(tag::PHOTOMETRIC_INTERPRETATION)
            .ok_or_else(invalid)?;
        let sign = ds.pixel_representation().ok_or_else(invalid)?;
        match (photo, channels, planar, sign, bits) {
            ("MONOCHROME1" | "MONOCHROME2", 1, None, 0 | 1, 1 | 8 | 16 | 32)
            | ("PALETTE COLOR", 1, None, 0, 8 | 16)
            | ("RGB" | "YBR_FULL", 3, Some(0 | 1), 0, 8 | 16 | 32) => {}
            _ => return Err(invalid()),
        }
        let frames = ds.pixel_data().ok_or_else(invalid)?.num_frames();
        let declared = match ds.get(tag::NUMBER_OF_FRAMES) {
            Some(elem) => elem.value.as_u32().ok_or_else(invalid)? as usize,
            None => 1,
        };
        if w == 0
            || h == 0
            || frames == 0
            || declared != frames
            || stored == 0
            || stored > bits
            || ds.get_u16(tag::HIGH_BIT) != Some(stored - 1)
            || w as usize * h as usize > (1 << 28) / channels / usize::from(bits.div_ceil(16))
        {
            return Err(invalid());
        }
        Ok(Self {
            w,
            h,
            bits,
            channels,
            planar: planar == Some(1),
        })
    }

    fn index(&self, i: usize, c: usize) -> usize {
        if self.planar {
            c * self.w as usize * self.h as usize + i
        } else {
            i * self.channels + c
        }
    }

    #[cfg(feature = "rle")]
    fn encode(&self, words: &[u16], out: &mut Vec<u8>) -> Result<(), DicosError> {
        let (w, h) = (self.w, self.h);
        let n = w as usize * h as usize;
        if words.len() != n * self.channels * usize::from(self.bits.div_ceil(16)) {
            return Err(invalid());
        }
        let wide = |i: usize| u32::from(words[2 * i]) | u32::from(words[2 * i + 1]) << 16;
        match (self.channels, self.bits) {
            (1, 32) => jpegrle::encode_gray32(&(0..n).map(wide).collect::<Vec<_>>(), w, h, out),
            (1, _) => jpegrle::encode_gray(words, w, h, self.bits, out),
            (3, 32) => {
                let rgb: Vec<_> = (0..n)
                    .map(|i| std::array::from_fn(|c| wide(self.index(i, c))))
                    .collect();
                jpegrle::encode_rgb32(&rgb, w, h, out)
            }
            _ if self.planar => {
                let rgb: Vec<_> = (0..n)
                    .map(|i| std::array::from_fn(|c| words[self.index(i, c)]))
                    .collect();
                jpegrle::encode_rgb(&rgb, w, h, self.bits, out)
            }
            _ => jpegrle::encode_rgb(bytemuck::cast_slice(words), w, h, self.bits, out),
        }
        .map_err(backend("RLE"))
    }

    fn decode(&self, data: &[u8]) -> Result<Vec<u16>, DicosError> {
        let (w, h) = (self.w, self.h);
        let n = w as usize * h as usize;
        let split = |v: u32| [v as u16, (v >> 16) as u16];
        match (self.channels, self.bits) {
            (1, 32) => Ok(jpegrle::decode_gray32(data, w, h)
                .map_err(backend("RLE"))?
                .into_iter()
                .flat_map(split)
                .collect()),
            (1, _) => jpegrle::decode_gray(data, w, h, self.bits).map_err(backend("RLE")),
            (3, 32) => {
                let mut words = vec![0; 6 * n];
                for (i, pixel) in jpegrle::decode_rgb32(data, w, h)
                    .map_err(backend("RLE"))?
                    .into_iter()
                    .enumerate()
                {
                    for (c, v) in pixel.into_iter().enumerate() {
                        let j = 2 * self.index(i, c);
                        words[j..j + 2].copy_from_slice(&split(v));
                    }
                }
                Ok(words)
            }
            _ => {
                let mut words = vec![0; 3 * n];
                for (i, pixel) in jpegrle::decode_rgb(data, w, h, self.bits)
                    .map_err(backend("RLE"))?
                    .into_iter()
                    .enumerate()
                {
                    for (c, v) in pixel.into_iter().enumerate() {
                        words[self.index(i, c)] = v;
                    }
                }
                Ok(words)
            }
        }
    }
}

impl Dataset {
    /// Compress native integer frames without color conversion, windowing or
    /// changing palette indices. On failure the dataset stays unchanged.
    #[cfg(feature = "rle")]
    pub fn compress_rle(&mut self) -> Result<(), DicosError> {
        let layout = Layout::read(self)?;
        if self.is_encapsulated() {
            return Err(invalid());
        }
        let frames = self
            .pixel_data()
            .and_then(PixelData::native_frames)
            .ok_or_else(invalid)?;
        let pixels = crate::color::encode_frames(frames, |words, out| layout.encode(words, out))?;
        self.replace_pixel_storage(transfer::RLE_LOSSLESS, Vr::OB, pixels);
        Ok(())
    }

    /// Decode RLE to native Explicit VR Little Endian, preserving component
    /// values and the declared planar configuration.
    pub fn decompress_rle(&mut self) -> Result<(), DicosError> {
        let layout = Layout::read(self)?;
        if !self.transfer_syntax().is_rle() {
            return Err(invalid());
        }
        let frames = self
            .pixel_data()
            .and_then(PixelData::encapsulated_frames)
            .ok_or_else(invalid)?;
        let decoded = frames
            .iter()
            .map(|f| layout.decode(f))
            .collect::<Result<_, _>>()?;
        let vr = if layout.bits <= 8 { Vr::OB } else { Vr::OW };
        self.replace_pixel_storage(
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            vr,
            PixelData::native(decoded),
        );
        Ok(())
    }
}
