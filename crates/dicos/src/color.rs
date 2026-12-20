//! Decode stored color frames to RGB or independent Y, Cb, Cr samples.
#[cfg(any(
    feature = "color-jpeg-decode",
    feature = "jpegli-decode",
    feature = "jpegls-decode",
    feature = "rle-decode",
    feature = "htj2k-decode",
    feature = "jpeg2k-decode"
))]
use crate::CodecError;
use crate::{
    tag, transfer, Dataset, DicosError, Element, PixelData, RgbImage, RgbImage32, Value, Vr,
};

#[cfg(feature = "jpegls")]
fn jpegls_rgb_precision(opts: &jpegls::EncodeOptions) -> Result<u16, DicosError> {
    if opts.uses_extensions() {
        return Err(invalid("DICOM JPEG-LS requires Part 1 encoding"));
    }
    let bits = u16::from(
        opts.precision
            .ok_or_else(|| invalid("JPEG-LS requires an explicit precision for RGB frames"))?,
    );
    if opts.mapping_tables.iter().any(Option::is_some) {
        return Err(invalid(
            "RGB frames require direct samples, not JPEG-LS table indices",
        ));
    }
    Ok(bits)
}

pub(crate) const MAX_RGB_PIXELS: usize = (1 << 28) / 3;

/// Channel order for [Dataset::set_binary_color_frames].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryColorLayout {
    /// Interleaved R, G, B triplets.
    Rgb,
    /// Separate R, G, B planes.
    PlanarRgb,
    /// Interleaved Y, Cb, Cr triplets.
    YbrFull,
    /// Separate Y, Cb, Cr planes.
    PlanarYbrFull,
    /// Horizontal pairs sharing chroma, stored as Y1, Y2, Cb, Cr.
    YbrFull422,
}

