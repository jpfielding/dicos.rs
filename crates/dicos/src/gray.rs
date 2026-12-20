//! Integer monochrome frames. Preserve stored sample values without display transforms.
use crate::color::encode_frames;
use crate::{
    codec_registry, native_frame, tag, transfer, Dataset, DicosError, GrayImage, PixelData, Vr,
};

fn invalid() -> DicosError {
    DicosError::Validation("invalid single-channel frame index, dimensions or sample layout".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampleKind {
    Unsigned,
    Signed,
    Palette,
}

pub(crate) fn validate_frames<T: Copy + TryInto<i64>>(
    frames: &[GrayImage<T>],
    bits: u16,
    signed: bool,
) -> Result<(u32, u32), DicosError> {
    let first = frames.first().ok_or_else(invalid)?;
    let (w, h) = (first.width(), first.height());
    if !(1..=65535).contains(&w)
        || !(1..=65535).contains(&h)
        || frames.len() > u32::MAX as usize
        || first.num_pixels() > (1 << 28) / if bits > 16 { 2 } else { 1 }
        || bits == 0
        || usize::from(bits) > std::mem::size_of::<T>() * 8
    {
        return Err(invalid());
    }
    let limit = 1i64 << (bits - u16::from(signed));
    let range = if signed { -limit..limit } else { 0..limit };
    if frames.iter().any(|f| {
        (f.width(), f.height()) != (w, h)
            || f.data()
                .iter()
                .any(|&v| !v.try_into().is_ok_and(|n| range.contains(&n)))
    }) {
        return Err(invalid());
    }
    Ok((w, h))
}

#[cfg(feature = "jpegli")]
pub(crate) fn lossless_uid(opts: &jpegli::EncodeOptions) -> &'static str {
    let first_order = if opts.scans.is_empty() {
        opts.predictor == 1
    } else {
        opts.scans.iter().all(|scan| scan.predictor == 1)
    };
    if first_order {
        transfer::JPEG_LOSSLESS_FIRST_ORDER
    } else {
        transfer::JPEG_LOSSLESS
    }
}

#[cfg(feature = "jpegli")]
pub(crate) fn check_lossless_transform(
    opts: &jpegli::EncodeOptions,
    component: usize,
    mut samples: impl Iterator<Item = u16>,
) -> Result<(), DicosError> {
    let shift = opts
        .scans
        .iter()
        .find(|scan| scan.components.contains(&component))
        .map_or(opts.point_transform, |scan| scan.point_transform);
    if shift != 0
        && (shift >= opts.precision || shift >= 16 || samples.any(|v| v & ((1 << shift) - 1) != 0))
    {
        return Err(DicosError::Validation(
            "JPEG Lossless point transform would discard sample bits".into(),
        ));
    }
    Ok(())
}

fn stored_words<T: Copy + Into<i64>>(f: &GrayImage<T>, bits: u16) -> Vec<u16> {
    let mask = u16::MAX >> (16 - bits);
    f.data().iter().map(|&v| v.into() as u16 & mask).collect()
}

struct Layout {
    width: u32,
    height: u32,
    allocated: u16,
    stored: u16,
    high: u16,
    signed: bool,
}

impl Layout {
    fn len(&self) -> usize {
        self.width as usize * self.height as usize
    }

    // JPEG decoders return right-aligned values. Native overlay masks and
    // High Bit shifts do not apply. Interpret signed codes at frame precision.
    #[cfg(any(
        feature = "jpegli-decode",
        feature = "jpegls-decode",
        feature = "jpeg2k-decode",
        feature = "jpeg-extended-decode"
    ))]
    fn jpeg_image(
        &self,
        mut words: Vec<u16>,
        precision: u16,
    ) -> Result<GrayImage<u16>, DicosError> {
        if precision > self.allocated {
            return Err(invalid());
        }
        if self.signed && precision < 16 {
            let shift = 16 - precision;
            for v in &mut words {
                *v = (((*v << shift) as i16) >> shift) as u16;
            }
        }
        GrayImage::from_data(self.width, self.height, words).ok_or_else(invalid)
    }

    // Strip unused bits (including legacy overlays) before extending the sign.
    fn sample(&self, word: u32) -> u32 {
        let aligned = word << (31 - self.high);
        if self.signed {
            ((aligned as i32) >> (32 - self.stored)) as u32
        } else {
            aligned >> (32 - self.stored)
        }
    }
}

impl Dataset {
    // FUJI files with an unknown word size set both bit counts to 0xffff.
    // The JPEG 2000 decoder must confirm an unsigned 16-bit component.
    pub(crate) fn unknown_j2k_word_size(&self) -> bool {
        self.bits_allocated() == Some(u16::MAX)
            && self.get_u16(tag::BITS_STORED) == Some(u16::MAX)
            && self.get_u16(tag::HIGH_BIT) == Some(u16::MAX - 1)
            && self.pixel_representation() == Some(0)
            && self.transfer_syntax().uid() == transfer::JPEG_2000_LOSSLESS
            && matches!(
                self.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("MONOCHROME1" | "MONOCHROME2")
            )
    }

