//! JPIP referenced pixel data (PS3.5 §8.4, A.6, A.7, A.11 and A.12).
use crate::{
    modality::{invalid, single},
    tag, transfer, Dataset, DicosError, Vr,
};
#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
use std::{num::NonZeroU16, ops::Range};

const URL: crate::Tag = tag::PIXEL_DATA_PROVIDER_URL;

// Check the transport and basic UR encoding without normalizing the target.
// The caller's HTTP client remains responsible for URL and access policy.
fn check_url(url: &str) -> Result<(), DicosError> {
    let bad = || invalid(URL, "expected a JPIP HTTP or HTTPS provider URL");
    let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || authority.is_empty()
        || authority.starts_with(':')
        || authority.contains('@')
        || url.bytes().enumerate().any(|(i, b)| {
            !b.is_ascii_graphic()
                || matches!(
                    b,
                    b'#' | b'\\' | b'"' | b'<' | b'>' | b'{' | b'}' | b'|' | b'^' | b'`'
                )
                || (b == b'%'
                    && !url
                        .as_bytes()
                        .get(i + 1..i + 3)
                        .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit)))
        })
    {
        return Err(bad());
    }
    Ok(())
}

impl Dataset {
    fn check_jpip_storage(&self) -> Result<(), DicosError> {
        for key in [
            tag::PIXEL_DATA,
            tag::FLOAT_PIXEL_DATA,
            tag::DOUBLE_FLOAT_PIXEL_DATA,
            tag::EXTENDED_OFFSET_TABLE,
            tag::EXTENDED_OFFSET_TABLE_LENGTHS,
            tag::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
        ] {
            if self.contains(key) {
                return Err(invalid(
                    key,
                    "inline pixel data or offsets with JPIP reference",
                ));
            }
        }
        if self.contains(tag::NUMBER_OF_FRAMES) {
            let count = single(self, tag::NUMBER_OF_FRAMES, Vr::IS)?;
            if count.len() > 12 || !matches!(count.parse::<i32>(), Ok(1..)) {
                return Err(invalid(
                    tag::NUMBER_OF_FRAMES,
                    "expected a positive JPIP frame count",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn validate_jpip_reference(&self) -> Result<&str, DicosError> {
        self.check_jpip_storage()?;
        let url = single(self, URL, Vr::UR)?;
        check_url(url)?;
        Ok(url)
    }

    /// Set the provider and transfer syntax on an image without inline pixels.
    /// Does not upload, remove or transcode any pixel data.
    pub fn set_jpip_reference(&mut self, uid: &str, url: &str) -> Result<(), DicosError> {
        if !transfer::TransferSyntax::from(uid).is_jpip() {
            return Err(DicosError::UnsupportedTransferSyntax(uid.into()));
        }
        self.check_jpip_storage()?;
        check_url(url)?;
        self.put_string(URL, Vr::UR, url);
        self.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, uid);
        Ok(())
    }

    /// Borrow the HTTP(S) provider URL. Treat URLs from files as untrusted.
    /// This library never contacts a provider.
    pub fn jpip_provider_url(&self) -> Result<&str, DicosError> {
        let syntax = self.transfer_syntax();
        if !syntax.is_jpip() {
            return Err(DicosError::UnsupportedTransferSyntax(syntax.uid().into()));
        }
        self.validate_jpip_reference()
    }

    /// Build the JPIP request for a zero-based frame. Preserve the target and
    /// other query fields, replacing an existing one-based stream selector.
    pub fn jpip_frame_url(&self, index: usize) -> Result<String, DicosError> {
        let url = self.jpip_provider_url()?;
        if index >= self.number_of_frames() as usize {
            return Err(invalid(tag::NUMBER_OF_FRAMES, "JPIP frame out of range"));
        }
        let (base, query) = url.split_once('?').unwrap_or((url, ""));
        let mut result = format!("{base}?");
        for field in query
            .split('&')
            .filter(|s| !s.is_empty() && !s.starts_with("stream="))
        {
            result.push_str(field);
            result.push('&');
        }
        result.push_str(&format!("stream={}", index + 1));
        Ok(result)
    }

    /// Reassemble and decode one full-size JPIP tile stream. Use the CSn
    /// from the response messages, independent of the frame URL selector.
    /// All responses must belong to the same target and include EOR.
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpt_frame(
        &self,
        csn: u64,
        responses: &[&[u8]],
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.decode_jpt_preview(csn, responses, 0, None)
    }

    /// Decode JPIP tile bins at reduced resolution or quality. A contiguous
    /// prefix through the last required packet suffices for reduced tiles.
    /// Layer and reduction limits follow [Self::decode_jpp_preview].
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpt_preview(
        &self,
        csn: u64,
        responses: &[&[u8]],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(&[], reduce, max_layers, |_, opts| {
            jpeg2k::decode_jpt_planar64(csn, responses, opts)
        })
    }

    /// Decode a region in the same coordinates as [Self::decode_jpp_window].
    /// Supply the main header and a contiguous prefix through the last
    /// required packet of each intersecting tile. Fully requested tiles
    /// require complete bins. PPM ordering follows [Self::decode_jpp_frame].
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpt_window(
        &self,
        csn: u64,
        responses: &[&[u8]],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        x: Range<u32>,
        y: Range<u32>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(&[], reduce, max_layers, |_, opts| {
            jpeg2k::decode_jpt_window64(csn, responses, opts, x, y)
        })
    }

    /// Decode a full frame from complete JPIP precinct responses for one
    /// target and wire CSn. Each response must include EOR. Supply all tile
    /// headers and precincts. Multi-tile PPM requires a tile-part length
    /// table unless all records are identical and the tile headers account
    /// for every part. Use SOD markers to separate successive tile-parts
    /// and their PPT index sets.
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpp_frame(
        &self,
        csn: u64,
        responses: &[&[u8]],
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.decode_jpp_preview(csn, responses, 0, None)
    }

    /// Decode the whole image at a requested resolution and quality.
    /// Each reduction omits one finest wavelet level. Its precincts may
    /// be absent. When fewer than all layers are requested, each needed
    /// precinct may end after a contiguous prefix covering those layers.
    /// All main and tile headers, including packed headers, must be complete.
    /// The original dimensions and sample limits are still checked.
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpp_preview(
        &self,
        csn: u64,
        responses: &[&[u8]],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(&[], reduce, max_layers, |_, opts| {
            jpeg2k::decode_jpp_planar64(csn, responses, opts)
        })
    }

    /// Read a half-open window in reduced image coordinates, relative to
    /// the top-left corner. The returned origin is on the absolute reduced
    /// reference grid. Supply headers for intersecting tiles and precincts
    /// needed for synthesis, including any across the window boundary.
    /// Reduction and layer limits follow [Self::decode_jpp_preview].
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpp_window(
        &self,
        csn: u64,
        responses: &[&[u8]],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        x: Range<u32>,
        y: Range<u32>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(&[], reduce, max_layers, |_, opts| {
            jpeg2k::decode_jpp_window64(csn, responses, opts, x, y)
        })
    }

    /// Decode a complete, full-size JP2, JPH or raw codestream supplied by
    /// the caller. Returns native component samples, including signed bit
    /// patterns. JPIP packet and tile data-bin streams require reassembly first.
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpip_frame(&self, data: &[u8]) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.decode_jpip_preview(data, 0, None)
    }

    /// Decode a complete JP2, JPH or raw codestream using the reduction and
    /// quality limits of [Self::decode_jpp_preview].
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpip_preview(
        &self,
        data: &[u8],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(data, reduce, max_layers, jpeg2k::decode_planar64)
    }

    /// Decode a region of a complete JP2, JPH or raw codestream in the
    /// reduced image coordinates of [Self::decode_jpp_window].
    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    pub fn decode_jpip_window(
        &self,
        data: &[u8],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        x: Range<u32>,
        y: Range<u32>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        self.jpip_image(data, reduce, max_layers, |data, opts| {
            jpeg2k::decode_window64(data, opts, x, y)
        })
    }

    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    fn jpip_image(
        &self,
        data: &[u8],
        reduce: u8,
        max_layers: Option<NonZeroU16>,
        decode: impl FnOnce(
            &[u8],
            jpeg2k::DecodeOptions,
        ) -> Result<jpeg2k::PlanarImage<u64>, jpeg2k::error::CodecError>,
    ) -> Result<jpeg2k::PlanarImage<u64>, DicosError> {
        let (n, channels) = self.jpip_layout()?;
        self.jpeg2k_image(data, n, channels, reduce, |data, mut opts| {
            opts.max_layers = max_layers;
            decode(data, opts)
        })
    }

    #[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
    fn jpip_layout(&self) -> Result<(usize, usize), DicosError> {
        self.jpip_provider_url()?;
        let syntax = self.transfer_syntax();
        let ht = matches!(
            syntax.uid(),
            transfer::JPIP_HTJ2K_REFERENCED | transfer::JPIP_HTJ2K_REFERENCED_DEFLATE
        );
        if (ht && !cfg!(feature = "htj2k-decode")) || (!ht && !cfg!(feature = "jpeg2k-decode")) {
            return Err(DicosError::UnsupportedTransferSyntax(syntax.uid().into()));
        }
        let n = usize::from(self.rows().unwrap_or_default())
            * usize::from(self.columns().unwrap_or_default());
        let channels = usize::from(self.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default());
        if n == 0 || !matches!(channels, 1 | 3) || n > (1 << 26) / channels {
            return Err(invalid(
                URL,
                "invalid JPIP image dimensions or sample count",
            ));
        }
        Ok((n, channels))
    }
}

#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
mod session;
#[cfg(any(feature = "jpeg2k-decode", feature = "htj2k-decode"))]
pub use session::{JpipSession, JpipWindow};