impl BinaryColorLayout {
    fn samples(self, frame: &RgbImage) -> impl ExactSizeIterator<Item = u16> + '_ {
        let pixels = frame.data();
        let count = pixels.len() * if self == Self::YbrFull422 { 2 } else { 3 };
        (0..count).map(move |i| match self {
            Self::Rgb | Self::YbrFull => pixels[i / 3][i % 3],
            Self::PlanarRgb | Self::PlanarYbrFull => pixels[i % pixels.len()][i / pixels.len()],
            Self::YbrFull422 => {
                let first = 2 * (i / 4);
                match i % 4 {
                    0 => pixels[first][0],
                    1 => pixels[first + 1][0],
                    c => pixels[first][c - 1],
                }
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Output {
    Rgb,
    Ybr,
}

impl Output {
    fn convert_ybr(self, photo: Option<&str>) -> Result<bool, DicosError> {
        let ybr = matches!(photo, Some("YBR_FULL" | "YBR_FULL_422"));
        if self == Self::Ybr && !ybr {
            return Err(invalid("expected YBR_FULL or YBR_FULL_422 samples"));
        }
        Ok(ybr && self == Self::Rgb)
    }
}

fn check_ybr_syntax(uid: &str) -> Result<(), DicosError> {
    if matches!(
        uid,
        transfer::JPEG_XL_LOSSLESS | transfer::JPEG_XL | transfer::JPEG_XL_JPEG_RECOMPRESSION
    ) {
        return Err(invalid("JPEG XL does not support YBR_FULL"));
    }
    Ok(())
}

// Only native and RLE cells retain unused bits around the sample.
fn color_shift(ds: &Dataset, allocated: u16, stored: u16) -> Result<u16, DicosError> {
    let high = ds
        .get_u16(tag::HIGH_BIT)
        .unwrap_or(stored.saturating_sub(1));
    if stored == 0 || high >= allocated || high + 1 < stored {
        return Err(invalid("invalid color High Bit"));
    }
    Ok(high + 1 - stored)
}

fn invalid(reason: &str) -> DicosError {
    DicosError::Validation(reason.into())
}

fn validate_422<T: Copy + Eq>(frames: &[crate::YbrImage<T>], width: u32) -> Result<(), DicosError> {
    if width % 2 != 0 {
        return Err(invalid("YBR_FULL_422 requires an even column count"));
    }
    for frame in frames {
        for pair in frame.data().chunks_exact(2) {
            if pair[0][1..] != pair[1][1..] {
                return Err(invalid("YBR_FULL_422 pixel pairs must share chroma"));
            }
        }
    }
    Ok(())
}

#[cfg(any(
    feature = "color-jpeg-decode",
    feature = "jpegli-decode",
    feature = "jpegls-decode",
    feature = "rle-decode",
    feature = "htj2k-decode",
    feature = "jpeg2k-decode"
))]
pub(crate) fn backend<E: std::error::Error + Send + Sync + 'static>(
    codec: &'static str,
) -> impl FnOnce(E) -> DicosError {
    move |source| {
        CodecError::Backend {
            codec,
            source: Box::new(source),
        }
        .into()
    }
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
fn validate_jpeg2k_options(opts: &jpeg2k::Jpeg2kOptions) -> Result<(), DicosError> {
    if opts.requires_raw_part2() {
        return Err(invalid(
            "DICOM JPEG 2000 excludes custom spatial and point transforms",
        ));
    }
    let uid = match (opts.high_throughput, opts.quantization.is_lossy()) {
        (true, true) if !cfg!(feature = "htj2k") => transfer::HTJ2K,
        (true, false) if !cfg!(feature = "htj2k") => transfer::HTJ2K_LOSSLESS,
        (false, true) if !cfg!(feature = "jpeg2k") => transfer::JPEG_2000,
        (false, false) if !cfg!(feature = "jpeg2k") => transfer::JPEG_2000_LOSSLESS,
        _ => return Ok(()),
    };
    Err(DicosError::UnsupportedTransferSyntax(uid.into()))
}

#[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
fn independent_components(opts: &jpeg2k::Jpeg2kOptions) -> Result<(), DicosError> {
    if opts.multi_component_transform {
        return Err(invalid(
            "YBR_FULL requires independent JPEG 2000 components",
        ));
    }
    Ok(())
}

pub(crate) fn validate_rgb<T: Copy + Into<u64>>(
    frames: &[crate::img::Image<[T; 3]>],
    bits: u16,
) -> Result<(u32, u32), DicosError> {
    let range = match std::mem::size_of::<T>() {
        2 => 1..=16,
        4 => 17..=32,
        8 => 33..=64,
        _ => return Err(invalid("unsupported RGB sample type")),
    };
    if !range.contains(&bits) {
        return Err(invalid("invalid RGB precision"));
    }
    let dimensions = Dataset::validate_wide_rgb(frames)?;
    if bits < 64
        && frames
            .iter()
            .flat_map(|f| f.data().iter().flatten())
            .any(|&v| v.into() >> bits != 0)
    {
        return Err(invalid("color sample exceeds Bits Stored"));
    }
    Ok(dimensions)
}

impl Dataset {
    /// Decode one zero-based frame to row-major RGB triplets, without scaling.
    pub fn rgb_frame(&self, index: usize) -> Result<RgbImage, DicosError> {
        self.rgb_frame_reduced(index, 0)
    }

    /// Recover one zero-based RGB frame affected by the legacy DCMTK
    /// multiframe color-by-plane encoder bug (`dcmdjpeg +wp`).
    /// Use only for known affected files. Applying this to ordinary JPEG
    /// frames mixes unrelated channels and frames.
    pub fn rgb_frame_dcmtk_planar(&self, index: usize) -> Result<RgbImage, DicosError> {
        let syntax = self.transfer_syntax();
        let frames = self.number_of_frames() as usize;
        if frames < 2
            || index >= frames
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(3)
            || !(syntax.is_jpeg_dct()
                || matches!(
                    syntax.uid(),
                    transfer::JPEG_LOSSLESS | transfer::JPEG_LOSSLESS_FIRST_ORDER
                ))
        {
            return Err(invalid("expected a multiframe color JPEG frame in range"));
        }
        // DCMTK treated the entire sequence as three planes. Each recovered
        // frame needs three consecutive planes in that channel-major order.
        let first = index as u64 * 3;
        let count = frames as u64;
        let mut image = self.rgb_frame((first % count) as usize)?;
        for pixel in image.data_mut() {
            let original = *pixel;
            pixel[0] = original[(first / count) as usize];
            // With two frames the third plane comes from the first source too.
            if frames == 2 {
                pixel[2] = original[((first + 2) / count) as usize];
            }
        }
        for channel in 1..frames.min(3) {
            let plane = first + channel as u64;
            let source = self.rgb_frame((plane % count) as usize)?;
            let component = (plane / count) as usize;
            for (pixel, input) in image.data_mut().iter_mut().zip(source.data()) {
                pixel[channel] = input[component];
            }
        }
        Ok(image)
    }

    /// Decode RGB with the reduction semantics of [`Self::gray_frame_reduced`].
    /// Palette images use exact [`Self::palette_indices_reduced`] samples before lookup.
    pub fn rgb_frame_reduced(&self, index: usize, reduce: u8) -> Result<RgbImage, DicosError> {
        decode_reduced(self, index, reduce, Output::Rgb)
    }

    /// Decode full-range Y, Cb, Cr without converting to RGB. Subsampled
    /// chroma is expanded to one pair per pixel. Rejects RGB, RCT and ICT.
    pub fn ybr_frame(&self, index: usize) -> Result<crate::YbrImage, DicosError> {
        self.ybr_frame_reduced(index, 0)
    }

    /// Like [Self::ybr_frame] with optional JPEG 2000 resolution reduction.
    pub fn ybr_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<crate::YbrImage, DicosError> {
        decode_reduced(self, index, reduce, Output::Ybr)
    }

    /// Store triplets with one allocated bit per component, without color conversion.
    /// Each sample must be 0 or 1. YBR_FULL_422 requires even width and shared
    /// chroma for each horizontal pixel pair. Supports Explicit VR Little Endian,
    /// Encapsulated Uncompressed and both DEFLATE transfer syntaxes.
    /// Native frames share bytes, while encapsulated frames each start at bit zero.
    pub fn set_binary_color_frames(
        &mut self,
        frames: &[RgbImage],
        layout: BinaryColorLayout,
        uid: &str,
    ) -> Result<(), DicosError> {
        use BinaryColorLayout::*;
        let (w, h) = validate_rgb(frames, 1)?;
        let photo = match layout {
            Rgb | PlanarRgb => "RGB",
            YbrFull | PlanarYbrFull => "YBR_FULL",
            YbrFull422 => {
                validate_422(frames, w)?;
                "YBR_FULL_422"
            }
        };
        let pd = match uid {
            transfer::EXPLICIT_VR_LITTLE_ENDIAN
            | transfer::IMPLICIT_VR_LITTLE_ENDIAN
            | transfer::EXPLICIT_VR_BIG_ENDIAN
            | transfer::DEFLATED_EXPLICIT_VR => {
                PixelData::native(frames.iter().map(|f| layout.samples(f).collect()).collect())
            }
            transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED => {
                encode_frames(frames, |f, out| {
                    crate::native_frame::encode_bits(uid, layout.samples(f), out)
                })?
            }
            _ => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
        };
        self.install_rgb(w, h, 1, uid, pd);
        self.put_u16(tag::BITS_ALLOCATED, Vr::US, 1);
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        if matches!(layout, PlanarRgb | PlanarYbrFull) {
            self.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        }
        Ok(())
    }

    /// Replace the pixel data and image layout tags with equally sized RGB frames.
    /// `bits` is the stored precision. Storage is rounded up to 8 or 16 bits.
    /// Supports explicit little endian, encapsulated uncompressed, dataset and frame deflation, RLE, JPEG Lossless, planar JPEG-LS, lossless JPEG XL, JPEG 2000 and HTJ2K. The dataset
    /// is unchanged on error. Other metadata remains the caller's responsibility.
    pub fn set_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        match uid {
            #[cfg(feature = "jpeg-extended")]
            transfer::JPEG_LOSSLESS_ARITHMETIC => {
                return self.set_arithmetic_jpeg_rgb_frames(
                    frames,
                    crate::jpeg_extended::LosslessOptions::new(bits),
                )
            }
            #[cfg(feature = "jpegli")]
            transfer::JPEG_LOSSLESS | transfer::JPEG_LOSSLESS_FIRST_ORDER => {
                let mut opts = jpegli::EncodeOptions::default();
                opts.precision =
                    u8::try_from(bits).map_err(|_| invalid("invalid JPEG Lossless precision"))?;
                return self.encode_lossless_rgb(frames, uid, &opts);
            }
            #[cfg(feature = "jpegls")]
            transfer::JPEG_LS_LOSSLESS => {
                return self.set_jpegls_rgb_frames(frames, bits, jpegls::InterleaveMode::Planar)
            }
            #[cfg(feature = "jpeg2k")]
            transfer::JPEG_2000_LOSSLESS => return self.set_jpeg2k_rgb_frames(frames, bits, 0, 0),
            _ => {}
        }
        let (w, h) = validate_rgb(frames, bits)?;
        #[cfg(feature = "jpeg2k")]
        if matches!(
            uid,
            transfer::JPEG_2000_MC_LOSSLESS | transfer::JPEG_2000_MC
        ) {
            return self.set_component_frames(
                (w, h),
                bits,
                false,
                uid,
                (frames.len(), 3),
                |i, c| frames[i].data().iter().map(|p| i64::from(p[c])).collect(),
            );
        }
        let pd = match uid {
            #[cfg(feature = "jpeg-extended")]
            transfer::JPEG_LOSSLESS_HIERARCHICAL
            | transfer::JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC => {
                let p = crate::jpeg_extended::process(uid)
                    .ok_or_else(|| invalid("unknown hierarchical JPEG process"))?;
                encode_frames(frames, |f, out| {
                    *out = p.encode_hierarchy(bytemuck::cast_slice(f.data()), w, h, bits, true)?;
                    Ok(())
                })?
            }
            #[cfg(feature = "jpeg-xl")]
            transfer::JPEG_XL_LOSSLESS | transfer::JPEG_XL => encode_frames(frames, |f, out| {
                Ok(crate::jxl::Modular::lossless(bits).encode(
                    w,
                    h,
                    3,
                    |i| u32::from(f.data()[i / 3][i % 3]),
                    out,
                )?)
            })?,
            #[cfg(feature = "htj2k")]
            transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL | transfer::HTJ2K => {
                let format = crate::ht::Format {
                    quality: None,
                    uid,
                    bits,
                    signed: false,
                    channels: 3,
                    color_transform: false,
                };
                encode_frames(frames, |f, out| {
                    Ok(format.encode(w, h, |i, c| f.data()[i][c] as i32, out)?)
                })?
            }
            transfer::EXPLICIT_VR_LITTLE_ENDIAN
            | transfer::IMPLICIT_VR_LITTLE_ENDIAN
            | transfer::EXPLICIT_VR_BIG_ENDIAN
            | transfer::DEFLATED_EXPLICIT_VR => PixelData::native(
                frames
                    .iter()
                    .map(|f| bytemuck::cast_slice(f.data()).to_vec())
                    .collect(),
            ),
            transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED => {
                encode_frames(frames, |f, out| {
                    crate::native_frame::encode_words(
                        uid,
                        bytemuck::cast_slice(f.data()),
                        bits.next_multiple_of(8),
                        out,
                    )
                })?
            }
            #[cfg(feature = "rle")]
            transfer::RLE_LOSSLESS => encode_frames(frames, |f, out| {
                jpegrle::encode_rgb(f.data(), w, h, bits.next_multiple_of(8), out)
                    .map_err(backend("RLE"))
            })?,
            _ => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
        };
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    /// Encode RGB with the reversible HTJ2K color transform (YBR_RCT).
    /// Accepts 1–32 bits per channel and any of the three HTJ2K transfer syntaxes.
    #[cfg(feature = "htj2k")]
    pub fn set_htj2k_rct_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !matches!(
            uid,
            transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL | transfer::HTJ2K
        ) {
            return Err(DicosError::UnsupportedTransferSyntax(uid.into()));
        }
        self.encode_ht_color(frames, bits, uid, None)
    }

    /// Encode 1–32 bit RGB with irreversible HTJ2K and the ICT color transform.
    /// Quality ranges from 1 to 100. All settings are lossy.
    #[cfg(feature = "htj2k")]
    pub fn set_htj2k_lossy_rgb_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        bits: u16,
        quality: u8,
    ) -> Result<(), DicosError> {
        self.encode_ht_color(frames, bits, transfer::HTJ2K, Some(quality))
    }

    #[cfg(feature = "htj2k")]
    fn encode_ht_color<T: Copy + Into<i64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        bits: u16,
        uid: &str,
        quality: Option<u8>,
    ) -> Result<(), DicosError> {
        if !(1..=32).contains(&bits) || usize::from(bits) > std::mem::size_of::<T>() * 8 {
            return Err(invalid("invalid HTJ2K precision"));
        }
        let (w, h) = Self::validate_wide_rgb(frames)?;
        if frames
            .iter()
            .flat_map(|f| f.data().iter().flatten())
            .any(|&v| !(0..1i64 << bits).contains(&v.into()))
        {
            return Err(invalid("HTJ2K sample outside unsigned range"));
        }
        let format = crate::ht::Format {
            uid,
            bits,
            signed: false,
            channels: 3,
            color_transform: true,
            quality,
        };
        let pd = encode_frames(frames, |f, out| {
            Ok(format.encode(w, h, |i, c| f.data()[i][c].into() as i32, out)?)
        })?;
        if quality.is_some() {
            self.record_lossy("ISO_15444_15", 3 * frames[0].num_pixels(), bits, &pd)?;
        }
        self.install_rgb(w, h, bits, uid, pd);
        self.put_string(
            tag::PHOTOMETRIC_INTERPRETATION,
            Vr::CS,
            if quality.is_some() {
                "YBR_ICT"
            } else {
                "YBR_RCT"
            },
        );
        Ok(())
    }

    /// Decode a Process 14 or SV1 frame in native component order. Signed
    /// samples remain two's-complement codes. No palette or color conversion
    /// is applied. The frame header must agree with the dataset.
    #[cfg(feature = "jpegli-decode")]
    pub fn jpeg_lossless_frame(
        &self,
        index: usize,
    ) -> Result<crate::JpegLosslessFrame, DicosError> {
        self.jpeg_lossless_frame_with_options(index, &Default::default())
    }

    /// Decode native Process 14 planes with explicit legacy producer settings.
    /// Header checks, including SV1 predictor validation, still apply.
    #[cfg(feature = "jpegli-decode")]
    pub fn jpeg_lossless_frame_with_options(
        &self,
        index: usize,
        options: &crate::JpegLosslessDecodeOptions,
    ) -> Result<crate::JpegLosslessFrame, DicosError> {
        self.jpeg_lossless_native(index, None, options)
    }

    /// Recover an abbreviated Process 14 frame with matching external DC
    /// Huffman tables. In-frame definitions override the supplied tables
    /// for this call only. Checked DICOS files require self-contained frames.
    #[cfg(feature = "jpegli-decode")]
    pub fn jpeg_lossless_frame_with_tables(
        &self,
        index: usize,
        tables: &crate::JpegLosslessHuffmanTables,
    ) -> Result<crate::JpegLosslessFrame, DicosError> {
        self.jpeg_lossless_native(index, Some(tables), &Default::default())
    }

    #[cfg(feature = "jpegli-decode")]
    fn jpeg_lossless_native(
        &self,
        index: usize,
        tables: Option<&crate::JpegLosslessHuffmanTables>,
        options: &crate::JpegLosslessDecodeOptions,
    ) -> Result<crate::JpegLosslessFrame, DicosError> {
        let (data, w, h, channels, bits) = self.jpeg_lossless_input(index)?;
        let syntax = self.transfer_syntax();
        crate::jpeg_header::check(data, syntax.uid(), w, h, channels, bits, tables.is_some())
            .ok_or_else(|| invalid("invalid JPEG Lossless header or dataset mismatch"))?;
        match tables {
            Some(tables) => tables.clone().decode_image(data, w.into(), h.into()),
            None => options.decode_image(data, w.into(), h.into()),
        }
        .map_err(backend("JPEG Lossless"))
    }

    /// Recover native sample planes up to the end of an incomplete Process 14
    /// frame. Inspect the validity masks before use. Missing samples are zero.
    /// Recovery can resume at the next expected restart marker. It never
    /// borrows entropy data from the next frame.
    #[cfg(feature = "jpegli-decode")]
    pub fn jpeg_lossless_preview(
        &self,
        index: usize,
    ) -> Result<crate::JpegLosslessPreview, DicosError> {
        let (data, w, h, channels, bits) = self.jpeg_lossless_input(index)?;
        let preview = jpegli::DecodeOptions::default()
            .decode_preview(data, w.into(), h.into())
            .map_err(backend("JPEG Lossless"))?;
        let image = &preview.image;
        if image.planes.len() != usize::from(channels)
            || u16::from(image.precision) != bits
            || (self.transfer_syntax().uid() == transfer::JPEG_LOSSLESS_FIRST_ORDER
                && image.scans.iter().any(|s| s.predictor != 1))
        {
            return Err(invalid("JPEG Lossless preview disagrees with dataset"));
        }
        Ok(preview)
    }

    #[cfg(feature = "jpegli-decode")]
    fn jpeg_lossless_input(&self, index: usize) -> Result<(&[u8], u16, u16, u16, u16), DicosError> {
        let syntax = self.transfer_syntax();
        if !matches!(
            syntax.uid(),
            transfer::JPEG_LOSSLESS | transfer::JPEG_LOSSLESS_FIRST_ORDER
        ) || index >= self.number_of_frames() as usize
        {
            return Err(invalid(
                "expected a JPEG Lossless Process 14 frame in range",
            ));
        }
        let (Some(w @ 1..), Some(h @ 1..), Some(channels @ (1 | 3)), Some(bits)) = (
            self.columns(),
            self.rows(),
            self.get_u16(tag::SAMPLES_PER_PIXEL),
            self.get_u16(tag::BITS_STORED),
        ) else {
            return Err(invalid("invalid JPEG Lossless frame metadata"));
        };
        let data = self
            .pixel_data()
            .and_then(|p| p.encapsulated_frame(index))
            .ok_or_else(|| invalid("missing JPEG Lossless frame"))?;
        Ok((data, w, h, channels, bits))
    }

    /// Store native red, green and blue planes without resampling. Width and
    /// height describe the reference grid. Each component supplies its own
    /// identifier, sampling factors and row-major samples.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_rgb_planes(
        &mut self,
        frames: &[[crate::JpegLosslessComponent; 3]],
        width: u16,
        height: u16,
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        check_lossless_marker(opts.color_marker, false)?;
        self.encode_lossless_planes(frames, width, height, opts)
    }

    #[cfg(feature = "jpegli")]
    fn encode_lossless_planes(
        &mut self,
        frames: &[[crate::JpegLosslessComponent; 3]],
        width: u16,
        height: u16,
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        let pixels = usize::from(width) * usize::from(height);
        if !(1..=MAX_RGB_PIXELS).contains(&pixels)
            || frames.is_empty()
            || frames.len() > i32::MAX as usize
        {
            return Err(invalid("invalid JPEG Lossless frame size or count"));
        }
        let (w, h) = (u32::from(width), u32::from(height));
        let pd = encode_frames(frames, |planes, out| {
            for (channel, plane) in planes.iter().enumerate() {
                crate::gray::check_lossless_transform(
                    opts,
                    channel,
                    plane.samples.iter().copied(),
                )?;
            }
            jpegli::encode_planes(planes, w, h, opts, out).map_err(backend("JPEG Lossless"))
        })?;
        self.install_rgb(
            w,
            h,
            opts.precision.into(),
            crate::gray::lossless_uid(opts),
            pd,
        );
        Ok(())
    }

    /// Store native Y, Cb and Cr planes as YBR_FULL without color conversion.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_ybr_planes(
        &mut self,
        frames: &[[crate::JpegLosslessComponent; 3]],
        width: u16,
        height: u16,
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        check_lossless_marker(opts.color_marker, true)?;
        self.encode_lossless_planes(frames, width, height, opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Encode RGB with JPEG Lossless predictor, scan and restart options.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        check_lossless_marker(opts.color_marker, false)?;
        self.encode_lossless_rgb(frames, crate::gray::lossless_uid(opts), opts)
    }

    /// Store independent Y, Cb, Cr components with JPEG Lossless options.
    #[cfg(feature = "jpegli")]
    pub fn set_jpeg_lossless_ybr_frames(
        &mut self,
        frames: &[crate::YbrImage],
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        check_lossless_marker(opts.color_marker, true)?;
        self.encode_lossless_rgb(frames, crate::gray::lossless_uid(opts), opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    #[cfg(feature = "jpegli")]
    fn encode_lossless_rgb(
        &mut self,
        frames: &[RgbImage],
        uid: &str,
        opts: &jpegli::EncodeOptions,
    ) -> Result<(), DicosError> {
        let bits = u16::from(opts.precision);
        let (w, h) = validate_rgb(frames, bits)?;
        let pd = encode_frames(frames, |f, out| {
            for channel in 0..3 {
                crate::gray::check_lossless_transform(
                    opts,
                    channel,
                    f.data().iter().map(|p| p[channel]),
                )?;
            }
            jpegli::encode_rgb(f.data(), w, h, opts, out).map_err(backend("JPEG Lossless"))
        })?;
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    /// Store RGB triplets as separate R, G and B planes within each frame.
    /// Use u16 samples for 1–16 stored bits, u32 for 17–32 and u64 for 33–64.
    /// Accepts Explicit VR Little Endian, Encapsulated Uncompressed and
    /// both DEFLATE transfer syntaxes.
    pub fn set_planar_rgb_frames<T: Copy + Into<u64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        let (w, h) = validate_rgb(frames, bits)?;
        let pd = crate::native_frame::encode_cells(
            uid,
            usize::from(bits.div_ceil(8)),
            frames.iter().map(|frame| {
                (0..3).flat_map(move |channel| {
                    frame.data().iter().map(move |pixel| pixel[channel].into())
                })
            }),
        )?;
        self.install_rgb(w, h, bits, uid, pd);
        self.put_u16(tag::PLANAR_CONFIGURATION, Vr::US, 1);
        Ok(())
    }

    /// Store separate full-resolution Y, Cb and Cr planes without conversion.
    /// Accepts the precisions and syntaxes of [Self::set_planar_rgb_frames].
    pub fn set_planar_ybr_full_frames<T: Copy + Into<u64>>(
        &mut self,
        frames: &[crate::YbrImage<T>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_planar_rgb_frames(frames, bits, uid)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store full-range Y, Cb, Cr triplets without an RGB conversion.
    /// Supports the native and lossless syntaxes of [Self::set_rgb_frames] except JPEG XL.
    pub fn set_ybr_full_frames(
        &mut self,
        frames: &[crate::YbrImage],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        check_ybr_syntax(uid)?;
        self.set_rgb_frames(frames, bits, uid)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store 17–32 independent bits per full-range Y, Cb, Cr component.
    pub fn set_ybr_full32_frames(
        &mut self,
        frames: &[crate::YbrImage<u32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        check_ybr_syntax(uid)?;
        self.set_rgb32_frames_with_precision(frames, bits, uid)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store 33–64 bits per full-range Y, Cb, Cr component in native,
    /// encapsulated uncompressed or deflated storage.
    pub fn set_ybr_full64_frames(
        &mut self,
        frames: &[crate::YbrImage<u64>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_rgb64_frames_with_precision(frames, bits, uid)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Pack full-range Y, Cb, Cr triplets as native or encapsulated YBR_FULL_422, optionally deflated.
    /// Each horizontal pixel pair must already share both chroma samples.
    pub fn set_ybr_full_422_frames(
        &mut self,
        frames: &[crate::YbrImage],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_packed_ybr(frames, bits, uid)
    }

    /// Like [Self::set_ybr_full_422_frames] for 17–32 bits per sample.
    pub fn set_ybr_full_422_frames_u32(
        &mut self,
        frames: &[crate::YbrImage<u32>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_packed_ybr(frames, bits, uid)
    }

    /// Like [Self::set_ybr_full_422_frames] for 33–64 bits per sample.
    pub fn set_ybr_full_422_frames_u64(
        &mut self,
        frames: &[crate::YbrImage<u64>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        self.set_packed_ybr(frames, bits, uid)
    }

    fn set_packed_ybr<T: Copy + Eq + Into<u64>>(
        &mut self,
        frames: &[crate::YbrImage<T>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        let (w, h) = validate_rgb(frames, bits)?;
        validate_422(frames, w)?;
        let pd = crate::native_frame::encode_cells(
            uid,
            usize::from(bits.div_ceil(8)),
            frames.iter().map(|frame| {
                frame.data().chunks_exact(2).flat_map(|pair| {
                    let [y, cb, cr] = pair[0];
                    [y, pair[1][0], cb, cr].map(Into::into)
                })
            }),
        )?;
        self.install_rgb(w, h, bits, uid, pd);
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL_422");
        Ok(())
    }

    /// Encode 8-bit RGB as lossy JPEG Baseline with 4:2:2 chroma subsampling.
    /// Quality is 1 through 100. Even quality 100 is lossy.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        quality: u8,
    ) -> Result<(), DicosError> {
        self.set_jpeg_baseline_rgb_frames_with_color(
            frames,
            quality,
            crate::JpegBaselineColor::default(),
        )
    }

    /// Encode 8-bit RGB frames with an explicit JPEG Baseline color representation.
    /// Both representations are lossy at every quality setting (1 through 100).
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_rgb_frames_with_color(
        &mut self,
        frames: &[RgbImage],
        quality: u8,
        color: crate::JpegBaselineColor,
    ) -> Result<(), DicosError> {
        self.set_jpeg_baseline_rgb_frames_with_options(
            frames,
            color,
            &crate::JpegBaselineOptions::new(quality),
        )
    }

    /// Encode 8-bit RGB with a chosen color representation and entropy coding options.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_rgb_frames_with_options(
        &mut self,
        frames: &[RgbImage],
        color: crate::JpegBaselineColor,
        options: &crate::JpegBaselineOptions,
    ) -> Result<(), DicosError> {
        self.set_jpeg_baseline_rgb_frames_with_metadata(frames, color, options, &Default::default())
    }

    /// Encode RGB frames with application markers and comments in each image.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_rgb_frames_with_metadata(
        &mut self,
        frames: &[RgbImage],
        color: crate::JpegBaselineColor,
        options: &crate::JpegBaselineOptions,
        metadata: &crate::jpeg_markers::Metadata,
    ) -> Result<(), DicosError> {
        self.encode_baseline_color(
            frames,
            options,
            metadata,
            oxiarc_jpeg::InputColor::Rgb,
            color,
        )
    }

    /// Encode full-range 8-bit Y, Cb, Cr triplets directly as JPEG Baseline
    /// YBR_FULL_422. The encoder subsamples chroma horizontally. Quality is
    /// 1 through 100 and compression is lossy at every setting.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_ybr_frames(
        &mut self,
        frames: &[crate::YbrImage],
        quality: u8,
    ) -> Result<(), DicosError> {
        self.set_jpeg_baseline_ybr_frames_with_options(
            frames,
            &crate::JpegBaselineOptions::new(quality),
        )
    }

    /// Encode full-range 8-bit Y, Cb, Cr triplets directly as YBR_FULL_422.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_ybr_frames_with_options(
        &mut self,
        frames: &[crate::YbrImage],
        options: &crate::JpegBaselineOptions,
    ) -> Result<(), DicosError> {
        self.set_jpeg_baseline_ybr_frames_with_metadata(frames, options, &Default::default())
    }

    /// Encode YBR frames with application markers and comments in each image.
    #[cfg(feature = "color-jpeg")]
    pub fn set_jpeg_baseline_ybr_frames_with_metadata(
        &mut self,
        frames: &[crate::YbrImage],
        options: &crate::JpegBaselineOptions,
        metadata: &crate::jpeg_markers::Metadata,
    ) -> Result<(), DicosError> {
        self.encode_baseline_color(
            frames,
            options,
            metadata,
            oxiarc_jpeg::InputColor::Ycbcr,
            crate::JpegBaselineColor::YbrFull422,
        )
    }

    #[cfg(feature = "color-jpeg")]
    fn encode_baseline_color(
        &mut self,
        frames: &[RgbImage],
        options: &crate::JpegBaselineOptions,
        metadata: &crate::jpeg_markers::Metadata,
        input: oxiarc_jpeg::InputColor,
        color: crate::JpegBaselineColor,
    ) -> Result<(), DicosError> {
        let (w, h) = validate_rgb(frames, 8)?;
        let pd = encode_frames(frames, |f, out| {
            color.encode(f, input, options, Some(metadata), out)
        })?;
        self.record_lossy("ISO_10918_1", 3 * frames[0].num_pixels(), 8, &pd)?;
        self.install_rgb(w, h, 8, transfer::JPEG_BASELINE, pd);
        if color == crate::JpegBaselineColor::YbrFull422 {
            self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL_422");
        }
        Ok(())
    }

    /// Encode lossless RGB with an explicit JPEG-LS scan layout.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        bits: u16,
        mode: jpegls::InterleaveMode,
    ) -> Result<(), DicosError> {
        let mut opts = jpegls::EncodeOptions::default();
        opts.precision =
            Some(u8::try_from(bits).map_err(|_| invalid("invalid JPEG-LS precision"))?);
        opts.interleave_mode = mode;
        self.set_jpegls_rgb_frames_with_options(frames, &opts)
    }

    /// Decode one JPEG-LS frame at its native component resolutions.
    /// Samples are unsigned codes, including two's-complement words for
    /// signed images. Mapping table entries remain opaque byte strings.
    /// This does not apply a DICOM palette or convert YBR to RGB.
    #[cfg(feature = "jpegls-decode")]
    pub fn jpegls_frame(&self, index: usize) -> Result<crate::JpegLsFrame, DicosError> {
        self.jpegls_frame_with_tables(index, &[])
    }

    /// Decode an abbreviated JPEG-LS frame with tables supplied by the caller.
    /// Embedded definitions override matching external IDs. Supply tables
    /// from the same source as the frame. An incorrect table can silently
    /// change the meaning of the decoded indices.
    ///
    /// This recovery path leaves the dataset unchanged. Checked DICOS writes
    /// still require all selected tables to be embedded in each frame.
    #[cfg(feature = "jpegls-decode")]
    pub fn jpegls_frame_with_tables(
        &self,
        index: usize,
        tables: &[crate::JpegLsMappingTable],
    ) -> Result<crate::JpegLsFrame, DicosError> {
        let syntax = self.transfer_syntax();
        if !syntax.is_jpeg_ls() || index >= self.number_of_frames() as usize {
            return Err(invalid("expected a JPEG-LS frame in range"));
        }
        let data = self
            .pixel_data()
            .and_then(|p| p.encapsulated_frame(index))
            .ok_or_else(|| invalid("missing JPEG-LS frame"))?;
        let (Some(w), Some(h), Some(channels @ (1 | 3)), Some(bits @ 2..=16)) = (
            self.columns(),
            self.rows(),
            self.get_u16(tag::SAMPLES_PER_PIXEL),
            self.get_u16(tag::BITS_STORED),
        ) else {
            return Err(invalid("invalid JPEG-LS frame metadata"));
        };
        let samples = (usize::from(w) * usize::from(h))
            .checked_mul(usize::from(channels))
            .filter(|n| (1..=1 << 28).contains(n))
            .ok_or_else(|| invalid("invalid JPEG-LS frame size"))?;
        let frame = jpegls::decode_mapped_image_with_options(
            data,
            &jpegls::DecodeImageOptions {
                max_decoded_bytes: samples * 2,
            },
            tables,
        )
        .map_err(backend("JPEG-LS"))?;
        let image = frame.image();
        if (
            image.width,
            image.height,
            image.planes.len(),
            image.bits_per_sample,
        ) != (
            u32::from(w),
            u32::from(h),
            usize::from(channels),
            bits as u8,
        ) || (syntax.uid() == transfer::JPEG_LS_LOSSLESS
            && (image.near != 0 || image.scans.iter().any(|scan| scan.point_transform != 0)))
        {
            return Err(invalid("JPEG-LS frame disagrees with dataset metadata"));
        }
        Ok(frame)
    }

    /// Encode native JPEG-LS planes without expanding or resampling them.
    /// Each frame contains consecutive R, G and B planes. Supply the reference
    /// dimensions and one (horizontal, vertical) sampling pair per component.
    /// Each plane size is rounded up after scaling by its factor divided by
    /// the largest factor on that axis. Use an explicit sample precision.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_rgb_planes(
        &mut self,
        frames: &[&[u16]],
        width: u16,
        height: u16,
        sampling: [(u8, u8); 3],
        opts: &crate::JpegLsEncodeOptions,
    ) -> Result<(), DicosError> {
        let bits = jpegls_rgb_precision(opts)?;
        let pixels = usize::from(width) * usize::from(height);
        if !(1..=MAX_RGB_PIXELS).contains(&pixels)
            || frames.is_empty()
            || frames.len() > i32::MAX as usize
        {
            return Err(invalid("invalid JPEG-LS frame size or count"));
        }
        let (w, h) = (u32::from(width), u32::from(height));
        let pd = encode_frames(frames, |planes, out| {
            jpegls::encode_sampled_image(planes, w, h, &sampling, opts, out)
                .map_err(backend("JPEG-LS"))
        })?;
        let uid = self.jpegls_syntax(opts, frames[0].len(), bits, &pd)?;
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    /// Encode RGB with a common precision and JPEG-LS settings across all frames.
    /// Set an explicit precision to keep Bits Stored stable across frames.
    /// Nonzero NEAR or a point transform in any scan selects the near-lossless transfer syntax.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_rgb_frames_with_options(
        &mut self,
        frames: &[RgbImage],
        opts: &jpegls::EncodeOptions,
    ) -> Result<(), DicosError> {
        let bits = jpegls_rgb_precision(opts)?;
        let (w, h) = validate_rgb(frames, bits)?;
        let pd = encode_frames(frames, |f, out| {
            let planes: Vec<_> = (0..3)
                .flat_map(|c| f.data().iter().map(move |p| p[c]))
                .collect();
            jpegls::encode_image(&planes, w, h, 3, opts, out).map_err(backend("JPEG-LS"))
        })?;
        let uid = self.jpegls_syntax(opts, 3 * frames[0].num_pixels(), bits, &pd)?;
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    #[cfg(feature = "jpegls")]
    pub(crate) fn jpegls_syntax(
        &mut self,
        opts: &jpegls::EncodeOptions,
        samples: usize,
        bits: u16,
        pd: &PixelData,
    ) -> Result<&'static str, DicosError> {
        if opts.is_lossless() {
            Ok(transfer::JPEG_LS_LOSSLESS)
        } else {
            self.record_lossy("ISO_14495_1", samples, bits, pd)?;
            Ok(transfer::JPEG_LS_NEAR_LOSSLESS)
        }
    }

    /// Encode grayscale frames with the selected JPEG 2000 transform.
    /// For signed images pass sign-extended i16 samples cast to u16.
    /// Preserves MONOCHROME1 and otherwise uses MONOCHROME2.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_frames(
        &mut self,
        frames: &[crate::GrayImage<u16>],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        self.encode_jpeg2k_gray(frames, opts, jpeg2k::encode)
    }

    /// Store 17–32 bit grayscale samples. With signed coding, pass
    /// sign-extended i32 samples cast to u32.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_gray32_frames(
        &mut self,
        frames: &[crate::GrayImage<u32>],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        if !(17..=32).contains(&opts.precision) {
            return Err(invalid("expected 17–32 bit JPEG 2000 samples"));
        }
        self.encode_jpeg2k_gray(frames, opts, jpeg2k::encode_gray32)
    }

    /// Store 33–38 bit grayscale samples in a 40-bit DICOM allocation.
    /// Signed samples are sign-extended i64 values cast to u64.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_gray64_frames(
        &mut self,
        frames: &[crate::GrayImage<u64>],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        if !(33..=38).contains(&opts.precision) {
            return Err(invalid("expected 33–38 bit JPEG 2000 samples"));
        }
        self.encode_jpeg2k_gray(frames, opts, jpeg2k::encode_gray64)
    }

    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    fn encode_jpeg2k_gray<T: Copy>(
        &mut self,
        frames: &[crate::GrayImage<T>],
        opts: &jpeg2k::Jpeg2kOptions,
        encode: impl Fn(
            &[T],
            u32,
            u32,
            &jpeg2k::Jpeg2kOptions,
            &mut dyn std::io::Write,
        ) -> Result<(), jpeg2k::error::CodecError>,
    ) -> Result<(), DicosError> {
        let first = frames
            .first()
            .ok_or_else(|| invalid("missing grayscale frames"))?;
        let (w, h) = (first.width(), first.height());
        if !(1..=65535).contains(&w)
            || !(1..=65535).contains(&h)
            || frames.len() > u32::MAX as usize
            || frames.iter().any(|f| (f.width(), f.height()) != (w, h))
        {
            return Err(invalid("inconsistent JPEG 2000 frame dimensions or count"));
        }
        validate_jpeg2k_options(opts)?;
        let pd = encode_frames(frames, |f, out| {
            encode(f.data(), w, h, opts, out).map_err(backend("JPEG 2000"))
        })?;
        let uid = self.jpeg2k_syntax(opts, w, h, 1, &pd)?;
        self.install_gray(w, h, opts.precision.into(), opts.signed, uid, pd);
        Ok(())
    }

    // Called only after every frame encoded successfully. Preserve any
    // existing lossy history when recompressing losslessly.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    fn jpeg2k_syntax(
        &mut self,
        opts: &jpeg2k::Jpeg2kOptions,
        w: u32,
        h: u32,
        channels: usize,
        pd: &PixelData,
    ) -> Result<&'static str, DicosError> {
        let samples = w as usize * h as usize * channels;
        if opts.high_throughput {
            if opts.quantization.is_lossy() {
                self.record_lossy("ISO_15444_15", samples, opts.precision.into(), pd)?;
                return Ok(transfer::HTJ2K);
            }
            // RPCL without progression changes emits a complete tile-length table.
            let progressive = opts.progression == jpeg2k::ProgressionOrder::Rpcl
                && opts.progression_changes.is_empty()
                && opts.tile_progression_changes.is_empty()
                && opts.component_coding[..channels].iter().all(|style| {
                    let depth = style
                        .as_ref()
                        .map_or(opts.num_decomp_levels, |v| v.num_decomp_levels);
                    u64::from(w.min(h)) <= 64u64 << depth
                });
            return Ok(if progressive {
                transfer::HTJ2K_LOSSLESS_RPCL
            } else {
                transfer::HTJ2K_LOSSLESS
            });
        }
        if opts.quantization.is_lossy() {
            self.record_lossy("ISO_15444_1", samples, opts.precision.into(), pd)?;
            Ok(transfer::JPEG_2000)
        } else {
            Ok(transfer::JPEG_2000_LOSSLESS)
        }
    }

    /// Encode lossless RGB with JPEG 2000 tiles. Zero spans the corresponding dimension.
    #[cfg(feature = "jpeg2k")]
    pub fn set_jpeg2k_rgb_frames(
        &mut self,
        frames: &[RgbImage],
        bits: u16,
        tile_width: u32,
        tile_height: u32,
    ) -> Result<(), DicosError> {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.precision = u8::try_from(bits).map_err(|_| invalid("invalid JPEG 2000 precision"))?;
        opts.tile_width = tile_width;
        opts.tile_height = tile_height;
        self.set_jpeg2k_rgb_frames_with_options(frames, &opts)
    }

    /// Store JPEG 2000 RGB with explicit quantization, grid and packet layout.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_rgb_frames_with_options(
        &mut self,
        frames: &[RgbImage],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        let bits = u16::from(opts.precision);
        let (w, h) = validate_rgb(frames, bits)?;
        validate_jpeg2k_options(opts)?;
        let pd = encode_frames(frames, |f, out| {
            jpeg2k::encode_rgb(f.data(), w, h, opts, out).map_err(backend("JPEG 2000"))
        })?;
        self.install_jpeg2k_rgb(w, h, opts, pd)
    }

    /// Store 17–32 bit RGB with optional RCT or ICT and explicit coding options.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_rgb32_frames(
        &mut self,
        frames: &[RgbImage32],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        let (w, h) = Self::validate_wide_rgb(frames)?;
        if !(17..=32).contains(&opts.precision) {
            return Err(invalid("expected 17–32 bit JPEG 2000 samples"));
        }
        validate_jpeg2k_options(opts)?;
        let pd = encode_frames(frames, |f, out| {
            jpeg2k::encode_rgb32(f.data(), w, h, opts, out).map_err(backend("JPEG 2000"))
        })?;
        self.install_jpeg2k_rgb(w, h, opts, pd)
    }

    /// Store 33–38 bit RGB samples in a 40-bit DICOM allocation.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_rgb64_frames(
        &mut self,
        frames: &[crate::RgbImage64],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        let (w, h) = Self::validate_wide_rgb(frames)?;
        if !(33..=38).contains(&opts.precision) {
            return Err(invalid("expected 33–38 bit JPEG 2000 samples"));
        }
        validate_jpeg2k_options(opts)?;
        let pd = encode_frames(frames, |f, out| {
            jpeg2k::encode_rgb64(f.data(), w, h, opts, out).map_err(backend("JPEG 2000"))
        })?;
        self.install_jpeg2k_rgb(w, h, opts, pd)
    }

    /// Store YBR_FULL components with explicit JPEG-LS scan settings.
    #[cfg(feature = "jpegls")]
    pub fn set_jpegls_ybr_frames(
        &mut self,
        frames: &[crate::YbrImage],
        opts: &jpegls::EncodeOptions,
    ) -> Result<(), DicosError> {
        if opts.color_transform != jpegls::ColorTransform::None {
            return Err(invalid("YBR_FULL requires independent JPEG-LS components"));
        }
        self.set_jpegls_rgb_frames_with_options(frames, opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store YBR_FULL components with explicit JPEG 2000 coding options.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_ybr_frames(
        &mut self,
        frames: &[crate::YbrImage],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        independent_components(opts)?;
        self.set_jpeg2k_rgb_frames_with_options(frames, opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store 17–32 bit YBR_FULL components without a JPEG 2000 color transform.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_ybr32_frames(
        &mut self,
        frames: &[crate::YbrImage<u32>],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        independent_components(opts)?;
        self.set_jpeg2k_rgb32_frames(frames, opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    /// Store 33–38 bit YBR_FULL components without a JPEG 2000 color transform.
    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    pub fn set_jpeg2k_ybr64_frames(
        &mut self,
        frames: &[crate::YbrImage<u64>],
        opts: &jpeg2k::Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        independent_components(opts)?;
        self.set_jpeg2k_rgb64_frames(frames, opts)?;
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "YBR_FULL");
        Ok(())
    }

    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    fn install_jpeg2k_rgb(
        &mut self,
        w: u32,
        h: u32,
        opts: &jpeg2k::Jpeg2kOptions,
        pd: PixelData,
    ) -> Result<(), DicosError> {
        let uid = self.jpeg2k_syntax(opts, w, h, 3, &pd)?;
        self.install_rgb(w, h, opts.precision.into(), uid, pd);
        if opts.multi_component_transform {
            let photo = if opts.quantization.is_lossy() {
                "YBR_ICT"
            } else {
                "YBR_RCT"
            };
            self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, photo);
        }
        Ok(())
    }

    pub(crate) fn validate_wide_rgb<T: Copy>(
        frames: &[crate::img::Image<[T; 3]>],
    ) -> Result<(u32, u32), DicosError> {
        let first = frames
            .first()
            .ok_or_else(|| invalid("missing RGB frames"))?;
        let (w, h) = (first.width(), first.height());
        if !(1..=65535).contains(&w)
            || !(1..=65535).contains(&h)
            || first.num_pixels() > MAX_RGB_PIXELS * 2 / std::mem::size_of::<T>()
            || frames.len() > u32::MAX as usize
            || frames.iter().any(|f| (f.width(), f.height()) != (w, h))
        {
            return Err(invalid("invalid wide RGB dimensions or frame count"));
        }
        Ok((w, h))
    }

    /// Encode 8–24 bit JPEG XL Modular RGB frames. Each component has
    /// absolute error at most `max_error` in stored units, in `1..2^(bits-1)`.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_jpeg_xl_lossy_rgb_frames<T: Copy + Into<i64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        bits: u16,
        max_error: u32,
    ) -> Result<(), DicosError> {
        let format = crate::jxl::Modular::bounded(bits, false, max_error)?;
        if bits < 8 || usize::from(bits) > std::mem::size_of::<T>() * 8 {
            return Err(invalid("expected 8–24 bit JPEG XL RGB components"));
        }
        let (w, h) = Self::validate_wide_rgb(frames)?;
        if frames
            .iter()
            .flat_map(|f| f.data().iter().flatten())
            .any(|&v| !(0..1i64 << bits).contains(&v.into()))
        {
            return Err(invalid("JPEG XL RGB component exceeds stored precision"));
        }
        let pd = encode_frames(frames, |f, out| {
            Ok(format.encode(w, h, 3, |i| f.data()[i / 3][i % 3].into() as u32, out)?)
        })?;
        self.record_lossy("ISO_18181_1", 3 * frames[0].num_pixels(), bits, &pd)?;
        self.install_rgb(w, h, bits, transfer::JPEG_XL, pd);
        Ok(())
    }

    /// Encode 17–24 bit RGB frames as JPEG XL Lossless.
    #[cfg(feature = "jpeg-xl")]
    pub fn set_jpeg_xl_rgb32_frames(
        &mut self,
        frames: &[RgbImage32],
        bits: u16,
    ) -> Result<(), DicosError> {
        self.set_rgb24_frames(frames, bits, transfer::JPEG_XL_LOSSLESS)
    }

    /// Store RGB with 17–24 bits per channel in a 24-bit allocation.
    pub fn set_rgb24_frames(
        &mut self,
        frames: &[RgbImage32],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        if !(17..=24).contains(&bits) {
            return Err(invalid("expected 17–24 bit RGB samples"));
        }
        self.set_rgb32_frames_with_precision(frames, bits, uid)
    }

    /// Set native, encapsulated uncompressed, deflated, RLE or lossless JPEG 2000 frames at full 32-bit precision.
    pub fn set_rgb32_frames(&mut self, frames: &[RgbImage32], uid: &str) -> Result<(), DicosError> {
        self.set_rgb32_frames_with_precision(frames, 32, uid)
    }

    /// Store 17–32 bit RGB components with a byte-aligned allocation.
    pub fn set_rgb32_frames_with_precision(
        &mut self,
        frames: &[RgbImage32],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        let (w, h) = validate_rgb(frames, bits)?;
        #[cfg(feature = "jpeg2k")]
        if matches!(
            uid,
            transfer::JPEG_2000_MC_LOSSLESS | transfer::JPEG_2000_MC
        ) {
            return self.set_component_frames(
                (w, h),
                bits,
                false,
                uid,
                (frames.len(), 3),
                |i, c| frames[i].data().iter().map(|p| i64::from(p[c])).collect(),
            );
        }
        let pd = match uid {
            #[cfg(feature = "jpeg-xl")]
            transfer::JPEG_XL_LOSSLESS if bits <= 24 => encode_frames(frames, |f, out| {
                Ok(crate::jxl::Modular::lossless(bits).encode(
                    w,
                    h,
                    3,
                    |i| f.data()[i / 3][i % 3],
                    out,
                )?)
            })?,
            #[cfg(feature = "jpeg2k")]
            transfer::JPEG_2000_LOSSLESS => {
                let mut options = jpeg2k::Jpeg2kOptions::default();
                options.precision = bits as u8;
                return self.set_jpeg2k_rgb32_frames(frames, &options);
            }
            #[cfg(feature = "htj2k")]
            transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL | transfer::HTJ2K => {
                let format = crate::ht::Format {
                    quality: None,
                    uid,
                    bits,
                    signed: false,
                    channels: 3,
                    color_transform: false,
                };
                encode_frames(frames, |f, out| {
                    Ok(format.encode(w, h, |i, c| f.data()[i][c] as i32, out)?)
                })?
            }
            _ if bits <= 24 => crate::native_frame::encode_cells(
                uid,
                3,
                frames
                    .iter()
                    .map(|frame| frame.data().iter().flatten().copied().map(u64::from)),
            )?,
            transfer::EXPLICIT_VR_LITTLE_ENDIAN
            | transfer::IMPLICIT_VR_LITTLE_ENDIAN
            | transfer::EXPLICIT_VR_BIG_ENDIAN
            | transfer::DEFLATED_EXPLICIT_VR => PixelData::native(
                frames
                    .iter()
                    .map(|f| {
                        f.data()
                            .iter()
                            .flatten()
                            .flat_map(|&v| [v as u16, (v >> 16) as u16])
                            .collect()
                    })
                    .collect(),
            ),
            transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED => {
                encode_frames(frames, |f, out| {
                    #[cfg(target_endian = "little")]
                    crate::native_frame::encode_bytes(uid, bytemuck::cast_slice(f.data()), out)?;
                    #[cfg(target_endian = "big")]
                    crate::native_frame::encode_bytes(
                        uid,
                        &f.data()
                            .iter()
                            .flatten()
                            .flat_map(|v| v.to_le_bytes())
                            .collect::<Vec<_>>(),
                        out,
                    )?;
                    Ok(())
                })?
            }
            #[cfg(feature = "rle")]
            transfer::RLE_LOSSLESS => encode_frames(frames, |f, out| {
                jpegrle::encode_rgb32(f.data(), w, h, out).map_err(backend("RLE"))
            })?,
            _ => return Err(DicosError::UnsupportedTransferSyntax(uid.into())),
        };
        self.install_rgb(w, h, bits, uid, pd);
        Ok(())
    }

    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub(crate) fn jpeg2k_image<T>(
        &self,
        data: &[u8],
        n: usize,
        channels: usize,
        reduce: u8,
        decode: impl FnOnce(
            &[u8],
            jpeg2k::DecodeOptions,
        ) -> Result<jpeg2k::PlanarImage<T>, jpeg2k::error::CodecError>,
    ) -> Result<jpeg2k::PlanarImage<T>, DicosError> {
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.reduce = reduce;
        opts.legacy = jpeg2k::LegacyPolicy::StandardOnly;
        opts.max_samples = Some(n * channels);
        opts.expected_layout = Some((
            u32::from(self.columns().unwrap_or_default()),
            u32::from(self.rows().unwrap_or_default()),
            channels,
        ));
        opts.require_independent_components =
            self.get_string(tag::PHOTOMETRIC_INTERPRETATION) == Some("YBR_FULL");
        opts.allow_subsampled_chroma = opts.require_independent_components && channels == 3;
        let ts = self.transfer_syntax();
        if !ts.is_jpip() && !crate::codec_registry::jpeg2k_decodable(data, ts.uid()) {
            return Err(invalid("JPEG 2000 profile disagrees with transfer syntax"));
        }
        opts.high_throughput = ts.is_htj2k()
            || matches!(
                ts.uid(),
                transfer::JPIP_HTJ2K_REFERENCED | transfer::JPIP_HTJ2K_REFERENCED_DEFLATE
            );
        opts.require_reversible = matches!(
            ts.uid(),
            transfer::JPEG_2000_LOSSLESS
                | transfer::JPEG_2000_MC_LOSSLESS
                | transfer::HTJ2K_LOSSLESS
                | transfer::HTJ2K_LOSSLESS_RPCL
        );
        if opts.high_throughput {
            opts.require_rpcl = ts.uid() == transfer::HTJ2K_LOSSLESS_RPCL;
            opts.require_color_transform = match self.get_string(tag::PHOTOMETRIC_INTERPRETATION) {
                Some("YBR_RCT") => Some(true),
                Some("YBR_ICT") => Some(false),
                _ => None,
            };
            opts.require_independent_components = opts.require_color_transform.is_none();
        }
        let image = decode(crate::codec_registry::jpeg2k_payload(data), opts)
            .map_err(backend("JPEG 2000"))?;
        let first = image
            .components
            .first()
            .ok_or_else(|| invalid("missing JPEG 2000 components"))?;
        let signed = self.pixel_representation() == Some(1);
        let allocated = self.bits_allocated().unwrap_or(0);
        let precision = u16::from(first.precision);
        // A few older files store signed words in an unsigned SIZ component.
        // Decode SIZ as written, then extend the sign from the coded precision.
        // Wide accessors retain their strict agreement with the declared layout.
        let sampled = opts.allow_subsampled_chroma
            && matches!(image.components.as_slice(), [y, cb, cr]
                if y.sampling == (1, 1) && cb.sampling == cr.sampling && cb.sampling != (1, 1));
        // Toshiba's reverse mismatch is unambiguous for a full 16-bit
        // monochrome word: no sign extension or masking can change its bits.
        let full_word = channels == 1
            && precision == 16
            && allocated == 16
            && self.get_u16(tag::BITS_STORED) == Some(16)
            && self.get_u16(tag::HIGH_BIT) == Some(15)
            && matches!(ts.uid(), transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000)
            && matches!(
                self.get_string(tag::PHOTOMETRIC_INTERPRETATION),
                Some("MONOCHROME1" | "MONOCHROME2")
            );
        let allocated = if allocated == u16::MAX && self.unknown_j2k_word_size() {
            if channels != 1 || precision != 16 || first.signed {
                return Err(invalid("expected unsigned 16-bit JPEG 2000 component"));
            }
            16
        } else {
            allocated
        };
        if precision > allocated
            || (first.signed && !signed && !full_word)
            || (allocated > 16
                && (first.signed != signed
                    || self.get_u16(tag::BITS_STORED) != Some(precision)
                    || self.get_u16(tag::HIGH_BIT) != Some(precision - 1)))
            || image.components.iter().any(|c| {
                c.precision != first.precision
                    || c.signed != first.signed
                    || (!sampled && c.sampling != first.sampling)
            })
        {
            return Err(invalid("JPEG 2000 header disagrees with image layout"));
        }
        Ok(image)
    }

    /// Read RGB with 40–64 bits allocated per channel.
    pub fn rgb64_frame(&self, index: usize) -> Result<crate::RgbImage64, DicosError> {
        self.rgb64_frame_reduced(index, 0)
    }
    /// Like [Self::rgb64_frame] with optional JPEG 2000 resolution reduction.
    pub fn rgb64_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<crate::RgbImage64, DicosError> {
        self.color64_frame(index, reduce, Output::Rgb)
    }

    /// Decode wide YBR_FULL or packed YBR_FULL_422 samples without RGB conversion.
    pub fn ybr64_frame(&self, index: usize) -> Result<crate::YbrImage<u64>, DicosError> {
        self.ybr64_frame_reduced(index, 0)
    }

    /// Like [Self::ybr64_frame] with optional JPEG 2000 resolution reduction.
    pub fn ybr64_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<crate::YbrImage<u64>, DicosError> {
        self.color64_frame(index, reduce, Output::Ybr)
    }

    fn color64_frame(
        &self,
        index: usize,
        reduce: u8,
        output: Output,
    ) -> Result<crate::RgbImage64, DicosError> {
        self.check_reduction(reduce)?;
        let convert = output.convert_ybr(self.get_string(tag::PHOTOMETRIC_INTERPRETATION))?;
        let mut image = self.stored_color64_frame(index, reduce)?;
        if convert {
            let bits = self
                .get_u16(tag::BITS_STORED)
                .ok_or_else(|| invalid("missing YBR precision"))?;
            for pixel in image.data_mut() {
                *pixel = ybr(*pixel, bits);
            }
        }
        Ok(image)
    }

    fn stored_color64_frame(
        &self,
        index: usize,
        _reduce: u8,
    ) -> Result<crate::RgbImage64, DicosError> {
        #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
        if self.transfer_syntax().is_jpeg_2000() || self.transfer_syntax().is_htj2k() {
            let image = self.jpeg2k_40_frame(index, 3, _reduce)?;
            let first = &image.components[0];
            return crate::RgbImage64::from_data(
                first.width,
                first.height,
                jpeg2k_triplets(&image),
            )
            .ok_or_else(|| invalid("wrong RGB dimensions"));
        }
        self.native_wide_frame(index)
    }

    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub(crate) fn jpeg2k_40_frame(
        &self,
        index: usize,
        channels: usize,
        reduce: u8,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        let n = usize::from(self.columns().unwrap_or(0)) * usize::from(self.rows().unwrap_or(0));
        let pd = self
            .pixel_data()
            .ok_or_else(|| invalid("missing pixel data"))?;
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        let valid_layout = match channels {
            1 => {
                matches!(photo, Some("MONOCHROME1" | "MONOCHROME2"))
                    && matches!(self.pixel_representation(), Some(0 | 1))
            }
            3 => {
                matches!(photo, Some("RGB" | "YBR_FULL" | "YBR_RCT" | "YBR_ICT"))
                    && self.pixel_representation() == Some(0)
                    && self.get_u16(tag::PLANAR_CONFIGURATION) == Some(0)
            }
            _ => false,
        };
        #[cfg(feature = "jpeg2k-decode")]
        if self.transfer_syntax().is_jpeg_2000_mc() && self.bits_allocated() == Some(40) {
            return self.jpeg2k_collection_frame(index, channels, reduce, jpeg2k::decode_planar64);
        }
        if !valid_layout
            || !(cfg!(feature = "jpeg2k-decode") && self.transfer_syntax().is_jpeg_2000()
                || cfg!(feature = "htj2k-decode") && self.transfer_syntax().is_htj2k())
            || (channels == 1
                && self.transfer_syntax().is_htj2k()
                && self.contains(tag::PLANAR_CONFIGURATION))
            || n == 0
            || n > (1 << 26) / channels
            || self.bits_allocated() != Some(40)
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(channels as u16)
            || pd.num_frames() != self.number_of_frames() as usize
        {
            return Err(invalid("invalid 40-bit JPEG 2000 image layout"));
        }
        let frame = pd
            .encapsulated_frame(index)
            .ok_or_else(|| invalid("missing JPEG 2000 frame"))?;
        self.jpeg2k_image(frame, n, channels, reduce, jpeg2k::decode_planar64)
    }

    /// Read a native, encapsulated uncompressed, deflated, RLE or JPEG 2000 frame into unsigned RGB words.
    pub fn rgb32_frame(&self, index: usize) -> Result<RgbImage32, DicosError> {
        self.rgb32_frame_reduced(index, 0)
    }
    /// Like [`Self::rgb_frame_reduced`] for 24- and 32-bit allocations.
    pub fn rgb32_frame_reduced(&self, index: usize, reduce: u8) -> Result<RgbImage32, DicosError> {
        self.color32_frame(index, reduce, Output::Rgb)
    }

    /// Decode wide YBR_FULL or packed YBR_FULL_422 samples without RGB conversion.
    pub fn ybr32_frame(&self, index: usize) -> Result<crate::YbrImage<u32>, DicosError> {
        self.ybr32_frame_reduced(index, 0)
    }

    /// Like [Self::ybr32_frame] with optional JPEG 2000 resolution reduction.
    pub fn ybr32_frame_reduced(
        &self,
        index: usize,
        reduce: u8,
    ) -> Result<crate::YbrImage<u32>, DicosError> {
        self.color32_frame(index, reduce, Output::Ybr)
    }

    fn color32_frame(
        &self,
        index: usize,
        reduce: u8,
        output: Output,
    ) -> Result<crate::RgbImage32, DicosError> {
        self.check_reduction(reduce)?;
        let (w, h) = (
            u32::from(self.columns().unwrap_or(0)),
            u32::from(self.rows().unwrap_or(0)),
        );
        let n = w as usize * h as usize;
        let planar = self.get_u16(tag::PLANAR_CONFIGURATION);
        let pd = self
            .pixel_data()
            .ok_or_else(|| invalid("missing RGB data"))?;
        let ts = self.transfer_syntax();
        let allocated = self.bits_allocated().unwrap_or(0);
        let stored = self.get_u16(tag::BITS_STORED).unwrap_or(allocated);
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        let convert = output.convert_ybr(photo)?;
        let finish = |w, h, mut pixels: Vec<[u32; 3]>| {
            let shift = if !pd.is_compressed()
                || ts.is_rle()
                || matches!(
                    ts.uid(),
                    transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED
                ) {
                color_shift(self, allocated, stored)?
            } else {
                0
            };
            if stored < 32 {
                let mask = (1u32 << stored) - 1;
                for v in pixels.iter_mut().flatten() {
                    *v = (*v >> shift) & mask;
                }
            }
            if convert {
                for p in &mut pixels {
                    *p = ybr(p.map(u64::from), stored).map(|v| v as u32);
                }
            }
            RgbImage32::from_data(w, h, pixels).ok_or_else(|| invalid("wrong RGB dimensions"))
        };
        #[cfg(feature = "jpeg2k-decode")]
        if ts.is_jpeg_2000_mc() && matches!(allocated, 24 | 32) {
            let image = self.jpeg2k_collection_frame(index, 3, reduce, jpeg2k::decode_planar32)?;
            let first = &image.components[0];
            return finish(first.width, first.height, jpeg2k_triplets(&image));
        }
        let packed = photo == Some("YBR_FULL_422")
            && planar == Some(0)
            && w % 2 == 0
            && (!ts.is_encapsulated()
                || matches!(
                    ts.uid(),
                    transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED
                ));
        if n == 0
            || n > MAX_RGB_PIXELS / 2
            || !matches!(allocated, 24 | 32)
            || (allocated == 24 && ts.is_rle())
            || !(1..=allocated).contains(&stored)
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(3)
            || !(packed
                || photo == Some("RGB")
                || (photo == Some("YBR_FULL") && !ts.is_jpeg_xl())
                || (ts.is_jpeg_xl() && matches!(photo, Some("XYB" | "YBR_RCT")))
                || ((ts.is_jpeg_2000() || ts.is_htj2k())
                    && matches!(photo, Some("YBR_RCT" | "YBR_ICT"))))
            || self.pixel_representation().unwrap_or(0) != 0
            || !matches!(planar, Some(0 | 1))
            || pd.is_compressed() != ts.is_encapsulated()
            || pd.num_frames() != self.number_of_frames() as usize
            || index >= pd.num_frames()
        {
            return Err(invalid("invalid wide RGB layout or frame index"));
        }
        let word_count = if packed { 4 * n } else { 6 * n };
        let inflated = native_color_words(pd, index, ts.uid(), word_count, allocated)?;
        let pixels: Vec<[u32; 3]> = if let Some(words) =
            inflated.as_deref().or_else(|| pd.native_frame(index))
        {
            if words.len() != word_count {
                return Err(invalid("wrong wide RGB frame length"));
            }
            (0..n)
                .map(|i| {
                    std::array::from_fn(|c| {
                        let j = 2 * if packed {
                            crate::native_frame::packed_422_cell(i, c)
                        } else if planar == Some(1) {
                            c * n + i
                        } else {
                            3 * i + c
                        };
                        u32::from(words[j]) | (u32::from(words[j + 1]) << 16)
                    })
                })
                .collect()
        } else {
            match ts.uid() {
                #[cfg(feature = "jpeg-xl-decode")]
                _ if ts.is_jpeg_xl() => {
                    let data = pd
                        .encapsulated_frame(index)
                        .ok_or_else(|| invalid("missing JPEG XL frame"))?;
                    let samples = self.jxl_samples(data, 3, |v| v)?;
                    bytemuck::cast_slice(&samples).to_vec()
                }
                #[cfg(feature = "htj2k-decode")]
                _ if ts.is_htj2k() => {
                    let image = self.ht_pixels(
                        pd.encapsulated_frame(index)
                            .ok_or_else(|| invalid("missing HTJ2K frame"))?,
                        reduce,
                        |v| v as u32,
                    )?;
                    return finish(image.width(), image.height(), image.into_data());
                }
                #[cfg(feature = "jpeg2k-decode")]
                transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000 => {
                    let frame = pd
                        .encapsulated_frame(index)
                        .ok_or_else(|| invalid("missing JPEG 2000 frame"))?;
                    let image = self.jpeg2k_image(frame, n, 3, reduce, jpeg2k::decode_planar32)?;
                    let first = &image.components[0];
                    return finish(first.width, first.height, jpeg2k_triplets(&image));
                }
                #[cfg(feature = "rle-decode")]
                transfer::RLE_LOSSLESS => jpegrle::decode_rgb32(
                    pd.encapsulated_frame(index)
                        .ok_or_else(|| invalid("missing RLE frame"))?,
                    w,
                    h,
                )
                .map_err(backend("RLE"))?,
                _ => return Err(DicosError::UnsupportedTransferSyntax(ts.uid().into())),
            }
        };
        finish(w, h, pixels)
    }

    pub(crate) fn install_rgb(&mut self, w: u32, h: u32, bits: u16, uid: &str, pd: PixelData) {
        self.install_unsigned_frames(w, h, bits, uid, pd);
        self.put_u16(tag::SAMPLES_PER_PIXEL, Vr::US, 3);
        self.put_u16(
            tag::PLANAR_CONFIGURATION,
            Vr::US,
            u16::from(uid == transfer::RLE_LOSSLESS),
        );
        self.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
    }

    pub(crate) fn install_unsigned_frames(
        &mut self,
        w: u32,
        h: u32,
        bits: u16,
        uid: &str,
        pd: PixelData,
    ) {
        let vr = if bits <= 8 || pd.is_compressed() {
            Vr::OB
        } else {
            Vr::OW
        };
        for (key, value) in [
            (tag::ROWS, h as u16),
            (tag::COLUMNS, w as u16),
            (tag::BITS_ALLOCATED, bits.next_multiple_of(8)),
            (tag::BITS_STORED, bits),
            (tag::HIGH_BIT, bits - 1),
            (tag::PIXEL_REPRESENTATION, 0),
        ] {
            self.put_u16(key, Vr::US, value);
        }
        self.clear_pixel_storage();
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, pd.num_frames().to_string());
        self.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        self.insert(Element::new(tag::PIXEL_DATA, vr, Value::PixelData(pd)));
    }

    pub(crate) fn clear_pixel_storage(&mut self) {
        for key in [
            tag::PIXEL_DATA,
            tag::PIXEL_DATA_PROVIDER_URL,
            tag::FLOAT_PIXEL_DATA,
            tag::DOUBLE_FLOAT_PIXEL_DATA,
            tag::FLOAT_PIXEL_PADDING_VALUE,
            tag::FLOAT_PIXEL_PADDING_RANGE_LIMIT,
            tag::DOUBLE_FLOAT_PIXEL_PADDING_VALUE,
            tag::DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT,
        ] {
            self.remove(key);
        }
        if self.contains(tag::RED_PALETTE_COLOR_LUT_DESCRIPTOR)
            && matches!(
                self.get_string(tag::PIXEL_PRESENTATION),
                Some("COLOR" | "MIXED")
            )
        {
            self.remove(tag::PIXEL_PRESENTATION);
        }
        self.clear_palette();
        self.remove(tag::EXTENDED_OFFSET_TABLE);
        self.remove(tag::EXTENDED_OFFSET_TABLE_LENGTHS);
        self.remove(tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH);
    }
}

pub(crate) fn encode_frames<T>(
    frames: &[T],
    encode: impl Fn(&T, &mut Vec<u8>) -> Result<(), DicosError>,
) -> Result<PixelData, DicosError> {
    let mut compressed = Vec::with_capacity(frames.len());
    for frame in frames {
        let mut data = Vec::new();
        encode(frame, &mut data)?;
        compressed.push(data);
    }
    Ok(PixelData::encapsulated(compressed, vec![]))
}

// Both encapsulated native layouts preserve native byte order, subsampling and planar layout.
fn native_color_words(
    pd: &PixelData,
    index: usize,
    uid: &str,
    words: usize,
    bits: u16,
) -> Result<Option<Vec<u16>>, DicosError> {
    if !matches!(
        uid,
        transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED
    ) {
        return Ok(None);
    }
    let data = pd
        .encapsulated_frame(index)
        .ok_or_else(|| invalid("missing encapsulated color frame"))?;
    if bits == 1 {
        let bytes = crate::native_frame::decode(uid, data, words.div_ceil(8))?;
        return Ok(Some(crate::native_frame::unpack_bits(&bytes, words)));
    }
    if bits == 24 {
        let bytes = crate::native_frame::decode(uid, data, words / 2 * 3)?;
        return Ok(Some(crate::native_frame::unpack_cells(&bytes, 3)));
    }
    let bytes = crate::native_frame::decode(uid, data, if bits == 8 { words } else { 2 * words })?;
    Ok(Some(if bits == 8 {
        bytes.iter().copied().map(u16::from).collect()
    } else {
        crate::native_frame::unpack_words(&bytes)
    }))
}

/// Decode a single RGB or YBR frame. Native layout is retained in PixelData.
/// Encapsulated codecs return complete pixels independent of PlanarConfiguration.
pub fn decode_rgb_frame(ds: &Dataset, index: usize) -> Result<RgbImage, DicosError> {
    decode_reduced(ds, index, 0, Output::Rgb)
}

fn decode_reduced(
    ds: &Dataset,
    index: usize,
    reduce: u8,
    output: Output,
) -> Result<RgbImage, DicosError> {
    ds.check_reduction(reduce)?;
    let w = ds.columns().unwrap_or(0);
    let h = ds.rows().unwrap_or(0);
    let n = usize::from(w) * usize::from(h);
    let bits = ds.bits_allocated().unwrap_or(0);
    let stored = ds.get_u16(tag::BITS_STORED).unwrap_or(bits);
    let photo = ds.get_string(tag::PHOTOMETRIC_INTERPRETATION).unwrap_or("");
    let planar = ds.get_u16(tag::PLANAR_CONFIGURATION);
    let convert = output.convert_ybr(Some(photo))?;
    if photo == "PALETTE COLOR" {
        let indices = ds.palette_indices_reduced(index, reduce)?;
        let palette = ds.palette()?;
        let pixels = indices.data().iter().map(|&v| palette.lookup(v)).collect();
        return RgbImage::from_data(indices.width(), indices.height(), pixels)
            .ok_or_else(|| invalid("wrong palette frame size"));
    }
    let ts = ds.transfer_syntax();
    let binary = bits == 1
        && (!ts.is_encapsulated()
            || matches!(
                ts.uid(),
                transfer::DEFLATED_IMAGE_FRAME | transfer::ENCAPSULATED_UNCOMPRESSED
            ));
    if n == 0
        || n > MAX_RGB_PIXELS
        || !(binary || matches!(bits, 8 | 16))
        || !(1..=bits).contains(&stored)
        || ds.get_u16(tag::SAMPLES_PER_PIXEL) != Some(3)
        || ds.pixel_representation().unwrap_or(0) != 0
        || !matches!(planar, Some(0 | 1))
        || index >= ds.number_of_frames() as usize
    {
        return Err(invalid(
            "invalid RGB frame index, dimensions, sample format or planar configuration",
        ));
    }
    let pd = ds
        .pixel_data()
        .ok_or_else(|| invalid("missing color pixel data"))?;
    #[cfg(feature = "jpeg2k-decode")]
    if ts.is_jpeg_2000_mc() {
        let image = ds.jpeg2k_collection_frame(index, 3, reduce, jpeg2k::decode_planar)?;
        let first = &image.components[0];
        return finish_color(
            first.width,
            first.height,
            convert,
            stored,
            jpeg2k_triplets(&image),
        );
    }
    if pd.is_compressed() != ts.is_encapsulated()
        || pd.num_frames() != ds.number_of_frames() as usize
    {
        return Err(invalid(
            "pixel storage disagrees with transfer syntax or frame count",
        ));
    }
    let (width, height) = (u32::from(w), u32::from(h));
    let samples = if photo == "YBR_FULL_422" {
        2 * n
    } else {
        3 * n
    };
    let inflated = native_color_words(pd, index, ts.uid(), samples, bits)?;
    let native = inflated.as_deref().or_else(|| pd.native_frame(index));
    let mut pixels = if let Some(raw) = native {
        match photo {
            "RGB" | "YBR_FULL" if raw.len() == 3 * n => {
                if planar == Some(1) {
                    interleave(raw, n)
                } else {
                    bytemuck::cast_slice(raw).to_vec()
                }
            }
            "YBR_FULL_422" if planar == Some(0) && w % 2 == 0 && raw.len() == 2 * n => raw
                .chunks_exact(4)
                .flat_map(|v| [[v[0], v[2], v[3]], [v[1], v[2], v[3]]])
                .collect(),
            _ => {
                return Err(invalid(
                    "unsupported native color layout or incorrect frame length",
                ))
            }
        }
    } else {
        #[cfg(any(
            feature = "jpegli-decode",
            feature = "jpegls-decode",
            feature = "rle-decode",
            feature = "jpeg2k-decode",
            feature = "color-jpeg-decode",
            feature = "htj2k-decode",
            feature = "jpeg-xl-decode",
            feature = "jpeg-extended-decode"
        ))]
        let data = pd
            .encapsulated_frame(index)
            .ok_or_else(|| invalid("missing encapsulated color frame"))?;
        match ts.uid() {
            #[cfg(feature = "jpeg-xl-decode")]
            _ if ts.is_jpeg_xl() => {
                if output == Output::Ybr {
                    #[cfg(feature = "color-jpeg-decode")]
                    if ts.uid() == transfer::JPEG_XL_JPEG_RECOMPRESSION {
                        let jpeg = ds.reconstruct_jpeg_frame(index)?;
                        let raw = crate::baseline::decode_samples(&jpeg, w, h, 3, bits)?;
                        return finish_color(
                            width,
                            height,
                            false,
                            bits,
                            bytemuck::cast_slice(&raw).to_vec(),
                        );
                    }
                    return Err(invalid(
                        "YBR JPEG reconstruction requires JPEG XL recompression and color-jpeg-decode",
                    ));
                }
                // The decoder already converted XYB or JPEG YCbCr to RGB.
                let samples = ds.jxl_samples(data, 3, |v| v as u16)?;
                return RgbImage::from_data(width, height, bytemuck::cast_slice(&samples).to_vec())
                    .ok_or_else(|| invalid("wrong RGB dimensions"));
            }
            #[cfg(feature = "htj2k-decode")]
            _ if ts.is_htj2k() => {
                let image = ds.ht_pixels(data, reduce, |v| v as u16)?;
                return finish_color(
                    image.width(),
                    image.height(),
                    convert,
                    stored,
                    image.into_data(),
                );
            }
            #[cfg(feature = "rle-decode")]
            transfer::RLE_LOSSLESS if matches!(photo, "RGB" | "YBR_FULL") => {
                jpegrle::decode_rgb(data, width, height, bits).map_err(backend("RLE"))?
            }
            #[cfg(feature = "jpegls-decode")]
            transfer::JPEG_LS_LOSSLESS | transfer::JPEG_LS_NEAR_LOSSLESS
                if matches!(photo, "RGB" | "YBR_FULL") =>
            {
                let decode = if ts.uid() == transfer::JPEG_LS_LOSSLESS {
                    jpegls::decode_lossless_image_with_options
                } else {
                    jpegls::decode_image_with_options
                };
                let image = decode(
                    data,
                    &jpegls::DecodeImageOptions {
                        max_decoded_bytes: n * 6,
                    },
                )
                .map_err(backend("JPEG-LS"))?;
                if (image.width, image.height, image.components) != (width, height, 3)
                    || u16::from(image.bits_per_sample) > bits
                {
                    return Err(invalid("JPEG-LS header disagrees with RGB metadata"));
                }
                return finish_color(
                    width,
                    height,
                    convert,
                    image.bits_per_sample.into(),
                    interleave(&image.samples, n),
                );
            }
            #[cfg(feature = "jpeg2k-decode")]
            transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000
                if matches!(photo, "RGB" | "YBR_FULL" | "YBR_RCT" | "YBR_ICT") =>
            {
                let image = ds.jpeg2k_image(data, n, 3, reduce, jpeg2k::decode_planar)?;
                let first = &image.components[0];
                return finish_color(
                    first.width,
                    first.height,
                    convert,
                    first.precision.into(),
                    jpeg2k_triplets(&image),
                );
            }
            #[cfg(any(feature = "jpegli-decode", feature = "color-jpeg-decode"))]
            transfer::JPEG_LOSSLESS | transfer::JPEG_LOSSLESS_FIRST_ORDER
                if matches!(photo, "RGB" | "YBR_FULL" | "YBR_FULL_422") =>
            {
                let precision = crate::codec_registry::jpeg_precision(data)?;
                if precision > bits {
                    return Err(invalid("JPEG Lossless precision exceeds Bits Allocated"));
                }
                let decode = if ts.uid() == transfer::JPEG_LOSSLESS_FIRST_ORDER {
                    jpegli::decode_rgb_sv1
                } else {
                    jpegli::decode_rgb
                };
                let pixels = decode(data, width, height).map_err(backend("JPEG Lossless"))?;
                return finish_color(width, height, convert, precision, pixels);
            }
            #[cfg(feature = "jpeg-extended-decode")]
            uid if uid != transfer::JPEG_BASELINE
                && (ts.is_jpeg_dct()
                    || (ts.is_jpeg_lossless() && crate::jpeg_extended::process(uid).is_some()))
                && matches!(photo, "RGB" | "YBR_FULL" | "YBR_FULL_422") =>
            {
                let p = crate::jpeg_extended::process(uid)
                    .ok_or_else(|| DicosError::UnsupportedTransferSyntax(uid.into()))?;
                crate::jpeg_extended::decode_color(p, data, width, height, stored)?
            }
            #[cfg(feature = "color-jpeg-decode")]
            transfer::JPEG_BASELINE if matches!(photo, "RGB" | "YBR_FULL" | "YBR_FULL_422") => {
                let raw = crate::baseline::decode_samples(data, w, h, 3, bits)?;
                let pixels = bytemuck::cast_slice(&raw).to_vec();
                return finish_color(width, height, convert, bits, pixels);
            }
            _ => return Err(DicosError::UnsupportedTransferSyntax(ts.uid().into())),
        }
    };
    let shift = if native.is_some() || ts.is_rle() {
        color_shift(ds, bits, stored)?
    } else {
        0
    };
    if stored < 16 {
        let mask = (1u16 << stored) - 1;
        for sample in pixels.iter_mut().flatten() {
            *sample = (*sample >> shift) & mask;
        }
    }
    finish_color(width, height, convert, stored, pixels)
}