    fn gray_layout(&self, index: usize, wide: bool, indexed: bool) -> Result<Layout, DicosError> {
        let width = u32::from(self.columns().ok_or_else(invalid)?);
        let height = u32::from(self.rows().ok_or_else(invalid)?);
        let allocated = self.bits_allocated().ok_or_else(invalid)?;
        let (stored, high, representation) = if indexed {
            let stored = self.get_u16(tag::BITS_STORED).unwrap_or(allocated);
            (
                stored,
                self.get_u16(tag::HIGH_BIT)
                    .unwrap_or(stored.saturating_sub(1)),
                self.pixel_representation().unwrap_or(0),
            )
        } else {
            (
                self.get_u16(tag::BITS_STORED).ok_or_else(invalid)?,
                self.get_u16(tag::HIGH_BIT).ok_or_else(invalid)?,
                self.pixel_representation().ok_or_else(invalid)?,
            )
        };
        // Some 12-bit JPEG Extended files copy the JPEG precision into
        // Bits Allocated. Only the decompressed word needs rounding here.
        let (allocated, stored, high) = match (allocated, stored, high) {
            (12, 12, 11) if !indexed && self.transfer_syntax().uid() == transfer::JPEG_EXTENDED => {
                (16, 12, 11)
            }
            (u16::MAX, _, _) if self.unknown_j2k_word_size() => (16, 16, 15),
            layout => layout,
        };
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        if indexed {
            if photo != Some("PALETTE COLOR")
                || representation != 0
                || !matches!(allocated, 8 | 16)
                || width * height > (1 << 28) / 3
            {
                return Err(invalid());
            }
        } else if !matches!(photo, Some("MONOCHROME1" | "MONOCHROME2")) {
            return Err(invalid());
        }
        let pd = self.pixel_data().ok_or_else(invalid)?;
        let count = match self.get(tag::NUMBER_OF_FRAMES) {
            Some(e) => e.value.as_u32().ok_or_else(invalid)? as usize,
            None => 1,
        };
        if width == 0
            || height == 0
            || width * height > (1 << 28) / if wide { 2 } else { 1 }
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(1)
            || representation > 1
            || !matches!(allocated, 1 | 8 | 16 | 24 | 32)
            || wide != (allocated > 16)
            || stored == 0
            || high >= allocated
            || stored > high + 1
            || pd.is_compressed() != self.is_encapsulated()
            || index >= count
            || (!self.transfer_syntax().is_jpeg_2000_mc() && pd.num_frames() != count)
        {
            return Err(invalid());
        }
        Ok(Layout {
            width,
            height,
            allocated,
            stored,
            high,
            signed: representation == 1,
        })
    }

    /// Read a zero-based monochrome frame with 1, 8 or 16 bits allocated.
    /// Signed samples are sign-extended two's-complement words (cast to i16).
    /// No windowing, rescaling or MONOCHROME1 inversion is applied.
    pub fn gray_frame(&self, index: usize) -> Result<GrayImage<u16>, DicosError> {
        self.gray_frame_reduced(index, 0)
    }

    /// Decode a monochrome frame, omitting `reduce` finest JPEG 2000 or HTJ2K
    /// wavelet levels. Zero works for all supported syntaxes. Each step halves
    /// the reference grid, rounding both endpoints up. Missing levels are errors.
    pub fn gray_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<GrayImage<u16>, DicosError> {
        self.single_channel_frame(index, false, reduce)
    }

    pub(crate) fn check_reduction(&self, reduce: u8) -> Result<(), DicosError> {
        if reduce != 0 {
            let ts = self.transfer_syntax();
            if !(cfg!(feature = "jpeg2k-decode") && ts.is_jpeg_2000()
                || cfg!(feature = "htj2k-decode") && ts.is_htj2k())
            {
                return Err(DicosError::Validation(
                    "resolution reduction requires a JPEG 2000 or HTJ2K frame".into(),
                ));
            }
        }
        Ok(())
    }

    /// Read the unsigned indices of a PALETTE COLOR frame before lookup or clipping.
    pub fn palette_indices(&self, index: usize) -> Result<GrayImage<u16>, DicosError> {
        self.palette_indices_reduced(index, 0)
    }

    /// Read palette indices at exact JPEG 2000 or HTJ2K grid positions.
    /// Unlike wavelet reduction, this decodes the full plane before selecting
    /// every 2^reduce-th sample on the absolute grid. No indices are blended.
    pub fn palette_indices_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<GrayImage<u16>, DicosError> {
        self.single_channel_frame(index, true, reduce)
    }

