//! HTJ2K frame coding (PS3.5 §§8.2.14, 10.18 and A.4.4).
use crate::{tag, transfer, Codec, CodecError, Dataset, GrayImage};
#[cfg(feature = "htj2k")]
use htj2k::{codestream::Encoder, types::Point};
use std::io::Write;

const MEMORY_LIMIT: u64 = 512 << 20;

#[cfg(feature = "htj2k")]
fn backend(source: htj2k::Error) -> CodecError {
    CodecError::Backend {
        codec: "HTJ2K",
        source: Box::new(source),
    }
}

fn invalid() -> CodecError {
    CodecError::InvalidData("HTJ2K frame disagrees with image layout or transfer syntax".into())
}

fn area(width: u32, height: u32, channels: usize) -> Result<usize, CodecError> {
    let n = u64::from(width) * u64::from(height);
    if n == 0 || width > 65535 || height > 65535 || n > MEMORY_LIMIT / (4 * channels as u64) {
        return Err(invalid());
    }
    Ok(n as usize)
}

fn decode<T: Copy, const N: usize>(
    data: &[u8],
    width: u32,
    height: u32,
    uid: &str,
    ds: Option<&Dataset>,
    reduce: u8,
    word: impl Fn(i32) -> T,
) -> Result<crate::img::Image<[T; N]>, CodecError> {
    let n = area(width, height, N)?;
    let data = crate::codec_registry::jpeg2k_payload(data);
    if !crate::codec_registry::matches_jpeg2k_profile(data, uid) || !data.ends_with(&[0xff, 0xd9]) {
        return Err(invalid());
    }

    // Check SIZ before allocating the packet decoder's coefficient planes.
    // DICOM uses one precision and sign for all components, on the full grid.
    let components = data.get(42..42 + 3 * N).ok_or_else(invalid)?;
    let depth = components[0];
    let bits = u16::from(depth & 0x7f) + 1;
    let signed = depth & 0x80 != 0;
    if bits as usize > std::mem::size_of::<T>() * 8
        || components.chunks_exact(3).any(|c| c != [depth, 1, 1])
    {
        return Err(invalid());
    }
    let photo = ds.and_then(|d| d.get_string(tag::PHOTOMETRIC_INTERPRETATION));
    let indexed = photo == Some("PALETTE COLOR");
    let transform = match (N, photo) {
        (1, Some("PALETTE COLOR")) if uid == transfer::HTJ2K || signed => return Err(invalid()),
        (1, None | Some("MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR")) => None,
        (3, Some("RGB" | "YBR_FULL")) => None,
        (3, Some("YBR_RCT")) => Some(true),
        (3, Some("YBR_ICT")) => Some(false),
        _ => return Err(invalid()),
    };
    if let Some(ds) = ds {
        if ds.get_u16(tag::BITS_STORED) != Some(bits)
            || ds.get_u16(tag::HIGH_BIT) != Some(bits - 1)
            || ds.pixel_representation() != Some(u16::from(signed))
            || ds.bits_allocated() == Some(1)
            || (N == 3 && (signed || ds.get_u16(tag::PLANAR_CONFIGURATION) != Some(0)))
            || (N == 1 && ds.contains(tag::PLANAR_CONFIGURATION))
        {
            return Err(invalid());
        }
    }
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.high_throughput = true;
    opts.reduce = reduce;
    opts.expected_layout = Some((width, height, N));
    opts.max_samples = Some(n * N);
    opts.require_reversible = uid != transfer::HTJ2K;
    opts.require_rpcl = uid == transfer::HTJ2K_LOSSLESS_RPCL;
    opts.require_color_transform = transform;
    opts.require_independent_components = transform.is_none();
    if indexed {
        let image = jpeg2k::decode_indices(data, opts).map_err(|e| CodecError::Backend {
            codec: "HTJ2K",
            source: Box::new(e),
        })?;
        let plane = &image.components[0];
        let pixels = plane
            .samples
            .iter()
            .map(|&v| [word(i32::from(v)); N])
            .collect();
        return crate::img::Image::from_data(image.width, image.height, pixels).ok_or_else(invalid);
    }
    let image = jpeg2k::decode_planar32(data, opts).map_err(|e| CodecError::Backend {
        codec: "HTJ2K",
        source: Box::new(e),
    })?;
    let n = area(image.width, image.height, N)?;
    for plane in &image.components {
        if plane.samples.len() != n {
            return Err(invalid());
        }
    }
    let pixels = (0..n)
        .map(|i| std::array::from_fn(|c| word(image.components[c].samples[i] as i32)))
        .collect();
    crate::img::Image::from_data(image.width, image.height, pixels).ok_or_else(invalid)
}

impl Dataset {
    pub(crate) fn ht_pixels<T: Copy, const N: usize>(
        &self,
        data: &[u8],
        reduce: u8,
        word: impl Fn(i32) -> T,
    ) -> Result<crate::img::Image<[T; N]>, CodecError> {
        decode(
            data,
            u32::from(self.columns().unwrap_or(0)),
            u32::from(self.rows().unwrap_or(0)),
            self.transfer_syntax().uid(),
            Some(self),
            reduce,
            word,
        )
    }
}

#[cfg(feature = "htj2k")]
pub(crate) struct Format<'a> {
    pub uid: &'a str,
    pub bits: u16,
    pub signed: bool,
    pub channels: usize,
    pub color_transform: bool,
    pub quality: Option<u8>,
}