// Input has already passed jpeg2k_image's three-plane layout checks.
// Replicate chroma while interleaving to avoid two full-size scratch planes.
#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
fn jpeg2k_triplets<T: Copy + Default>(image: &jpeg2k::PlanarImage<T>) -> Vec<[T; 3]> {
    let planes = &image.components;
    let first = &planes[0];
    if first.sampling == planes[1].sampling {
        return (0..first.samples.len())
            .map(|i| std::array::from_fn(|c| planes[c].samples[i]))
            .collect();
    }
    let mut pixels = Vec::with_capacity(first.samples.len());
    for y in 0..first.height {
        for x in 0..first.width {
            let chroma = |c: usize| {
                planes[c]
                    .sample_at(image.origin, x, y)
                    .copied()
                    .unwrap_or_default()
            };
            pixels.push([
                first.samples[(y * first.width + x) as usize],
                chroma(1),
                chroma(2),
            ]);
        }
    }
    pixels
}

fn finish_color(
    width: u32,
    height: u32,
    convert: bool,
    stored: u16,
    mut pixels: Vec<[u16; 3]>,
) -> Result<RgbImage, DicosError> {
    if convert {
        for p in &mut pixels {
            *p = ybr(p.map(u64::from), stored).map(|v| v as u16);
        }
    }
    RgbImage::from_data(width, height, pixels).ok_or_else(|| invalid("wrong color frame size"))
}