    fn single_channel_frame(
        &self,
        index: usize,
        indexed: bool,
        reduce: u8,
    ) -> Result<GrayImage<u16>, DicosError> {
        self.check_reduction(reduce)?;
        let layout = self.gray_layout(index, false, indexed)?;
        #[cfg(feature = "jpeg2k-decode")]
        if self.transfer_syntax().is_jpeg_2000_mc() {
            let plane = self
                .jpeg2k_collection_frame(index, 1, reduce, jpeg2k::decode_planar)?
                .components
                .remove(0);
            return GrayImage::from_data(plane.width, plane.height, plane.samples)
                .ok_or_else(invalid);
        }
        let (w, h, n) = (layout.width, layout.height, layout.len());
        let pd = self.pixel_data().ok_or_else(invalid)?;
        let mut pixels = if let Some(frame) = pd.native_frame(index) {
            if frame.len() != n {
                return Err(invalid());
            }
            frame.to_vec()
        } else {
            let frame = pd.encapsulated_frame(index).ok_or_else(invalid)?;
            let syntax = self.transfer_syntax();
            // DCT samples are already right-aligned. Applying a conflicting
            // native layout here would silently shift or truncate them.
            if syntax.is_jpeg_dct()
                && (indexed
                    || layout.signed
                    || layout.high + 1 != layout.stored
                    || layout.allocated != layout.stored.next_multiple_of(8)
                    || (syntax.uid() == transfer::JPEG_BASELINE && layout.stored != 8))
            {
                return Err(invalid());
            }
            match syntax.uid() {
                #[cfg(feature = "jpeg-xl-decode")]
                _ if syntax.is_jpeg_xl() => self.jxl_samples(frame, 1, |v| v as u16)?,
                #[cfg(feature = "htj2k-decode")]
                _ if syntax.is_htj2k() => {
                    return Ok(self.ht_pixels(frame, reduce, |v| v as u16)?.into_gray());
                }
                #[cfg(any(
                    feature = "jpegli-decode",
                    feature = "jpegls-decode",
                    feature = "jpeg-extended-decode"
                ))]
                uid if syntax.is_jpeg_lossless() || syntax.is_jpeg_ls() => {
                    let samples = codec_registry::decode_frame(frame, w, h, uid)?;
                    let precision = codec_registry::jpeg_precision(frame)?;
                    // DCMTK true lossless can compress the entire allocated word,
                    // including unused upper bits. For a right-aligned signed
                    // field the sign then belongs to Bits Stored.
                    let sign_bits = if layout.signed
                        && precision == layout.allocated
                        && layout.high + 1 == layout.stored
                        && syntax.uid() != transfer::JPEG_LS_NEAR_LOSSLESS
                    {
                        layout.stored
                    } else {
                        precision
                    };
                    return layout.jpeg_image(samples, sign_bits);
                }
                #[cfg(feature = "jpeg2k-decode")]
                transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000 => {
                    let decode = if indexed && reduce != 0 {
                        jpeg2k::decode_indices
                    } else {
                        jpeg2k::decode_planar
                    };
                    let plane = self
                        .jpeg2k_image(frame, n, 1, reduce, decode)?
                        .components
                        .remove(0);
                    return Layout {
                        width: plane.width,
                        height: plane.height,
                        ..layout
                    }
                    .jpeg_image(plane.samples, plane.precision.into());
                }
                #[cfg(feature = "jpeg-extended-decode")]
                uid if uid != transfer::JPEG_BASELINE && syntax.is_jpeg_dct() => {
                    let p = crate::jpeg_extended::process(uid).ok_or_else(invalid)?;
                    crate::jpeg_extended::decode_gray(p, frame, w, h, Some(layout.stored))?
                }
                #[cfg(feature = "rle-decode")]
                transfer::RLE_LOSSLESS => jpegrle::decode_gray(frame, w, h, layout.allocated)
                    .map_err(crate::color::backend("RLE"))?,
                uid @ (transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED) => {
                    let raw = native_frame::decode(
                        uid,
                        frame,
                        (n as u64 * u64::from(layout.allocated)).div_ceil(8) as usize,
                    )?;
                    match layout.allocated {
                        1 => native_frame::unpack_bits(&raw, n),
                        8 => raw.iter().copied().map(u16::from).collect(),
                        _ => native_frame::unpack_words(&raw),
                    }
                }
                uid => codec_registry::decode_frame(frame, w, h, uid)?,
            }
        };
        if layout.stored < 16 {
            for v in &mut pixels {
                *v = layout.sample(u32::from(*v)) as u16;
            }
        }
        GrayImage::from_data(w, h, pixels).ok_or_else(invalid)
    }

    /// Exchange the two 16-bit words of every native 32-bit integer sample.
    ///
    /// Use once after parsing a known legacy big-endian OW file whose producer
    /// reversed complete 32-bit samples. The standard OW order remains the
    /// default. This operation is its own inverse and leaves metadata intact.
    pub fn swap_32bit_pixel_words(&mut self) -> Result<(), DicosError> {
        if self.bits_allocated() != Some(32) || self.is_encapsulated() {
            return Err(invalid());
        }
        let Some(crate::Element {
            value: crate::Value::PixelData(PixelData::Native { frames }),
            ..
        }) = self.get_mut(tag::PIXEL_DATA)
        else {
            return Err(invalid());
        };
        if frames.is_empty() || frames.iter().any(|f| f.is_empty() || f.len() % 2 != 0) {
            return Err(invalid());
        }
        for frame in frames {
            for sample in frame.chunks_exact_mut(2) {
                sample.swap(0, 1);
            }
        }
        Ok(())
    }

    /// Read a native, encapsulated uncompressed, deflated, JPEG XL, HTJ2K, JPEG 2000 or four-plane RLE monochrome frame.
    /// Signed samples are sign-extended two's-complement words (cast to i32).
    pub fn gray32_frame(&self, index: usize) -> Result<GrayImage<u32>, DicosError> {
        self.gray32_frame_reduced(index, 0)
    }
    /// Like [`Self::gray_frame_reduced`] for 24- and 32-bit allocations.
    pub fn gray32_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<GrayImage<u32>, DicosError> {
        self.check_reduction(reduce)?;
        let layout = self.gray_layout(index, true, false)?;
        #[cfg(feature = "jpeg2k-decode")]
        if self.transfer_syntax().is_jpeg_2000_mc() {
            let plane = self
                .jpeg2k_collection_frame(index, 1, reduce, jpeg2k::decode_planar32)?
                .components
                .remove(0);
            return GrayImage::from_data(plane.width, plane.height, plane.samples)
                .ok_or_else(invalid);
        }
        let (w, h, n) = (layout.width, layout.height, layout.len());
        let pd = self.pixel_data().ok_or_else(invalid)?;
        let mut pixels: Vec<u32> = if let Some(words) = pd.native_frame(index) {
            if words.len() != 2 * n {
                return Err(invalid());
            }
            words
                .chunks_exact(2)
                .map(|p| u32::from(p[0]) | (u32::from(p[1]) << 16))
                .collect()
        } else {
            let frame = pd.encapsulated_frame(index).ok_or_else(invalid)?;
            match self.transfer_syntax().uid() {
                #[cfg(feature = "jpeg-xl-decode")]
                _ if self.transfer_syntax().is_jpeg_xl() => self.jxl_samples(frame, 1, |v| v)?,
                #[cfg(feature = "htj2k-decode")]
                transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL | transfer::HTJ2K => {
                    return Ok(self.ht_pixels(frame, reduce, |v| v as u32)?.into_gray());
                }
                #[cfg(feature = "jpeg2k-decode")]
                transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000 => {
                    let plane = self
                        .jpeg2k_image(frame, n, 1, reduce, jpeg2k::decode_planar32)?
                        .components
                        .remove(0);
                    return GrayImage::from_data(plane.width, plane.height, plane.samples)
                        .ok_or_else(invalid);
                }
                #[cfg(feature = "rle-decode")]
                transfer::RLE_LOSSLESS if layout.allocated == 32 => {
                    jpegrle::decode_gray32(frame, w, h).map_err(crate::color::backend("RLE"))?
                }
                uid @ (transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED) => {
                    let width = usize::from(layout.allocated / 8);
                    native_frame::decode(uid, frame, width * n)?
                        .chunks_exact(width)
                        .map(|b| {
                            u32::from_le_bytes([b[0], b[1], b[2], b.get(3).copied().unwrap_or(0)])
                        })
                        .collect()
                }
                uid => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
            }
        };
        if layout.stored < 32 {
            for v in &mut pixels {
                *v = layout.sample(*v);
            }
        }
        GrayImage::from_data(w, h, pixels).ok_or_else(invalid)
    }

    /// Read a 40–64 bit monochrome allocation. Cast signed samples to i64.
    pub fn gray64_frame(&self, index: usize) -> Result<GrayImage<u64>, DicosError> {
        self.gray64_frame_reduced(index, 0)
    }
    /// Like [Self::gray64_frame] with optional JPEG 2000 resolution reduction.
    pub fn gray64_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<GrayImage<u64>, DicosError> {
        self.check_reduction(reduce)?;
        #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
        if self.transfer_syntax().is_jpeg_2000() || self.transfer_syntax().is_htj2k() {
            let plane = self.jpeg2k_40_frame(index, 1, reduce)?.components.remove(0);
            return GrayImage::from_data(plane.width, plane.height, plane.samples)
                .ok_or_else(invalid);
        }
        Ok(self.native_wide_frame::<1>(index)?.into_gray())
    }

    /// Store unsigned samples with 1..=16 bits stored. One bit selects
    /// binary storage. Other precisions use 8 or 16 bits per sample.
    /// Supports explicit little endian, encapsulated uncompressed, both deflate syntaxes, RLE, JPEG Lossless,
    /// lossless JPEG-LS, JPEG XL, JPEG 2000 and HTJ2K. Both JPEG 2000 families allocate at least 8 bits.
    pub fn set_gray_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_integer_frames(frames, bits, SampleKind::Unsigned, uid)
    }

    /// Encode unsigned 2–24 bit JPEG XL Modular frames. The absolute error
    /// in stored sample units is at most `max_error`, in `1..2^(bits-1)`.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_jpeg_xl_lossy_gray_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        max_error: u32,
    ) -> Result<(), DicosError> {
        self.encode_lossy_xl_gray(frames, bits, max_error, false)
    }

    /// Like [`Self::set_jpeg_xl_lossy_gray_frames`] for signed samples.
    /// Negative samples remain negative and nonnegative samples remain nonnegative.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_signed_jpeg_xl_lossy_gray_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        max_error: u32,
    ) -> Result<(), DicosError> {
        self.encode_lossy_xl_gray(frames, bits, max_error, true)
    }

    #[cfg(feature = "jpeg-xl")]
    fn encode_lossy_xl_gray<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        max_error: u32,
        signed: bool,
    ) -> Result<(), DicosError> {
        let format = crate::jxl::Modular::bounded(bits, signed, max_error)?;
        let (w, h) = validate_frames(frames, bits, signed)?;
        let pd = encode_frames(frames, |f, out| {
            Ok(format.encode(w, h, 1, |i| f.data()[i].into() as u32, out)?)
        })?;
        self.record_lossy("ISO_18181_1", frames[0].num_pixels(), bits, &pd)?;
        self.install_gray(w, h, bits, signed, transfer::JPEG_XL, pd);
        Ok(())
    }

    /// Encode unsigned 1–32 bit monochrome with irreversible HTJ2K.
    /// Quality ranges from 1 to 100. All settings are lossy.
    #[cfg(feature = "htj2k")]
    pub fn set_htj2k_lossy_gray_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        quality: u8,
    ) -> Result<(), DicosError> {
        self.encode_lossy_ht_gray(frames, bits, quality, false)
    }

    /// Encode signed 1–32 bit monochrome with irreversible HTJ2K.
    /// Quality ranges from 1 to 100. All settings are lossy.
    #[cfg(feature = "htj2k")]
    pub fn set_signed_htj2k_lossy_gray_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        quality: u8,
    ) -> Result<(), DicosError> {
        self.encode_lossy_ht_gray(frames, bits, quality, true)
    }

    #[cfg(feature = "htj2k")]
    fn encode_lossy_ht_gray<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        quality: u8,
        signed: bool,
    ) -> Result<(), DicosError> {
        if bits > 32 {
            return Err(invalid());
        }
        let (w, h) = validate_frames(frames, bits, signed)?;
        let format = crate::ht::Format {
            uid: transfer::HTJ2K,
            bits,
            signed,
            channels: 1,
            color_transform: false,
            quality: Some(quality),
        };
        let pd = encode_frames(frames, |f, out| {
            Ok(format.encode(w, h, |i, _| f.data()[i].into() as i32, out)?)
        })?;
        self.record_lossy("ISO_15444_15", frames[0].num_pixels(), bits, &pd)?;
        self.install_gray(w, h, bits, signed, transfer::HTJ2K, pd);
        Ok(())
    }

    /// Store signed monochrome samples in their declared two's-complement precision.
    pub fn set_signed_gray_frames(
        &mut self,
        frames: &[GrayImage<i16>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_integer_frames(frames, bits, SampleKind::Signed, uid)
    }

    /// Encode unsigned 17–24 bit monochrome frames as JPEG XL Lossless.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_jpeg_xl_gray32_frames(
        &mut self,
        frames: &[GrayImage<u32>],
        bits: u16,
    ) -> Result<(), DicosError> {
        self.set_gray24_frames(frames, bits, transfer::JPEG_XL_LOSSLESS)
    }

    /// Encode signed 17–24 bit monochrome frames as JPEG XL Lossless.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_signed_jpeg_xl_gray32_frames(
        &mut self,
        frames: &[GrayImage<i32>],
        bits: u16,
    ) -> Result<(), DicosError> {
        self.set_signed_gray24_frames(frames, bits, transfer::JPEG_XL_LOSSLESS)
    }

    /// Store 17–24 bits per sample in a 24-bit allocation.
    pub fn set_gray24_frames(
        &mut self,
        frames: &[GrayImage<u32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !(17..=24).contains(&bits) {
            return Err(invalid());
        }
        self.set_integer_frames(frames, bits, SampleKind::Unsigned, uid)
    }

    /// Signed counterpart to [`Self::set_gray24_frames`].
    pub fn set_signed_gray24_frames(
        &mut self,
        frames: &[GrayImage<i32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !(17..=24).contains(&bits) {
            return Err(invalid());
        }
        self.set_integer_frames(frames, bits, SampleKind::Signed, uid)
    }

    /// Store 32-bit unsigned samples. Four-plane RLE is a compatibility extension.
    pub fn set_gray32_frames(
        &mut self,
        frames: &[GrayImage<u32>],
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_gray32_frames_with_precision(frames, 32, uid)
    }

    /// Store unsigned 17–32 bit monochrome samples with a byte-aligned allocation.
    pub fn set_gray32_frames_with_precision(
        &mut self,
        frames: &[GrayImage<u32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !(17..=32).contains(&bits) {
            return Err(invalid());
        }
        self.set_integer_frames(frames, bits, SampleKind::Unsigned, uid)
    }

    /// Store 32-bit signed samples. Four-plane RLE is a compatibility extension.
    pub fn set_signed_gray32_frames(
        &mut self,
        frames: &[GrayImage<i32>],
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_signed_gray32_frames_with_precision(frames, 32, uid)
    }

    /// Store signed 17–32 bit monochrome samples with a byte-aligned allocation.
    pub fn set_signed_gray32_frames_with_precision(
        &mut self,
        frames: &[GrayImage<i32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !(17..=32).contains(&bits) {
            return Err(invalid());
        }
        self.set_integer_frames(frames, bits, SampleKind::Signed, uid)
    }

    /// Store unsigned monochrome frames using arithmetic JPEG Lossless.
    #[cfg(feature = "jpeg-extended")]
    pub fn set_arithmetic_jpeg_gray_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        opts: crate::jpeg_extended::LosslessOptions,
    ) -> Result<(), DicosError> {
        self.encode_arithmetic_gray(frames, false, opts)
    }

    /// Store signed monochrome frames using arithmetic JPEG Lossless.
    #[cfg(feature = "jpeg-extended")]
    pub fn set_signed_arithmetic_jpeg_gray_frames(
        &mut self,
        frames: &[GrayImage<i16>],
        opts: crate::jpeg_extended::LosslessOptions,
    ) -> Result<(), DicosError> {
        self.encode_arithmetic_gray(frames, true, opts)
    }

    #[cfg(feature = "jpeg-extended")]
    fn encode_arithmetic_gray<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        signed: bool,
        opts: crate::jpeg_extended::LosslessOptions,
    ) -> Result<(), DicosError> {
        let bits = opts.precision;
        if !(2..=16).contains(&bits) {
            return Err(invalid());
        }
        let (w, h) = validate_frames(frames, bits, signed)?;
        let pd = encode_frames(frames, |frame, out| {
            *out = opts.encode(&stored_words(frame, bits), w, h, false)?;
            Ok(())
        })?;
        self.install_gray(w, h, bits, signed, transfer::JPEG_LOSSLESS_ARITHMETIC, pd);
        Ok(())
    }

    /// Store unsigned monochrome frames with an explicit JPEG Lossless predictor.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_gray_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        self.encode_lossless_gray(frames, false, lossless_uid(opts), opts)
    }

    /// Store signed monochrome frames using the declared JPEG Lossless precision.
    #[cfg(feature = "jpegli")]
    pub fn set_signed_jpeg_lossless_gray_frames(
        &mut self,
        frames: &[GrayImage<i16>],
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        self.encode_lossless_gray(frames, true, lossless_uid(opts), opts)
    }

    #[cfg(feature = "jpegli")]
    fn encode_lossless_gray<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        signed: bool,
        uid: &str,
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        let bits = u16::from(opts.precision);
        let (w, h) = validate_frames(frames, bits, signed)?;
        let pd = encode_frames(frames, |f, out| {
            let samples = stored_words(f, bits);
            check_lossless_transform(opts, 0, samples.iter().copied())?;
            jpegli::encode_with_options(&samples, w, h, opts, out)
                .map_err(crate::color::backend("JPEG Lossless"))
        })?;
        self.install_gray(w, h, bits, signed, uid, pd);
        Ok(())
    }

    /// Store unsigned monochrome frames using a common explicit JPEG-LS precision.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_gray_frames(
        &mut self,
        frames: &[GrayImage<u16>],
        opts: &jpegls::EncodeOptions,
    ) -> Result<(), DicosError> {
        self.encode_jpegls_gray(frames, false, opts)
    }

    /// Store signed monochrome frames. Values near either signed extreme are
    /// rejected when NEAR could move a reconstructed sample across the sign bit.
    #[cfg(feature = "jpegls")]
    pub fn set_signed_jpegls_gray_frames(
        &mut self,
        frames: &[GrayImage<i16>],
        opts: &jpegls::EncodeOptions,
    ) -> Result<(), DicosError> {
        self.encode_jpegls_gray(frames, true, opts)
    }

    #[cfg(feature = "jpegls")]
    fn encode_jpegls_gray<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        signed: bool,
        opts: &jpegls::EncodeOptions,
    ) -> Result<(), DicosError> {
        if opts.uses_extensions() {
            return Err(DicosError::Validation(
                "DICOM JPEG-LS requires Part 1 encoding".into(),
            ));
        }
        let bits = u16::from(opts.precision.ok_or_else(|| {
            DicosError::Validation("JPEG-LS requires an explicit precision".into())
        })?);
        let (w, h) = validate_frames(frames, bits, signed)?;
        if opts.mapping_tables.iter().any(Option::is_some) {
            return Err(DicosError::Validation(
                "monochrome frames require direct JPEG-LS samples".into(),
            ));
        }
        // JPEG-LS predicts unsigned words. In the shifted domain the sign
        // boundary lies between the two middle codes, not at zero.
        if signed {
            let shift = opts
                .scans
                .first()
                .map_or(opts.point_transform, |scan| scan.point_transform);
            if u16::from(shift) >= bits {
                return Err(DicosError::Validation(
                    "JPEG-LS shift removes the sign bit".into(),
                ));
            }
            let margin = i64::from(opts.max_near()) << shift;
            let bound = (1i64 << (bits - 1)) - margin;
            if margin > 0
                && frames
                    .iter()
                    .flat_map(|f| f.data())
                    .any(|&v| !(-bound..bound).contains(&v.into()))
            {
                return Err(DicosError::Validation(
                    "JPEG-LS NEAR could cross the signed sample boundary".into(),
                ));
            }
        }
        let pd = encode_frames(frames, |f, out| {
            jpegls::encode_image(&stored_words(f, bits), w, h, 1, opts, out)
                .map_err(crate::color::backend("JPEG-LS"))
        })?;
        let uid = self.jpegls_syntax(opts, frames[0].num_pixels(), bits, &pd)?;
        self.install_gray(w, h, bits, signed, uid, pd);
        Ok(())
    }

    pub(crate) fn set_integer_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[GrayImage<T>],
        bits: u16,
        kind: SampleKind,
        uid: &str,
    ) -> Result<(), DicosError> {
        let signed = kind == SampleKind::Signed;
        #[cfg(feature = "jpeg-extended")]
        if let Some(p) = crate::jpeg_extended::process(uid).filter(|p| p.hierarchical_lossless()) {
            if !(2..=16).contains(&bits) {
                return Err(invalid());
            }
            let (w, h) = validate_frames(frames, bits, signed)?;
            let pd = encode_frames(frames, |f, out| {
                *out = p.encode_hierarchy(&stored_words(f, bits), w, h, bits, false)?;
                Ok(())
            })?;
            self.install_gray(w, h, bits, signed, uid, pd);
            return Ok(());
        }
        #[cfg(feature = "jpeg-extended")]
        if uid == transfer::JPEG_LOSSLESS_ARITHMETIC {
            return self.encode_arithmetic_gray(
                frames,
                signed,
                crate::jpeg_extended::LosslessOptions::new(bits),
            );
        }
        #[cfg(feature = "jpegli")]
        if matches!(
            uid,
            transfer::JPEG_LOSSLESS | transfer::JPEG_LOSSLESS_FIRST_ORDER
        ) && (2..=16).contains(&bits)
        {
            let mut opts = jpegli::EncodeOptions::default();
            opts.precision = bits as u8;
            return self.encode_lossless_gray(frames, signed, uid, &opts);
        }
        #[cfg(feature = "jpegls")]
        if uid == transfer::JPEG_LS_LOSSLESS && (2..=16).contains(&bits) {
            let mut opts = jpegls::EncodeOptions::default();
            opts.precision = Some(bits as u8);
            return self.encode_jpegls_gray(frames, signed, &opts);
        }
        let (w, h) = validate_frames(frames, bits, signed)?;
        #[cfg(feature = "jpeg2k")]
        if kind != SampleKind::Palette
            && matches!(
                uid,
                transfer::JPEG_2000_MC_LOSSLESS | transfer::JPEG_2000_MC
            )
        {
            return self.set_component_frames(
                (w, h),
                bits,
                signed,
                uid,
                (frames.len(), 1),
                |i, _| frames[i].data().iter().copied().map(Into::into).collect(),
            );
        }
        let allocated = if bits == 1
            && kind != SampleKind::Palette
            && !matches!(
                uid,
                transfer::JPEG_2000_LOSSLESS
                    | transfer::HTJ2K_LOSSLESS
                    | transfer::HTJ2K_LOSSLESS_RPCL
                    | transfer::HTJ2K
            ) {
            1
        } else {
            bits.next_multiple_of(8)
        };
        let word32 = |v: T| v.into() as u32 & (u32::MAX >> (32 - bits));
        let words = |f: &GrayImage<T>| -> Vec<u16> {
            if allocated == 32 {
                f.data()
                    .iter()
                    .flat_map(|&v| {
                        let x = word32(v);
                        [x as u16, (x >> 16) as u16]
                    })
                    .collect()
            } else {
                stored_words(f, bits)
            }
        };
        let pd = match uid {
            #[cfg(feature = "jpeg-xl")]
            transfer::JPEG_XL_LOSSLESS | transfer::JPEG_XL if kind != SampleKind::Palette => {
                encode_frames(frames, |f, out| {
                    Ok(crate::jxl::Modular::lossless(bits).encode(
                        w,
                        h,
                        1,
                        |i| f.data()[i].into() as u32,
                        out,
                    )?)
                })?
            }
            #[cfg(feature = "htj2k")]
            transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL | transfer::HTJ2K
                if kind != SampleKind::Palette || uid != transfer::HTJ2K =>
            {
                let format = crate::ht::Format {
                    quality: None,
                    uid,
                    bits,
                    signed,
                    channels: 1,
                    color_transform: false,
                };
                encode_frames(frames, |f, out| {
                    Ok(format.encode(w, h, |i, _| f.data()[i].into() as i32, out)?)
                })?
            }
            #[cfg(feature = "jpeg2k")]
            transfer::JPEG_2000_LOSSLESS if allocated <= 16 => {
                let mut opts = jpeg2k::Jpeg2kOptions::default();
                opts.precision = bits as u8;
                opts.signed = signed;
                encode_frames(frames, |f, out| {
                    let samples: Vec<_> = f.data().iter().map(|&v| v.into() as u16).collect();
                    jpeg2k::encode(&samples, w, h, &opts, out)
                        .map_err(crate::color::backend("JPEG 2000"))
                })?
            }
            #[cfg(feature = "jpeg2k")]
            transfer::JPEG_2000_LOSSLESS if allocated > 16 => {
                let mut opts = jpeg2k::Jpeg2kOptions::default();
                opts.precision = bits as u8;
                opts.signed = signed;
                encode_frames(frames, |f, out| {
                    let samples: Vec<_> = f.data().iter().map(|&v| v.into() as u32).collect();
                    jpeg2k::encode_gray32(&samples, w, h, &opts, out)
                        .map_err(crate::color::backend("JPEG 2000"))
                })?
            }
            _ if allocated == 24 => {
                let mask = (1u32 << bits) - 1;
                native_frame::encode_cells(
                    uid,
                    3,
                    frames.iter().map(|frame| {
                        frame
                            .data()
                            .iter()
                            .map(|&v| u64::from(v.into() as u32 & mask))
                    }),
                )?
            }
            transfer::EXPLICIT_VR_LITTLE_ENDIAN
            | transfer::IMPLICIT_VR_LITTLE_ENDIAN
            | transfer::EXPLICIT_VR_BIG_ENDIAN
            | transfer::DEFLATED_EXPLICIT_VR => {
                PixelData::native(frames.iter().map(words).collect())
            }
            transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED => {
                encode_frames(frames, |f, out| {
                    if allocated == 1 {
                        native_frame::encode_bits(
                            uid,
                            f.data().iter().map(|&v| v.into() as u16),
                            out,
                        )
                    } else {
                        native_frame::encode_words(uid, &words(f), allocated, out)
                    }
                })?
            }
            #[cfg(feature = "rle")]
            transfer::RLE_LOSSLESS => encode_frames(frames, |f, out| {
                if allocated == 32 {
                    let pixels: Vec<u32> = f.data().iter().copied().map(word32).collect();
                    jpegrle::encode_gray32(&pixels, w, h, out)
                } else {
                    jpegrle::encode_gray(&words(f), w, h, allocated, out)
                }
                .map_err(crate::color::backend("RLE"))
            })?,
            _ => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
        };
        self.install_gray(w, h, bits, signed, uid, pd);
        self.put_u16(tag::BITS_ALLOCATED, Vr::US, allocated);
        Ok(())
    }

    pub(crate) fn install_gray(
        &mut self,
        w: u32,
        h: u32,
        bits: u16,
        signed: bool,
        uid: &str,
        pd: PixelData,
    ) {
        self.install_unsigned_frames(w, h, bits, uid, pd);
        self.put_u16(tag::PIXEL_REPRESENTATION, Vr::US, u16::from(signed));
        self.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 1);
        self.remove(tag::PLANAR_CONFIGURATION);
        if self.get_string(tag::PHOTOMETRIC_INTERPRETATION) != Some("MONOCHROME1") {
            self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "MONOCHROME2");
        }
    }
}
