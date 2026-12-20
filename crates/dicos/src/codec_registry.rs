//! Codec registry for DICOS pixel data compression.
//!
//! Provides lookup functions that map codec names and transfer syntax UIDs
//! to the appropriate [`Codec`] implementations. Codecs are registered at
//! compile time. Select `all-decoders` or individual reader features below.
//! For encoding, use the corresponding feature without the `-decode` suffix.
//!
//! - `jpeg-xl-decode` -- JPEG XL
//! - `htj2k-decode` -- High-Throughput JPEG 2000 (Part 15)
//! - `jpeg-extended-decode` -- Extended, progressive, arithmetic and hierarchical JPEG
//! - `color-jpeg-decode` -- JPEG Baseline (8-bit lossy)
//! - `rle-decode` -- RLE PackBits
//! - `jpegls-decode` -- JPEG-LS
//! - `jpegli-decode` -- JPEG Lossless (Process 14, SV1)
//! - `jpeg2k-decode` -- JPEG 2000
//!
//! Decode-only adapters return `CodecError::Unsupported` from `encode`
//! without writing to the supplied destination.
//!
//! # UID binding invariant
//!
//! Registry encoders keep the settings required by their transfer syntax,
//! including predictor 1 for JPEG Lossless SV1. Signed and unsigned JPEG 2000
//! share the lossless UID. Select signed encoding by name with `jpeg-2000-signed`.
//! UID lookup keeps unsigned encoding and decodes either sign from SIZ.

mod typed;
pub use typed::{decode_typed_frame, encode_typed_frames, Frame, FrameSample};

use crate::codec::Codec;
pub use crate::color::decode_rgb_frame;
#[cfg(any(
    feature = "color-jpeg-decode",
    feature = "jpeg-extended-decode",
    feature = "jpegli-decode"
))]
use crate::CodecError;

use crate::transfer;

// ---------------------------------------------------------------------------
// Codec adapter macro -- bridges a raw codec crate API to the `Codec` trait.
//
// `encode` is a parameterized arm so that backends with extra arguments (such
// as jpeg2k's options) can be expressed inline. Backend errors map to
// `CodecError::Backend { codec, source }`, preserving the original error via
// `std::error::Error::source` instead of flattening to a string. The decoded
// pixel count is captured **before** the `GrayImage::from_data` move so a
// `DimensionMismatch` reports the real length.
// ---------------------------------------------------------------------------

macro_rules! codec_adapter {
    (
        struct $adapter:ident;
        display = $name:literal;
        transfer_syntax = $ts:expr;
        $(requires = $gate:literal;)?
        encode = |$pixels:ident, $width:ident, $height:ident, $writer:ident| $encode:expr;
        decode = $decode:path;
    ) => {
        struct $adapter;

        impl crate::codec::Codec for $adapter {
            $(#[cfg(not(feature = $gate))]
            fn encode(
                &self,
                _img: &crate::GrayImage<u16>,
                _out: &mut dyn std::io::Write,
            ) -> Result<(), crate::CodecError> {
                Err(crate::CodecError::Unsupported(concat!($name, " encoding requires the ", $gate, " feature").into()))
            }
            #[cfg(feature = $gate)])?
            fn encode(
                &self,
                img: &crate::img::GrayImage<u16>,
                w: &mut dyn std::io::Write,
            ) -> Result<(), crate::error::CodecError> {
                let $pixels = img.data();
                let $width = img.width();
                let $height = img.height();
                let $writer: &mut dyn std::io::Write = w;
                $encode.map_err(|e| crate::error::CodecError::Backend {
                    codec: $name,
                    source: Box::new(e),
                })
            }

            fn decode(
                &self,
                data: &[u8],
                width: u32,
                height: u32,
            ) -> Result<crate::img::GrayImage<u16>, crate::error::CodecError> {
                let (pixels, out_w, out_h) = $decode(data, width, height).map_err(|e| {
                    crate::error::CodecError::Backend {
                        codec: $name,
                        source: Box::new(e),
                    }
                })?;
                // Capture the real length before `pixels` is moved into the image.
                let actual = pixels.len();
                crate::img::GrayImage::from_data(out_w, out_h, pixels).ok_or(
                    crate::error::CodecError::DimensionMismatch {
                        expected: (out_w as usize) * (out_h as usize),
                        actual,
                    },
                )
            }

            fn name(&self) -> &str {
                $name
            }

            fn transfer_syntax_uid(&self) -> &str {
                $ts
            }
        }
    };
}

#[cfg(any(feature = "color-jpeg-decode", feature = "jpeg-extended-decode"))]
pub(crate) fn jpeg_dimensions(width: u32, height: u32) -> Result<(u16, u16), CodecError> {
    if !(1..=65535).contains(&width)
        || !(1..=65535).contains(&height)
        || u64::from(width) * u64::from(height) > 1 << 28
    {
        return Err(CodecError::InvalidData("invalid JPEG dimensions".into()));
    }
    Ok((width as u16, height as u16))
}

#[cfg(feature = "color-jpeg-decode")]
codec_adapter! {
    struct BaselineAdapter;
    display = "JPEG Baseline";
    transfer_syntax = transfer::JPEG_BASELINE;
    requires = "color-jpeg";
    encode = |pixels, width, height, writer| crate::baseline::encode_gray(pixels, width, height, writer);
    decode = crate::baseline::decode_gray;
}

codec_adapter! {
    struct UncompressedAdapter;
    display = "Encapsulated Uncompressed";
    transfer_syntax = transfer::ENCAPSULATED_UNCOMPRESSED;
    encode = |pixels, _width, _height, writer| crate::native_frame::encode_words(transfer::ENCAPSULATED_UNCOMPRESSED, pixels, 16, writer);
    decode = crate::native_frame::decode_gray16;
}

codec_adapter! {
    struct DeflateAdapter;
    display = "Deflate";
    transfer_syntax = transfer::DEFLATED_IMAGE_FRAME;
    encode = |pixels, _width, _height, writer| crate::deflate::encode_words(pixels, 16, writer);
    decode = crate::deflate::decode_gray;
}

#[cfg(feature = "rle-decode")]
codec_adapter! {
    struct RleAdapter;
    display = "RLE";
    transfer_syntax = jpegrle::TRANSFER_SYNTAX_UID;
    requires = "rle";
    encode = |pixels, width, height, writer| jpegrle::encode(pixels, width, height, writer);
    decode = jpegrle::decode;
}

#[cfg(feature = "jpegls-decode")]
codec_adapter! {
    struct JpegLsAdapter;
    display = "JPEG-LS";
    transfer_syntax = jpegls::TRANSFER_SYNTAX_UID;
    requires = "jpegls";
    encode = |pixels, width, height, writer| jpegls::encode(pixels, width, height, writer);
    decode = jpegls::decode_lossless;
}

// The near-lossless syntax also permits a zero error bound (PS3.5 A.4.3).
#[cfg(feature = "jpegls-decode")]
codec_adapter! {
    struct GeneralJpegLsAdapter;
    display = "JPEG-LS";
    transfer_syntax = transfer::JPEG_LS_NEAR_LOSSLESS;
    requires = "jpegls";
    encode = |pixels, width, height, writer| jpegls::encode(pixels, width, height, writer);
    decode = jpegls::decode;
}

#[cfg(feature = "jpegls-decode")]
codec_adapter! {
    struct SniffedJpegLsAdapter;
    display = "JPEG-LS";
    transfer_syntax = transfer::JPEG_LS_NEAR_LOSSLESS;
    requires = "jpegls";
    encode = |pixels, width, height, writer| jpegls::encode(pixels, width, height, writer);
    decode = jpegls::decode_standalone;
}

#[cfg(feature = "jpegli-decode")]
codec_adapter! {
    struct JpegLiAdapter;
    display = "JPEG Lossless";
    transfer_syntax = jpegli::TRANSFER_SYNTAX_UID;
    requires = "jpegli";
    encode = |pixels, width, height, writer| jpegli::encode(pixels, width, height, writer);
    decode = jpegli::decode_sv1;
}

#[cfg(feature = "jpegli-decode")]
codec_adapter! {
    struct GeneralJpegLosslessAdapter;
    display = "JPEG Lossless";
    transfer_syntax = transfer::JPEG_LOSSLESS;
    requires = "jpegli";
    encode = |pixels, width, height, writer| jpegli::encode(pixels, width, height, writer);
    decode = jpegli::decode;
}

#[cfg(any(
    feature = "color-jpeg-decode",
    feature = "jpeg-extended-decode",
    feature = "jpegli-decode"
))]
struct SniffedJpeg(&'static dyn Codec);

#[cfg(any(
    feature = "color-jpeg-decode",
    feature = "jpeg-extended-decode",
    feature = "jpegli-decode"
))]
impl Codec for SniffedJpeg {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn transfer_syntax_uid(&self) -> &str {
        self.0.transfer_syntax_uid()
    }