fn interleave(raw: &[u16], n: usize) -> Vec<[u16; 3]> {
    (0..n)
        .map(|i| [raw[i], raw[n + i], raw[2 * n + i]])
        .collect()
}

pub(crate) fn ybr([y, cb, cr]: [u64; 3], bits: u16) -> [u64; 3] {
    // Keep every integer bit at wide native precisions, including near
    // the unsigned endpoint where f64 can round a neutral sample up.
    if bits > 38 {
        let center = 1i128 << (bits - 1);
        let u = i128::from(cb) - center;
        let v = i128::from(cr) - center;
        let l = i128::from(y) * 1_000_000;
        return [
            l + 1_402_000 * v,
            l - 344_136 * u - 714_136 * v,
            l + 1_772_000 * u,
        ]
        .map(|x| ((x + 500_000) / 1_000_000).clamp(0, 2 * center - 1) as u64);
    }
    let center = (1u64 << (bits - 1)) as f64;
    let (l, u, v) = (y as f64, cb as f64 - center, cr as f64 - center);
    [
        l + 1.402 * v,
        l - 0.344136 * u - 0.714136 * v,
        l + 1.772 * u,
    ]
    .map(|x| x.round().clamp(0., 2. * center - 1.) as u64)
}

#[cfg(feature = "jpegli")]
fn check_lossless_marker(marker: jpegli::ColorMarker, ybr: bool) -> Result<(), DicosError> {
    use jpegli::ColorMarker;
    match marker {
        ColorMarker::Auto | ColorMarker::None => Ok(()),
        ColorMarker::Jfif(_) if ybr => Ok(()),
        ColorMarker::Adobe(header) if header.transform == u8::from(ybr) => Ok(()),
        _ => Err(invalid(
            "JPEG Lossless color marker conflicts with photometric interpretation",
        )),
    }
}