#[cfg(feature = "htj2k")]
impl Format<'_> {
    pub fn encode(
        &self,
        width: u32,
        height: u32,
        sample: impl Fn(usize, usize) -> i32,
        out: &mut Vec<u8>,
    ) -> Result<(), CodecError> {
        area(width, height, self.channels)?;
        let mut encoder = Encoder::new();
        encoder.set_memory_limit(MEMORY_LIMIT).map_err(backend)?;
        encoder.set_output_limit(MEMORY_LIMIT).map_err(backend)?;
        // The reversible line API widens i32 to i64 before level shifting.
        // For unsigned 32-bit input, center in u32 first so the top half
        // of the range is never sign-extended. The signed encoder then
        // skips its own shift. SIZ must still describe the original words.
        let center = !self.signed && self.bits == 32 && self.quality.is_none();
        let siz = encoder.access_siz_mut().map_err(backend)?;
        siz.set_image_extent(Point::new(width, height));
        siz.set_num_components(self.channels as u32);
        for c in 0..self.channels as u32 {
            siz.set_component(c, Point::new(1, 1), self.bits.into(), self.signed || center)
                .map_err(backend)?;
        }
        let cod = encoder.access_cod_mut().map_err(backend)?;
        cod.set_reversible(self.quality.is_none());
        cod.set_color_transform(self.color_transform);
        cod.set_block_dims(64, 64).map_err(backend)?;
        // Choose enough levels for both RPCL thumbnail dimensions to fit 64.
        let levels = width
            .max(height)
            .next_power_of_two()
            .ilog2()
            .saturating_sub(6);
        // A one-bit plane without decomposition leaves the HT cleanup
        // coder no room for a significant magnitude (K_max = 1).
        cod.set_num_decomposition(
            levels
                .max(width.min(height).ilog2().min(5))
                .max(u32::from(self.bits == 1)),
        )
        .map_err(backend)?;
        if self.uid == transfer::HTJ2K_LOSSLESS_RPCL {
            cod.set_progression_order("RPCL").map_err(backend)?;
            encoder
                .set_tilepart_divisions(true, false)
                .map_err(backend)?;
            encoder.request_tlm_marker(true).map_err(backend)?;
        }
        if let Some(q) = self.quality {
            encoder
                .access_qcd_mut()
                .map_err(backend)?
                .set_qfactor(f32::from(q))
                .map_err(backend)?;
        }
        encoder.set_planar(!self.color_transform).map_err(backend)?;
        let start = out.len();
        encoder.write_headers(out, &[]).map_err(backend)?;
        if center {
            let header = &mut out[start..];
            // SOC (2), SIZ marker and fixed fields (40), then Ssiz/XRsiz/YRsiz.
            if !header.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
                return Err(invalid());
            }
            for c in 0..self.channels {
                let ssiz = header.get_mut(42 + 3 * c).ok_or_else(invalid)?;
                if *ssiz != 0x9f {
                    return Err(invalid());
                }
                *ssiz = 0x1f;
            }
        }
        let mut offsets = [0; 3];
        while let Some((component, line)) = encoder.exchange().map_err(backend)? {
            let c = component as usize;
            for v in line {
                *v = sample(offsets[c], c) ^ if center { i32::MIN } else { 0 };
                offsets[c] += 1;
            }
        }
        encoder.flush(out).map_err(backend)
    }
}

pub(crate) enum Adapter {
    Frame(&'static str, bool),
    Sniffed,
}

impl Codec for Adapter {
    #[cfg(not(feature = "htj2k"))]
    fn encode(&self, _img: &GrayImage<u16>, _w: &mut dyn Write) -> Result<(), CodecError> {
        Err(CodecError::Unsupported(
            "HTJ2K encoding requires the htj2k feature".into(),
        ))
    }

    #[cfg(feature = "htj2k")]
    fn encode(&self, img: &GrayImage<u16>, w: &mut dyn Write) -> Result<(), CodecError> {
        let signed = matches!(self, Self::Frame(_, true));
        let format = Format {
            uid: self.transfer_syntax_uid(),
            bits: 16,
            signed,
            channels: 1,
            color_transform: false,
            quality: None,
        };
        let mut out = Vec::new();
        format.encode(
            img.width(),
            img.height(),
            |i, _| {
                if signed {
                    img.data()[i] as i16 as i32
                } else {
                    i32::from(img.data()[i])
                }
            },
            &mut out,
        )?;
        w.write_all(&out)?;
        Ok(())
    }
    fn decode(&self, data: &[u8], width: u32, height: u32) -> Result<GrayImage<u16>, CodecError> {
        if let Self::Frame(uid, _signed) = self {
            return Ok(decode(data, width, height, uid, None, 0, |v| v as u16)?.into_gray());
        }
        // Standalone SIZ dimensions are u32. Zero lets the decoder infer
        // that axis while the sample budget still bounds allocation.
        let limit = MEMORY_LIMIT / 4;
        let count = u64::from(width) * u64::from(height);
        if count > limit {
            return Err(invalid());
        }
        let data = if data.starts_with(&[0xff, 0x4f]) {
            crate::codec_registry::jpeg2k_payload(data)
        } else {
            data
        };
        let mut opts = jpeg2k::DecodeOptions::default();
        opts.high_throughput = true;
        opts.max_samples = Some(if count == 0 { limit } else { count } as usize);
        opts.legacy = jpeg2k::LegacyPolicy::StandardOnly;
        let (pixels, w, h) =
            jpeg2k::decode_with_options(data, width, height, opts).map_err(|source| {
                CodecError::Backend {
                    codec: "HTJ2K",
                    source: Box::new(source),
                }
            })?;
        GrayImage::from_data(w, h, pixels).ok_or_else(invalid)
    }
    fn name(&self) -> &str {
        "HTJ2K"
    }
    fn transfer_syntax_uid(&self) -> &str {
        match self {
            Self::Frame(uid, _) => uid,
            Self::Sniffed => transfer::HTJ2K,
        }
    }
}