    fn encode(
        &self,
        image: &crate::GrayImage<u16>,
        out: &mut dyn std::io::Write,
    ) -> Result<(), CodecError> {
        self.0.encode(image, out)
    }

    fn decode(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<crate::GrayImage<u16>, CodecError> {
        if width != 0 && height != 0 {
            return self.0.decode(data, width, height);
        }
        // A hierarchy's DHP describes the output. Its first SOF may only
        // describe a lower resolution. Resolve any DNL before sizing it.
        let resolved = crate::jpeg_header::resolve_heights(data)?;
        let invalid = || CodecError::InvalidData("invalid standalone JPEG dimensions".into());
        let i = jpeg_sof_index(&resolved).ok_or_else(invalid)?;
        let &[yh, yl, xh, xl, ..] = resolved.get(i + 4..).ok_or_else(invalid)? else {
            return Err(invalid());
        };
        let w = u32::from(u16::from_be_bytes([xh, xl]));
        let h = u32::from(u16::from_be_bytes([yh, yl]));
        if w == 0 || h == 0 || (width != 0 && width != w) || (height != 0 && height != h) {
            return Err(invalid());
        }
        if u64::from(w) * u64::from(h) * 2 > 64 << 20 {
            return Err(CodecError::InvalidData(
                "inferred JPEG output exceeds 64 MiB".into(),
            ));
        }
        // The underlying decoder still validates the original scan boundaries.
        drop(resolved);
        self.0.decode(data, w, h)
    }
}

#[cfg(feature = "jpeg2k-decode")]
struct Jpeg2kAdapter {
    sniffed: bool,
    uid: &'static str,
    signed: bool,
}

#[cfg(feature = "jpeg2k-decode")]
impl Jpeg2kAdapter {
    fn part2(&self) -> bool {
        matches!(
            self.uid,
            transfer::JPEG_2000_MC | transfer::JPEG_2000_MC_LOSSLESS
        )
    }

    fn backend(&self, error: jpeg2k::error::CodecError) -> crate::CodecError {
        crate::CodecError::Backend {
            codec: if self.part2() {
                "JPEG 2000 Part 2"
            } else {
                "JPEG 2000"
            },
            source: Box::new(error),
        }
    }
}

#[cfg(feature = "jpeg2k-decode")]
impl Codec for Jpeg2kAdapter {
    #[cfg(not(feature = "jpeg2k"))]
    fn encode(
        &self,
        _image: &crate::GrayImage<u16>,
        _out: &mut dyn std::io::Write,
    ) -> Result<(), crate::CodecError> {
        Err(crate::CodecError::Unsupported(
            "JPEG 2000 encoding requires the jpeg2k feature".into(),
        ))
    }

    #[cfg(feature = "jpeg2k")]
    fn encode(
        &self,
        image: &crate::GrayImage<u16>,
        out: &mut dyn std::io::Write,
    ) -> Result<(), crate::CodecError> {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.signed = self.signed;
        let (w, h) = (image.width(), image.height());
        if self.part2() {
            let plane = image
                .data()
                .iter()
                .map(|&word| {
                    if self.signed {
                        i64::from(word as i16)
                    } else {
                        i64::from(word)
                    }
                })
                .collect();
            jpeg2k::encode_component_planes(vec![plane], w, h, 1, &opts, out)
        } else {
            jpeg2k::encode(image.data(), w, h, &opts, out)
        }
        .map_err(|e| self.backend(e))
    }

