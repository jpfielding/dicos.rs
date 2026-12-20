use super::super::{backend, gain_map::gain_box, gain_math, invalid, JpegXlGainMapBundle};
use super::{CodecError, Image, JpegXlAlphaMode, JpegXlDecoder};
use jxl_color::{ColorEncodingWithProfile, ColorTransform, ColourSpace, NullCms, TransferFunction};
use jxl_oxide_common::BundleDefault;

/// Render a JPEG XL still with its ISO 21496-1 gain map at finite, nonnegative
/// display headroom in stops above SDR white. Returns straight linear RGBA in
/// the map's application primaries. White is 1 and highlights can exceed 1.
///
/// PQ and HLG bases use 203 nits for SDR white. Requires a still with
/// RGB or gray color and profiles representable by JPEG XL color fields.
/// Brotli-wrapped gain maps require `jpeg-xl-compression`.
pub fn decode_jpeg_xl_gain_map(
    data: &[u8],
    headroom_stops: f32,
) -> Result<Image<[f32; 4]>, CodecError> {
    if !headroom_stops.is_finite() || headroom_stops < 0. {
        return Err(CodecError::InvalidData("invalid display headroom".into()));
    }
    let item = gain_box(data)?
        .ok_or_else(|| CodecError::InvalidData("missing JPEG XL gain map".into()))?;
    #[cfg(feature = "jpeg-xl-compression")]
    let (_, payload) = item.decoded(super::super::LIMIT)?;
    #[cfg(not(feature = "jpeg-xl-compression"))]
    let payload = {
        if item.kind == *b"brob" {
            return Err(CodecError::Unsupported(
                "compressed gain map requires jpeg-xl-compression".into(),
            ));
        }
        std::borrow::Cow::Borrowed(item.payload)
    };
    let bundle = JpegXlGainMapBundle::parse(payload.as_ref())?;
    let params = bundle.iso_metadata()?.to_floats();
    let base = JpegXlDecoder::new(data)?;
    let map = JpegXlDecoder::new(bundle.codestream)?;
    if base.frame_count() != 1
        || map.frame_count() != 1
        || !map.extra_channels().is_empty()
        || map.cmyk
        || base.cmyk
    {
        return Err(CodecError::Unsupported(
            "unsupported JPEG XL gain map layout".into(),
        ));
    }
    let metadata = &base.image.image_header().metadata;
    let (mut source, mut target) =
        super::gain_icc::resolve(&base, &bundle, params.use_base_color_space)?;
    target.tf = TransferFunction::Linear;
    let gray = source.colour_space == ColourSpace::Grey;
    if !matches!(source.colour_space, ColourSpace::Rgb | ColourSpace::Grey)
        || !matches!(target.colour_space, ColourSpace::Rgb | ColourSpace::Grey)
    {
        return Err(invalid());
    }
    let mut output = base.rgba_frame_with_alpha(0, JpegXlAlphaMode::Straight)?;

    if source.is_hdr() {
        super::gain_hdr::linearize(&mut output, &source, metadata.tone_mapping.intensity_target)?;
        source.tf = TransferFunction::Linear;
    }
    // Only convert primaries and transfer here. jxl-color otherwise tone
    // maps peaks above 255 nits before the gain samples can be applied.
    let tone = jxl_color::ToneMapping::default_with_context(());
    let transform = ColorTransform::new(
        &ColorEncodingWithProfile::new(source),
        &ColorEncodingWithProfile::new(target),
        &metadata.opsin_inverse_matrix,
        &tone,
        &NullCms,
    )
    .map_err(|e| backend(Box::new(e)))?;

    for pixels in output.data_mut().chunks_mut(1024) {
        let mut planes = [[0.; 1024]; 3];
        for (c, plane) in planes.iter_mut().enumerate().take(if gray { 1 } else { 3 }) {
            for (v, p) in plane.iter_mut().zip(pixels.iter()) {
                *v = p[c];
            }
        }
        let mut slices = planes.each_mut().map(|p| &mut p[..pixels.len()]);
        let n = transform
            .run(&mut slices)
            .map_err(|e| backend(Box::new(e)))?;
        if !matches!(n, 1 | 3) {
            return Err(invalid());
        }
        for (i, p) in pixels.iter_mut().enumerate() {
            for c in 0..3 {
                p[c] = planes[c % n][i];
            }
        }
    }
    gain_math::apply(&mut output, &map.rgba_frame(0)?, &bundle, headroom_stops)?;
    Ok(output)
}
