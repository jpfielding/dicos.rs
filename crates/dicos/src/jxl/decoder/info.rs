use super::JpegXlDecoder;
pub use jxl_oxide::{color::ToneMapping as JpegXlToneMapping, HdrType as JpegXlHdrType};

impl JpegXlDecoder {
    /// Original JPEG XL orientation, using the EXIF numbering 1 through 8.
    pub fn orientation(&self) -> u32 {
        self.image.image_header().metadata.orientation
    }

    /// Canvas width and height before applying [Self::orientation].
    pub fn encoded_dimensions(&self) -> (u32, u32) {
        let size = &self.image.image_header().size;
        (size.width, size.height)
    }

    /// Explicit intrinsic display size in encoded orientation, if supplied.
    pub fn intrinsic_dimensions(&self) -> Option<(u32, u32)> {
        self.image
            .image_header()
            .metadata
            .intrinsic_size
            .as_ref()
            .map(|s| (s.width, s.height))
    }

    /// Embedded preview size in encoded orientation, if supplied.
    pub fn preview_dimensions(&self) -> Option<(u32, u32)> {
        self.image
            .image_header()
            .metadata
            .preview
            .as_ref()
            .map(|s| (s.width, s.height))
    }

    /// Source luminance and tone mapping parameters, including codestream defaults.
    pub fn tone_mapping(&self) -> &JpegXlToneMapping {
        &self.image.image_header().metadata.tone_mapping
    }

    /// PQ or HLG transfer function when identified by the decoder.
    pub fn hdr_type(&self) -> Option<JpegXlHdrType> {
        self.image.hdr_type()
    }

    /// Source color declaration before any rendering conversion. For an
    /// embedded profile, use [Self::original_icc] to access its bytes.
    pub fn original_color_encoding(&self) -> &jxl_color::ColourEncoding {
        &self.image.image_header().metadata.colour_encoding
    }

    /// CICP primaries, transfer, matrix and full-range flag for planar colors.
    /// Returns None when the rendered profile has no CICP representation.
    pub fn rendered_cicp(&self) -> Option<[u8; 4]> {
        if self.cmyk {
            return None;
        }
        if let Some(target) = self.raw_transfer_target() {
            return target.cicp();
        }
        self.image.rendered_cicp()
    }
}