    fn decode(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<crate::GrayImage<u16>, crate::CodecError> {
        let data = jpeg2k_payload(data);
        if !self.sniffed && !jpeg2k_decodable(data, self.uid) {
            return Err(crate::CodecError::InvalidData(
                "JPEG 2000 profile disagrees with transfer syntax".into(),
            ));
        }
        let mut opts = jpeg2k::DecodeOptions::default();
        // Transfer-syntax-tagged frames must never use the legacy raw DWT fallback.
        opts.legacy = jpeg2k::LegacyPolicy::StandardOnly;
        opts.require_reversible = matches!(
            self.uid,
            transfer::JPEG_2000_LOSSLESS | transfer::JPEG_2000_MC_LOSSLESS
        );
        // The grayscale decoder requires exactly one reconstructed component.
        let (pixels, w, h) =
            jpeg2k::decode_with_options(data, width, height, opts).map_err(|e| self.backend(e))?;
        let actual = pixels.len();
        crate::GrayImage::from_data(w, h, pixels).ok_or(crate::CodecError::DimensionMismatch {
            expected: w as usize * h as usize,
            actual,
        })
    }

    fn name(&self) -> &str {
        match (self.part2(), self.signed) {
            (false, false) => "JPEG 2000",
            (false, true) => "JPEG 2000 Signed",
            (true, false) => "JPEG 2000 Part 2",
            (true, true) => "JPEG 2000 Part 2 Signed",
        }
    }

    fn transfer_syntax_uid(&self) -> &str {
        self.uid
    }
}

const JP2: &[u8] = b"\0\0\0\x0cjP  \r\n\x87\n";

#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
pub(crate) fn jpeg2k_decodable(data: &[u8], uid: &str) -> bool {
    matches_jpeg2k_profile(data, uid)
        || (matches!(uid, transfer::JPEG_2000 | transfer::JPEG_2000_LOSSLESS)
            && data.starts_with(JP2))
}

// Read only the major brand of the first box after the signature.
// Full box lengths and compatibility brands are checked by the decoder.
fn is_jph(data: &[u8]) -> bool {
    let Some(boxes) = data.strip_prefix(JP2) else {
        return false;
    };
    let offset = if boxes.starts_with(&1u32.to_be_bytes()) {
        16
    } else {
        8
    };
    boxes.get(4..8) == Some(b"ftyp") && boxes.get(offset..offset + 4) == Some(b"jph ")
}

// Raw SOC, SIZ, Lsiz and Rsiz. Only Annex J is permitted for Part 2.
pub(crate) fn matches_jpeg2k_profile(data: &[u8], uid: &str) -> bool {
    let [0xff, 0x4f, 0xff, 0x51, _, _, hi, lo, ..] = data else {
        return false;
    };
    match uid {
        transfer::JPEG_2000_MC | transfer::JPEG_2000_MC_LOSSLESS => (*hi, *lo) == (0x81, 0),
        transfer::JPEG_2000 | transfer::JPEG_2000_LOSSLESS => hi & 0xc0 == 0,
        transfer::HTJ2K | transfer::HTJ2K_LOSSLESS | transfer::HTJ2K_LOSSLESS_RPCL => {
            hi & 0xc0 == 0x40
        }
        _ => false,
    }
}

pub(crate) fn jpeg2k_payload(data: &[u8]) -> &[u8] {
    // A DICOM item may have one pad byte for even item length after EOC.
    if data.len() % 2 == 0 && matches!(data, [.., 0xff, 0xd9, 0 | 0xff]) {
        &data[..data.len() - 1]
    } else {
        data
    }
}

// ---------------------------------------------------------------------------
// Static codec instances
// ---------------------------------------------------------------------------

#[cfg(feature = "rle-decode")]
static RLE_CODEC: RleAdapter = RleAdapter;

#[cfg(feature = "jpegls-decode")]
static JPEGLS_CODEC: JpegLsAdapter = JpegLsAdapter;

#[cfg(feature = "jpegli-decode")]
static JPEGLI_CODEC: JpegLiAdapter = JpegLiAdapter;

/// Returns a codec by human-readable name (case-insensitive).
///
/// Recognized names include:
/// - `"jpeg-extended"` -- lossy 12-bit grayscale encoding at quality 90, 8/12-bit decoding
/// - `"jpeg-baseline"` -- lossy 8-bit grayscale at quality 90
/// - `"encapsulated-uncompressed"` -- 16-bit grayscale only, use Dataset for other layouts
/// - `"jpeg-xl"`, `"jxl"` -- lossless JPEG XL
/// - `"htj2k"`, `"htj2k-signed"`, `"htj2k-rpcl"`, `"htj2k-rpcl-signed"` -- reversible HTJ2K
/// - `"deflate"` -- 16-bit grayscale encoding, 8/16-bit decoding
/// - `"rle"` -- RLE PackBits
/// - `"jpeg-ls"`, `"jpegls"` -- JPEG-LS
/// - `"jpeg-li"`, `"jpegli"`, `"jpeg-lossless"` -- JPEG Lossless
/// - `"jpeg-2000"`, `"jpeg2000"`, `"j2k"` -- unsigned JPEG 2000 encoding
/// - `"jpeg-2000-signed"`, `"jpeg2000-signed"`, `"j2k-signed"` -- signed JPEG 2000
///   encoding. Pass two's-complement words and set Pixel Representation to 1.
/// - `"jpeg-2000-mc"`, `"jpeg-2000-mc-signed"` -- one grayscale frame per
///   reversible Part 2 collection. Use Dataset for multi-frame collections.
///
/// Returns `None` if the name is unrecognized or the corresponding feature
/// is not enabled.
pub fn codec_by_name(name: &str) -> Option<&'static dyn Codec> {
    match name.to_ascii_lowercase().as_str() {
        "encapsulated-uncompressed" => Some(&UncompressedAdapter),
        #[cfg(feature = "jpeg-xl-decode")]
        "jpeg-xl" | "jxl" => codec_for_transfer_syntax(transfer::JPEG_XL_LOSSLESS),
        "deflate" => Some(&DeflateAdapter),
        #[cfg(feature = "htj2k-decode")]
        "htj2k" => codec_for_transfer_syntax(transfer::HTJ2K_LOSSLESS),
        #[cfg(feature = "htj2k-decode")]
        "htj2k-signed" => Some(&crate::ht::Adapter::Frame(transfer::HTJ2K_LOSSLESS, true)),
        #[cfg(feature = "htj2k-decode")]
        "htj2k-rpcl" => codec_for_transfer_syntax(transfer::HTJ2K_LOSSLESS_RPCL),
        #[cfg(feature = "htj2k-decode")]
        "htj2k-rpcl-signed" => Some(&crate::ht::Adapter::Frame(
            transfer::HTJ2K_LOSSLESS_RPCL,
            true,
        )),
        #[cfg(feature = "rle-decode")]
        "rle" => Some(&RLE_CODEC),
        #[cfg(feature = "color-jpeg-decode")]
        "jpeg-baseline" => Some(&BaselineAdapter),
        #[cfg(feature = "jpegls-decode")]
        "jpeg-ls" | "jpegls" => Some(&JPEGLS_CODEC),

        #[cfg(feature = "jpegli-decode")]
        "jpeg-li" | "jpegli" | "jpeg-lossless" => Some(&JPEGLI_CODEC),

        #[cfg(feature = "jpeg2k-decode")]
        "jpeg-2000" | "jpeg2000" | "j2k" => codec_for_transfer_syntax(transfer::JPEG_2000_LOSSLESS),

        #[cfg(feature = "jpeg2k-decode")]
        "jpeg-2000-mc" | "jpeg2000-mc" | "j2k-mc" => {
            codec_for_transfer_syntax(transfer::JPEG_2000_MC_LOSSLESS)
        }
        #[cfg(feature = "jpeg2k-decode")]
        "jpeg-2000-mc-signed" | "jpeg2000-mc-signed" | "j2k-mc-signed" => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000_MC_LOSSLESS,
            signed: true,
        }),

