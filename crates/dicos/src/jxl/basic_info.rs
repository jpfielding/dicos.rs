use super::{JpegXlBitDepth, JpegXlProgressiveDecoder, JpegXlToneMapping};
use jxl::api::{JxlBasicInfo, JxlBitDepth};
use jxl_oxide_common::BundleDefault;

/// JPEG XL source properties available before rendering the first frame.
#[derive(Debug)]
pub struct JpegXlBasicInfo {
    /// Width and height before orientation.
    pub encoded_dimensions: (u32, u32),
    /// EXIF orientation in the range 1 through 8.
    pub orientation: u32,
    /// Embedded preview dimensions before orientation, even when skipped.
    pub preview_dimensions: Option<(u32, u32)>,
    /// Source precision of the color channels.
    pub bit_depth: JpegXlBitDepth,
    /// Count of auxiliary planes, including alpha.
    pub extra_channel_count: usize,
    /// Association of the first alpha plane, if present.
    pub alpha_associated: Option<bool>,
    /// True when the codestream stores color in the original profile instead of XYB.
    pub uses_original_profile: bool,
    /// Source luminance and tone mapping parameters.
    pub tone_mapping: JpegXlToneMapping,
}

pub(super) fn info(header: &JxlBasicInfo) -> JpegXlBasicInfo {
    let (w, h) = header.size;
    let (w, h) = if header.orientation.is_transposing() {
        (h, w)
    } else {
        (w, h)
    };
    let mut tone_mapping = JpegXlToneMapping::default_with_context(());
    tone_mapping.intensity_target = header.tone_mapping.intensity_target;
    tone_mapping.min_nits = header.tone_mapping.min_nits;
    tone_mapping.relative_to_max_display = header.tone_mapping.relative_to_max_display;
    tone_mapping.linear_below = header.tone_mapping.linear_below;
    JpegXlBasicInfo {
        encoded_dimensions: (w as u32, h as u32),
        orientation: header.orientation as u32,
        preview_dimensions: header.preview_size.map(|(w, h)| (w as u32, h as u32)),
        bit_depth: match header.bit_depth {
            JxlBitDepth::Int { bits_per_sample } => {
                JpegXlBitDepth::IntegerSample { bits_per_sample }
            }
            JxlBitDepth::Float {
                bits_per_sample,
                exponent_bits_per_sample,
            } => JpegXlBitDepth::FloatSample {
                bits_per_sample,
                exp_bits: exponent_bits_per_sample,
            },
        },
        extra_channel_count: header.extra_channels.len(),
        alpha_associated: header
            .extra_channels
            .iter()
            .find(|ec| ec.ec_type == jxl::api::ExtraChannel::Alpha)
            .map(|ec| ec.alpha_associated),
        uses_original_profile: header.uses_original_profile,
        tone_mapping,
    }
}

impl JpegXlProgressiveDecoder {
    /// Source properties once enough header bytes have arrived, until reset.
    pub fn basic_info(&self) -> Option<JpegXlBasicInfo> {
        self.decoder.basic_info().map(info)
    }
}

// jxl-rs exposes channel types and alpha association, but not channel
// names, sampling shifts or individual bit depths. Read the image header
// from the consumed prefix, which may end partway through a container box.
pub(super) fn extra_info(prefix: &[u8]) -> Option<Vec<super::JpegXlExtraChannel>> {
    use jxl_bitstream::{Bitstream, ContainerParser, ParseEvent};
    use jxl_oxide_common::Bundle;

    let mut raw = Vec::new();
    let bytes = if prefix.starts_with(&[0xff, 0x0a]) {
        prefix
    } else {
        for event in ContainerParser::new().feed_bytes(prefix) {
            if let ParseEvent::Codestream(part) = event.ok()? {
                raw.extend_from_slice(part);
            }
        }
        &raw
    };
    let header = jxl_oxide::ImageHeader::parse(&mut Bitstream::new(bytes), ()).ok()?;
    Some(header.metadata.ec_info)
}
