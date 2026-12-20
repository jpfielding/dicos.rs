//! Color profile access for the reference decoder.
use super::{JpegXlFrameIndex, JpegXlProgressiveDecoder};
use jxl::api::{JxlColorProfile, JxlDecoder};
use std::borrow::Cow;

fn original(decoder: &JxlDecoder) -> Option<&[u8]> {
    match decoder.embedded_color_profile()? {
        JxlColorProfile::Icc(bytes) => Some(bytes),
        JxlColorProfile::Simple(_) => None,
    }
}

fn rendered(decoder: &JxlDecoder) -> Option<Cow<'_, [u8]>> {
    Some(match decoder.output_color_profile()?.try_as_icc()? {
        Cow::Borrowed(bytes) => Cow::Borrowed(bytes),
        Cow::Owned(bytes) => Cow::Owned(bytes),
    })
}

impl JpegXlProgressiveDecoder {
    /// Original embedded ICC bytes once available. Enumerated colors return None.
    pub fn original_icc(&self) -> Option<&[u8]> {
        original(&self.decoder)
    }

    /// The reference decoder's output profile, synthesized for enumerated colors.
    /// Returns None before configuration or if no ICC representation is available.
    pub fn rendered_icc(&self) -> Option<Cow<'_, [u8]>> {
        rendered(&self.decoder)
    }
}

impl JpegXlFrameIndex<'_> {
    /// Original embedded ICC bytes. Enumerated colors return None.
    pub fn original_icc(&self) -> Option<&[u8]> {
        original(&self.decoder)
    }

    /// The reference decoder's output profile, synthesized for enumerated colors.
    /// Returns None if no ICC representation is available.
    pub fn rendered_icc(&self) -> Option<Cow<'_, [u8]>> {
        rendered(&self.decoder)
    }
}