        #[cfg(feature = "jpeg2k-decode")]
        "jpeg-2000-signed" | "jpeg2000-signed" | "j2k-signed" => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000_LOSSLESS,
            signed: true,
        }),

        #[cfg(feature = "jpeg-extended-decode")]
        key => crate::jpeg_extended::PROCESSES
            .iter()
            .find(|p| p.key == key)
            .map(|p| p as &dyn Codec),
        #[cfg(not(feature = "jpeg-extended-decode"))]
        _ => None,
    }
}

/// Returns a codec for the given DICOM Transfer Syntax UID.
///
/// Returns `None` if the transfer syntax uses native pixels, is unrecognized,
/// or the corresponding feature is not enabled.
pub fn codec_for_transfer_syntax(ts_uid: &str) -> Option<&'static dyn Codec> {
    match ts_uid {
        transfer::ENCAPSULATED_UNCOMPRESSED => Some(&UncompressedAdapter),
        transfer::DEFLATED_IMAGE_FRAME => Some(&DeflateAdapter),
        #[cfg(feature = "jpeg-xl-decode")]
        transfer::JPEG_XL_LOSSLESS => Some(&crate::jxl::Adapter::Frame(transfer::JPEG_XL_LOSSLESS)),
        #[cfg(feature = "jpeg-xl-decode")]
        transfer::JPEG_XL_JPEG_RECOMPRESSION => Some(&crate::jxl::Adapter::Frame(
            transfer::JPEG_XL_JPEG_RECOMPRESSION,
        )),
        #[cfg(feature = "jpeg-xl-decode")]
        transfer::JPEG_XL => Some(&crate::jxl::Adapter::Frame(transfer::JPEG_XL)),
        #[cfg(feature = "htj2k-decode")]
        transfer::HTJ2K_LOSSLESS => {
            Some(&crate::ht::Adapter::Frame(transfer::HTJ2K_LOSSLESS, false))
        }
        #[cfg(feature = "htj2k-decode")]
        transfer::HTJ2K_LOSSLESS_RPCL => Some(&crate::ht::Adapter::Frame(
            transfer::HTJ2K_LOSSLESS_RPCL,
            false,
        )),
        #[cfg(feature = "htj2k-decode")]
        transfer::HTJ2K => Some(&crate::ht::Adapter::Frame(transfer::HTJ2K, false)),
        #[cfg(feature = "rle-decode")]
        transfer::RLE_LOSSLESS => Some(&RLE_CODEC),
        #[cfg(feature = "color-jpeg-decode")]
        transfer::JPEG_BASELINE => Some(&BaselineAdapter),

        #[cfg(feature = "jpegls-decode")]
        transfer::JPEG_LS_LOSSLESS => Some(&JPEGLS_CODEC),
        #[cfg(feature = "jpegls-decode")]
        transfer::JPEG_LS_NEAR_LOSSLESS => Some(&GeneralJpegLsAdapter),

        #[cfg(feature = "jpegli-decode")]
        transfer::JPEG_LOSSLESS => Some(&GeneralJpegLosslessAdapter),
        #[cfg(feature = "jpegli-decode")]
        transfer::JPEG_LOSSLESS_FIRST_ORDER => Some(&JPEGLI_CODEC),

        #[cfg(feature = "jpeg2k-decode")]
        transfer::JPEG_2000_LOSSLESS => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000_LOSSLESS,
            signed: false,
        }),
        #[cfg(feature = "jpeg2k-decode")]
        transfer::JPEG_2000 => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000,
            signed: false,
        }),
        #[cfg(feature = "jpeg2k-decode")]
        transfer::JPEG_2000_MC_LOSSLESS => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000_MC_LOSSLESS,
            signed: false,
        }),
        #[cfg(feature = "jpeg2k-decode")]
        transfer::JPEG_2000_MC => Some(&Jpeg2kAdapter {
            sniffed: false,
            uid: transfer::JPEG_2000_MC,
            signed: false,
        }),

        #[cfg(feature = "jpeg-extended-decode")]
        uid => crate::jpeg_extended::process(uid).map(|p| p as &dyn Codec),
        #[cfg(not(feature = "jpeg-extended-decode"))]
        _ => None,
    }
}

/// Attempts to identify the codec from the leading bytes of compressed data.
///
/// Signature-based detection only:
/// - JPEG 2000: raw SOC marker or a JP2 signature box. The first file-type
///   box distinguishes JPH from JP2. The sniffed HTJ2K decoder accepts JPH
///   files, while explicit transfer syntax selection requires raw frames.
///   For standalone Part 2 extensions, the returned UID identifies the codec
///   family only. It does not establish DICOM transfer syntax conformance.
/// - JPEG family: inspect DHP and the first frame marker. For SOF2
///   and SOF10, inspect scan headers to distinguish spectral selection
///   from successive approximation. Skip length-prefixed metadata.
///   For T.81 and JPEG-LS, the returned decoder infers zero dimensions
///   from the stream with a 64 MiB limit on inferred grayscale output.
///
/// RLE has no reliable signature and is therefore never sniffed -- it must be
/// selected via its transfer syntax.
///
/// Returns `None` if the data cannot be identified or the corresponding
/// feature is not enabled.
pub fn sniff_codec(data: &[u8]) -> Option<&'static dyn Codec> {
    if data.len() < 2 {
        return None;
    }

    if data.starts_with(&[0xff, 0x0a]) || data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        #[cfg(feature = "jpeg-xl-decode")]
        return Some(&crate::jxl::Adapter::Sniffed);
        #[cfg(not(feature = "jpeg-xl-decode"))]
        return None;
    }

    // Standalone HT streams may also set the Part 2 capability bit.
    if is_jph(data) || matches!(data, [0xff, 0x4f, 0xff, 0x51, _, _, hi, _, ..] if hi & 0x40 != 0) {
        #[cfg(feature = "htj2k-decode")]
        return Some(&crate::ht::Adapter::Sniffed);
        #[cfg(not(feature = "htj2k-decode"))]
        return None;
    }

    if matches_jpeg2k_profile(data, transfer::JPEG_2000_MC) {
        return codec_for_transfer_syntax(transfer::JPEG_2000_MC);
    }
    // Standalone Part 2 streams can combine extensions outside the DICOM
    // profiles, including nonlinear point transforms.
    if let [0xff, 0x4f, 0xff, 0x51, _, _, 0x80..=0xbf, _, ..] = data {
        #[cfg(feature = "jpeg2k-decode")]
        return Some(&Jpeg2kAdapter {
            sniffed: true,
            uid: transfer::JPEG_2000_MC,
            signed: false,
        });
        #[cfg(not(feature = "jpeg2k-decode"))]
        return None;
    }
    // JPEG 2000 codestream: SOC marker FF 4F.
    if data.starts_with(&[0xff, 0x4f]) || data.starts_with(JP2) {
        return codec_for_transfer_syntax(transfer::JPEG_2000);
    }

    // JPEG family (SOI = FF D8): structured marker walk to the first SOF.
    #[cfg(any(
        feature = "jpeg-extended-decode",
        feature = "color-jpeg-decode",
        feature = "jpegls-decode",
        feature = "jpegli-decode"
    ))]
    if data[0] == 0xFF {
        return match data[jpeg_sof_index(data)?] {
            #[cfg(feature = "color-jpeg-decode")]
            0xC0 => Some(&SniffedJpeg(&BaselineAdapter)),
            #[cfg(feature = "jpeg-extended-decode")]
            sof @ (0xc1 | 0xc2 | 0xc9..=0xcb | 0xde) => {
                use crate::jpeg_extended::{sniff, PROCESSES};
                use std::sync::LazyLock;
                static ADAPTERS: LazyLock<[SniffedJpeg; PROCESSES.len()]> =
                    LazyLock::new(|| std::array::from_fn(|i| SniffedJpeg(&PROCESSES[i])));
                let codec = sniff(data, sof)?;
                ADAPTERS
                    .iter()
                    .find(|a| a.transfer_syntax_uid() == codec.transfer_syntax_uid())
                    .map(|a| a as &dyn Codec)
            }
            #[cfg(feature = "jpegli-decode")]
            // SOF3 alone cannot establish predictor 1 in every scan.
            0xC3 => Some(&SniffedJpeg(&GeneralJpegLosslessAdapter)),
            #[cfg(feature = "jpegls-decode")]
            0xF7 => Some(&SniffedJpegLsAdapter),
            #[cfg(feature = "jpegls-part2")]
            0xF9 => Some(&SniffedJpegLsAdapter),
            _ => None,
        };
    }

    None
}

/// Precision from the JPEG frame header. Skip length-delimited APP and COM payloads.
#[cfg(any(
    feature = "jpegli-decode",
    feature = "color-jpeg-decode",
    feature = "jpegls-decode",
    feature = "jpeg-extended-decode"
))]
pub(crate) fn jpeg_precision(data: &[u8]) -> Result<u16, crate::DicosError> {
    jpeg_sof_index(data)
        .and_then(|i| data.get(i + 3))
        .copied()
        .filter(|p| (2..=16).contains(p))
        .map(u16::from)
        .ok_or_else(|| crate::DicosError::Validation("invalid JPEG frame precision".into()))
}

#[cfg(feature = "color-jpeg-decode")]
pub(crate) fn validate_baseline_marker(data: &[u8]) -> Result<(), CodecError> {
    if jpeg_sof_index(data).map(|i| data[i]) != Some(0xc0) {
        return Err(CodecError::InvalidData(
            "JPEG Baseline requires SOF0".into(),
        ));
    }
    Ok(())
}

/// Index of the DHP or standalone SOF marker code, skipping length-delimited metadata.
#[cfg(any(
    feature = "jpeg-extended-decode",
    feature = "color-jpeg-decode",
    feature = "jpegls-decode",
    feature = "jpegli-decode",
    feature = "jpeg-xl-encode"
))]
pub(crate) fn jpeg_sof_index(data: &[u8]) -> Option<usize> {
    let rest = crate::jpeg_header::skip_fill(data).strip_prefix(&[0xff, 0xd8])?;
    // Keep offsets relative to the original frame, including leading fill.
    let mut i = data.len() - rest.len();
    loop {
        // Every segment begins with a 0xFF marker prefix (possibly repeated as
        // fill bytes). Anything else means the structure is malformed.
        if i >= data.len() || data[i] != 0xFF {
            return None;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            return None;
        }
        let marker = data[i];
        i += 1;

        match marker {
            0x01 | 0xD0..=0xD7 => continue,
            // T.81 Annex J. A DHP marker introduces a hierarchy. Its first
            // frame alone need not reconstruct the final image.
            0x00 | 0xD8..=0xDA | 0xC5..=0xC7 | 0xCD..=0xCF => return None,
            0xC0..=0xC3 | 0xC9..=0xCB | 0xDE | 0xF7 | 0xF9 => return Some(i - 1),
            // Any other marker carries a 2-byte big-endian length (which
            // includes the two length bytes). Skip the whole segment.
            _ => {
                if i + 1 >= data.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
                if seg_len < 2 {
                    return None;
                }
                i = match i.checked_add(seg_len) {
                    Some(n) if n <= data.len() => n,
                    _ => return None,
                };
            }
        }
    }
}

/// Decode a single compressed frame, selecting the codec by transfer syntax.
///
/// An unknown or unsupported transfer syntax always yields
/// [`DicosError::UnsupportedTransferSyntax`](crate::error::DicosError::UnsupportedTransferSyntax)
/// -- there is no signature-sniffing fallback. Use [`decode_frame_sniffed`]
/// when the transfer syntax is unavailable and content detection is desired.
///
/// Returns the decoded pixel data as a `Vec<u16>`.
pub fn decode_frame(
    data: &[u8],
    width: u32,
    height: u32,
    transfer_syntax_uid: &str,
) -> Result<Vec<u16>, crate::error::DicosError> {
    let codec = codec_for_transfer_syntax(transfer_syntax_uid).ok_or_else(|| {
        crate::error::DicosError::UnsupportedTransferSyntax(transfer_syntax_uid.to_string())
    })?;
    let img = codec
        .decode(data, width, height)
        .map_err(crate::error::DicosError::Codec)?;
    Ok(img.into_data())
}

/// Decode a single compressed frame, selecting the codec by sniffing the data.
///
/// Uses [`sniff_codec`] to identify the codec from the leading bytes. Returns
/// [`DicosError::UnsupportedTransferSyntax`](crate::error::DicosError::UnsupportedTransferSyntax)
/// if the content cannot be identified. Prefer [`decode_frame`] whenever the
/// transfer syntax is known.
pub fn decode_frame_sniffed(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u16>, crate::error::DicosError> {
    let codec = sniff_codec(data).ok_or_else(|| {
        crate::error::DicosError::UnsupportedTransferSyntax(
            "unable to identify codec from data signature".to_string(),
        )
    })?;
    let img = codec
        .decode(data, width, height)
        .map_err(crate::error::DicosError::Codec)?;
    Ok(img.into_data())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer;

    #[test]
    fn unknown_codec_name_returns_none() {
        assert!(codec_by_name("unknown-codec").is_none());
        assert!(codec_by_name("").is_none());
    }

    #[test]
    fn unknown_transfer_syntax_returns_none() {
        assert!(codec_for_transfer_syntax("1.2.3.4.5.999").is_none());
        assert!(codec_for_transfer_syntax("").is_none());
    }

    #[test]
    fn uncompressed_transfer_syntax_returns_none() {
        assert!(codec_for_transfer_syntax(transfer::IMPLICIT_VR_LITTLE_ENDIAN).is_none());
        assert!(codec_for_transfer_syntax(transfer::EXPLICIT_VR_LITTLE_ENDIAN).is_none());
    }

    #[test]
    fn sniff_empty_data_returns_none() {
        assert!(sniff_codec(&[]).is_none());
        assert!(sniff_codec(&[0xFF]).is_none());
    }

    #[cfg(any(feature = "jpeg2k", feature = "htj2k"))]
    #[test]
    fn sniff_part2_point_transforms_without_relaxing_dicom_profiles() {
        let words = [0x8000, 0x8001, 0xffff, 0, 1, 0x7fff].repeat(128);
        for ht in [false, true] {
            if ht && !cfg!(feature = "htj2k-decode") {
                assert!(sniff_codec(&[0xff, 0x4f, 0xff, 0x51, 0, 41, 0xc2, 0]).is_none());
                continue;
            }
            let mut opts = jpeg2k::Jpeg2kOptions::default();
            opts.high_throughput = ht;
            opts.signed = true;
            opts.point_transforms
                .insert(0, jpeg2k::PointTransform::SignMagnitude);
            let mut bytes = Vec::new();
            jpeg2k::encode(&words, 32, 24, &opts, &mut bytes).unwrap();
            if !ht && !cfg!(feature = "jpeg2k-decode") {
                assert!(sniff_codec(&bytes).is_none());
                continue;
            }
            assert_eq!(decode_frame_sniffed(&bytes, 32, 24).unwrap(), words);
            assert!(decode_frame_sniffed(&bytes, 24, 32).is_err());
            for uid in [transfer::JPEG_2000, transfer::JPEG_2000_MC, transfer::HTJ2K] {
                assert!(decode_frame(&bytes, 32, 24, uid).is_err());
            }
        }
    }

    #[cfg(not(feature = "htj2k-decode"))]
    #[test]
    fn jph_does_not_fall_back_to_jp2() {
        let signature = [JP2, b"\0\0\0\x14ftypjph \0\0\0\0jph "].concat();
        assert!(sniff_codec(&signature).is_none());
    }

    #[test]
    fn sniff_random_data_returns_none() {
        assert!(sniff_codec(&[0x00, 0x00]).is_none());
    }

    #[test]
    fn decode_frame_unknown_ts_is_unsupported_even_for_rle_shaped_data() {
        // Leading u32 LE = 1 looks like an RLE segment count, but with the RLE
        // sniff guess removed an unknown transfer syntax must never fall back.
        let rle_shaped = vec![0x01, 0x00, 0x00, 0x00, 0xAA, 0xBB, 0xCC, 0xDD];
        let err = decode_frame(&rle_shaped, 2, 2, "1.2.3.4.5.unknown").unwrap_err();
        assert!(matches!(
            err,
            crate::error::DicosError::UnsupportedTransferSyntax(_)
        ));
    }

    // -----------------------------------------------------------------------
    // Honest DimensionMismatch: exercise the macro-generated decode arm with a
    // mock backend that returns fewer pixels than its declared dimensions.
    // -----------------------------------------------------------------------

    mod mock_backend {
        use std::fmt;

        #[derive(Debug)]
        pub struct MockError;

        impl fmt::Display for MockError {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("mock backend error")
            }
        }

        impl std::error::Error for MockError {}

        pub const TRANSFER_SYNTAX_UID: &str = "1.2.3.mock";

        pub fn encode(
            _pixels: &[u16],
            _width: u32,
            _height: u32,
            _w: &mut dyn std::io::Write,
        ) -> Result<(), MockError> {
            Ok(())
        }

        /// Declares a 4x4 (16-pixel) frame but returns only 9 pixels.
        pub fn decode(
            _data: &[u8],
            _width: u32,
            _height: u32,
        ) -> Result<(Vec<u16>, u32, u32), MockError> {
            Ok((vec![0u16; 9], 4, 4))
        }
    }

    codec_adapter! {
        struct MockAdapter;
        display = "MOCK";
        transfer_syntax = mock_backend::TRANSFER_SYNTAX_UID;
        encode = |pixels, width, height, writer| mock_backend::encode(pixels, width, height, writer);
        decode = mock_backend::decode;
    }

    #[test]
    fn dimension_mismatch_reports_real_decoded_length() {
        use crate::codec::Codec;

        let err = MockAdapter.decode(&[0u8; 4], 4, 4).unwrap_err();
        match err {
            crate::error::CodecError::DimensionMismatch { expected, actual } => {
                assert_eq!(expected, 16, "4x4 declares 16 pixels");
                assert_eq!(actual, 9, "actual must be the real decoded length");
            }
            other => panic!("expected DimensionMismatch, got {other:?}"),
        }
    }

    // Feature-gated tests: only run when the codec feature is enabled.

    #[cfg(feature = "rle")]
    mod rle_tests {
        use super::*;

        #[test]
        fn codec_by_name_rle() {
            let c = codec_by_name("rle").expect("rle should be available");
            assert_eq!(c.name(), "RLE");
        }

        #[test]
        fn codec_for_transfer_syntax_rle() {
            let c = codec_for_transfer_syntax(transfer::RLE_LOSSLESS)
                .expect("RLE transfer syntax should resolve");
            assert_eq!(c.transfer_syntax_uid(), transfer::RLE_LOSSLESS);
        }
    }

    #[cfg(feature = "jpegls")]
    mod jpegls_tests {
        use super::*;

        #[test]
        fn sniff_jpegls_extended_and_deferred_dimensions() {
            let words: Vec<_> = (0..65537).map(|i| (i % 251) as u16).collect();
            for (w, h, dnl, lse) in [
                (65537, 1, false, false),
                (1, 65537, true, false),
                (65537, 1, false, true),
            ] {
                let mut opts = jpegls::EncodeOptions::default();
                opts.defer_height = dnl;
                opts.defer_height_lse = lse;
                let mut data = Vec::new();
                jpegls::encode_with_options(&words, w, h, &opts, &mut data).unwrap();
                for (x, y) in [(0, 0), (w, 0), (0, h)] {
                    assert_eq!(decode_frame_sniffed(&data, x, y).unwrap(), words);
                    for uid in [transfer::JPEG_LS_LOSSLESS, transfer::JPEG_LS_NEAR_LOSSLESS] {
                        assert!(decode_frame(&data, x, y, uid).is_err());
                    }
                }
                assert!(decode_frame_sniffed(&data, w + 1, 0).is_err());
                assert!(decode_frame_sniffed(&data, 0, h + 1).is_err());
            }
        }

        #[test]
        fn codec_by_name_jpegls() {
            let c = codec_by_name("jpeg-ls").expect("jpeg-ls should be available");
            assert_eq!(c.name(), "JPEG-LS");
            let c2 = codec_by_name("jpegls").expect("jpegls alias should work");
            assert_eq!(c2.name(), "JPEG-LS");
        }

        #[test]
        fn codec_for_transfer_syntax_jpegls() {
            let c = codec_for_transfer_syntax(transfer::JPEG_LS_LOSSLESS)
                .expect("JPEG-LS transfer syntax should resolve");
            assert_eq!(c.transfer_syntax_uid(), transfer::JPEG_LS_LOSSLESS);
        }

        #[test]
        fn jpeg_ls_lossless_uid_rejects_lossy_parameters() {
            let uid = transfer::JPEG_LS_NEAR_LOSSLESS;
            assert_eq!(
                codec_for_transfer_syntax(uid)
                    .unwrap()
                    .transfer_syntax_uid(),
                uid
            );
            for (near, point_transform) in [(0, 2), (3, 0), (2, 1)] {
                let mut opts = jpegls::EncodeOptions::default();
                opts.near = near;
                opts.point_transform = point_transform;
                let mut data = Vec::new();
                jpegls::encode_with_options(&[1, 7, 33, 255], 2, 2, &opts, &mut data).unwrap();
                assert!(decode_frame(&data, 2, 2, transfer::JPEG_LS_LOSSLESS).is_err());
                let expected = jpegls::decode(&data, 2, 2).unwrap().0;
                assert_eq!(decode_frame(&data, 2, 2, uid).unwrap(), expected);
                assert_eq!(decode_frame_sniffed(&data, 2, 2).unwrap(), expected);
            }
        }

        #[test]
        fn jpeg_ls_part_two_standalone() {
            let mut opts = jpegls::EncodeOptions::default();
            opts.precision = Some(8);
            opts.arithmetic = true;
            let mut data = Vec::new();
            let samples = [1, 7, 33, 255];
            jpegls::encode_with_options(&samples, 2, 2, &opts, &mut data).unwrap();
            assert_eq!(decode_frame_sniffed(&data, 2, 2).unwrap(), samples);
            opts.lifting_transform = Some(jpegls::LiftingTransform {
                maximum: 255,
                steps: vec![jpegls::LiftingStep {
                    component: 1,
                    centered: false,
                    shift: 0,
                    weights: vec![],
                }],
            });
            data.clear();
            jpegls::encode_image(&samples, 2, 2, 1, &opts, &mut data).unwrap();
            assert_eq!(decode_frame_sniffed(&data, 2, 2).unwrap(), samples);
            opts.lifting_transform = None;
            let mut ds = crate::Dataset::new();
            assert!(ds
                .set_jpegls_gray_frames(&[crate::GrayImage::new(2, 2, 1u16)], &opts)
                .is_err());
            assert!(ds
                .set_jpegls_rgb_frames_with_options(&[crate::RgbImage::new(2, 2, [1; 3])], &opts)
                .is_err());
        }

        #[test]
        fn sniff_walks_past_appn_segment_to_find_sof55() {
            // SOI, APP0 (length 4 covering two data bytes), then SOF55.
            let data = [
                0xFF, 0xD8, // SOI
                0xFF, 0xE0, // APP0
                0x00, 0x04, // length = 4 (2 length bytes + 2 data bytes)
                0xAA, 0xBB, // APP0 payload
                0xFF, 0xF7, // SOF55
                0x00, 0x0B, // SOF55 length (unused by sniffing)
            ];
            let c = sniff_codec(&data).expect("should sniff JPEG-LS past APP0");
            assert_eq!(c.name(), "JPEG-LS");
        }

        #[test]
        fn jpegls_checks_mapping_selection_at_scan_start() {
            let pixels = [3, 1, 0, 2];
            let mut opts = jpegls::EncodeOptions::default();
            opts.precision = Some(2);
            opts.mapping_tables = vec![Some(
                jpegls::MappingTable::new(1, 1, vec![3, 2, 1, 0]).unwrap(),
            )];
            let mut data = Vec::new();
            jpegls::encode_with_options(&pixels, 2, 2, &opts, &mut data).unwrap();
            let uid = transfer::JPEG_LS_LOSSLESS;
            assert!(decode_frame(&data, 2, 2, uid).is_err());
            let sos = data.windows(2).position(|w| w == [255, 218]).unwrap();
            data[sos + 6] = 0;
            assert_eq!(decode_frame(&data, 2, 2, uid).unwrap(), pixels);
            assert_eq!(decode_frame_sniffed(&data, 2, 2).unwrap(), pixels);
        }

        #[test]
        fn decode_frame_sniffed_decodes_jpegls_frame() {
            // Round-trip a small frame through the real JPEG-LS backend, then
            // decode it via signature sniffing (no transfer syntax provided).
            let pixels: Vec<u16> = vec![10, 20, 30, 40, 50, 60];
            let mut encoded = Vec::new();
            jpegls::encode(&pixels, 3, 2, &mut encoded).expect("jpegls encode");

            let decoded = decode_frame_sniffed(&encoded, 3, 2).expect("sniffed decode");
            assert_eq!(decoded, pixels);
        }
    }

    #[cfg(feature = "jpegli")]
    mod jpegli_tests {
        use super::*;

        #[test]
        fn sniff_lossless_uses_final_height_and_bounds_inferred_output() {
            let mut opts = jpegli::EncodeOptions::default();
            opts.defer_height = true;
            let words = [1, 2, 3, 4, 5, 65535];
            let mut data = Vec::new();
            jpegli::encode_with_options(&words, 2, 3, &opts, &mut data).unwrap();
            let sof = jpeg_sof_index(&data).unwrap();
            data[sof + 5] = 8;
            let sniffed = sniff_codec(&data).unwrap();
            let image = sniffed.decode(&data, 0, 0).unwrap();
            assert_eq!((image.width(), image.height()), (2, 3));
            assert_eq!(image.data(), words);
            assert!(sniffed.decode(&data, 0, 8).is_err());
            assert!(decode_frame(&data, 0, 0, transfer::JPEG_LOSSLESS).is_err());
            data[sof + 6..sof + 8].copy_from_slice(&8192u16.to_be_bytes());
            let dnl = data.windows(2).position(|v| v == [255, 220]).unwrap();
            data[dnl + 4..dnl + 6].copy_from_slice(&4097u16.to_be_bytes());
            for (w, h) in [(0, 0), (8192, 0), (0, 4097)] {
                assert!(matches!(
                    sniffed.decode(&data, w, h),
                    Err(CodecError::InvalidData(message)) if message.contains("64 MiB")
                ));
            }
        }

        #[test]
        fn codec_by_name_jpegli() {
            let c = codec_by_name("jpegli").expect("jpegli should be available");
            assert_eq!(c.name(), "JPEG Lossless");
        }

        #[test]
        fn codec_for_transfer_syntax_jpegli() {
            let c = codec_for_transfer_syntax(transfer::JPEG_LOSSLESS_FIRST_ORDER)
                .expect("JPEG Lossless transfer syntax should resolve");
            assert_eq!(c.transfer_syntax_uid(), transfer::JPEG_LOSSLESS_FIRST_ORDER);
        }
    }

    #[cfg(feature = "jpeg2k")]
    mod jpeg2k_tests {
        use super::*;

        #[test]
        fn codec_by_name_jpeg2k() {
            let c = codec_by_name("jpeg-2000").expect("jpeg-2000 should be available");
            assert_eq!(c.name(), "JPEG 2000");
            let c2 = codec_by_name("j2k").expect("j2k alias should work");
            assert_eq!(c2.name(), "JPEG 2000");
        }

        #[test]
        fn signed_encoding_is_explicit_and_decodes_by_uid() {
            let words = [0x8000, 0xffff, 0, 0x7fff].repeat(1024);
            let img = crate::GrayImage::from_data(64, 64, words).unwrap();
            let uid = transfer::JPEG_2000_LOSSLESS;
            let default = codec_for_transfer_syntax(uid).unwrap();
            let mut unsigned = Vec::new();
            default.encode(&img, &mut unsigned).unwrap();
            // SOC (2 bytes), then SIZ with Ssiz at offset 40.
            assert_eq!(unsigned[42], 0x0f);
            for name in ["jpeg-2000-signed", "jpeg2000-signed", "J2K-SIGNED"] {
                let codec = codec_by_name(name).unwrap();
                assert_eq!(codec.transfer_syntax_uid(), uid);
                let mut data = Vec::new();
                codec.encode(&img, &mut data).unwrap();
                assert_eq!(data[42], 0x8f);
                assert_eq!(default.decode(&data, 64, 64).unwrap(), img);
                assert_eq!(codec.decode(&unsigned, 64, 64).unwrap(), img);
            }
        }

        #[test]
        fn codec_for_transfer_syntax_jpeg2k() {
            let c = codec_for_transfer_syntax(transfer::JPEG_2000_LOSSLESS)
                .expect("JPEG 2000 transfer syntax should resolve");
            assert_eq!(c.transfer_syntax_uid(), transfer::JPEG_2000_LOSSLESS);
        }

        #[test]
        fn jpeg2k_accepts_only_a_single_required_pad_byte() {
            let pixels: Vec<u16> = (0..64).collect();
            let mut data = Vec::new();
            jpeg2k::encode(&pixels, 8, 8, &jpeg2k::Jpeg2kOptions::default(), &mut data).unwrap();
            // Insert a one-character COM segment before SOT if needed to
            // make the codestream odd without changing the image.
            if data.len() % 2 == 0 {
                let sot = data.windows(2).position(|w| w == [0xff, 0x90]).unwrap();
                data.splice(sot..sot, [0xff, 0x64, 0, 5, 0, 1, b'x']);
            }
            data.push(0);
            assert_eq!(
                decode_frame(&data, 8, 8, transfer::JPEG_2000_LOSSLESS).unwrap(),
                pixels
            );
            *data.last_mut().unwrap() = 0xff;
            assert_eq!(
                decode_frame(&data, 8, 8, transfer::JPEG_2000_LOSSLESS).unwrap(),
                pixels
            );
            data.push(0);
            assert!(decode_frame(&data, 8, 8, transfer::JPEG_2000_LOSSLESS).is_err());
        }

        #[test]
        fn registered_components_survive_frame_dispatch() {
            let pixels: Vec<u16> = (0..64).collect();
            for (ht, general, lossless) in [
                (false, transfer::JPEG_2000, transfer::JPEG_2000_LOSSLESS),
                #[cfg(feature = "htj2k")]
                (true, transfer::HTJ2K, transfer::HTJ2K_LOSSLESS),
            ] {
                let mut opts = jpeg2k::Jpeg2kOptions::default();
                opts.high_throughput = ht;
                opts.component_registration = vec![(0, 0)];
                let mut data = Vec::new();
                jpeg2k::encode(&pixels, 8, 8, &opts, &mut data).unwrap();
                assert_eq!(
                    jpeg2k::component_registration(&data).unwrap(),
                    opts.component_registration
                );
                if data.len() % 2 == 1 {
                    data.push(0);
                }
                assert_eq!(sniff_codec(&data).unwrap().transfer_syntax_uid(), general);
                assert_eq!(decode_frame(&data, 8, 8, lossless).unwrap(), pixels);
                let crg = data.windows(2).position(|w| w == [0xff, 0x63]).unwrap();
                data.splice(crg..crg, [0xff, 0x63, 0, 6, 0, 1, 0, 2]);
                assert!(decode_frame(&data, 8, 8, lossless).is_err());
            }
        }

        #[test]
        fn sniff_jpeg2k_codestream() {
            let signature = b"\0\0\0\x0cjP  \r\n\x87\n";
            assert_eq!(sniff_codec(signature).unwrap().name(), "JPEG 2000");
            assert!(sniff_codec(&signature[..11]).is_none());
            let data = vec![0xFF, 0x4F, 0xFF, 0x51, 0x00, 0x00];
            let c = sniff_codec(&data).expect("should sniff JPEG 2000");
            assert_eq!(c.name(), "JPEG 2000");
        }
    }
}
