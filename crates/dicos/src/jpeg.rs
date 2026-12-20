//! Common T.81 encoder metadata, decoder limits and error handling for the JPEG transfer syntaxes.
use crate::CodecError;
use oxiarc_jpeg::{ColorSpace, DecodeOptions, Scale};

pub(crate) fn backend(codec: &'static str) -> impl FnOnce(oxiarc_jpeg::JpegError) -> CodecError {
    move |error| CodecError::Backend {
        codec,
        source: Box::new(error),
    }
}

pub(crate) fn decoder(
    data: &[u8],
    w: u16,
    h: u16,
    components: u8,
    sof: u8,
    output: Option<ColorSpace>,
) -> oxiarc_jpeg::Decoder<&[u8]> {
    oxiarc_jpeg::Decoder::with_options(
        crate::jpeg_header::skip_fill(data),
        decoder_options(w, h, components, sof, output, Scale::FULL),
    )
}

pub(crate) fn decoder_options(
    w: u16,
    h: u16,
    components: u8,
    sof: u8,
    output: Option<ColorSpace>,
    scale: Scale,
) -> DecodeOptions {
    let mut opts = DecodeOptions::strict();
    opts.limits.max_width = u32::from(w);
    opts.limits.max_height = u32::from(h);
    opts.limits.max_pixels = u64::from(w) * u64::from(h);
    opts.raw_components = output.is_none();
    if matches!(sof, 0xc3 | 0xcb) {
        opts.upsampling = oxiarc_jpeg::Upsampling::Box;
    }
    opts.output_color_space = output;
    opts.limits.max_components = components;
    if !matches!(sof, 0xc2 | 0xca) {
        opts.limits.max_scans = u32::from(components);
    }
    // The decoder also applies this limit to its padded DCT plane.
    // JPEG allows up to four 8x8 blocks per axis in a sampling unit.
    // Keep the native plane budget on reductions and allow enlarged IDCT blocks.
    opts.scale = scale;
    let padded =
        |axis: u16| u64::from(axis).next_multiple_of(32) / 8 * u64::from(scale.numerator().max(8));
    opts.limits.max_output_bytes = (padded(w) * padded(h) * 2 * u64::from(components)).min(1 << 29);
    opts
}

#[cfg(any(feature = "color-jpeg", feature = "jpeg-extended"))]
pub(crate) fn encoder<W: std::io::Write>(
    out: W,
    mut options: oxiarc_jpeg::EncodeOptions,
    metadata: Option<&crate::jpeg_markers::Metadata>,
) -> Result<oxiarc_jpeg::Encoder<W>, CodecError> {
    if let Some(density) = metadata.and_then(crate::jpeg_markers::Metadata::density) {
        use oxiarc_jpeg::ColorSpace;
        if !matches!(
            options.jpeg_color_space,
            None | Some(ColorSpace::Luma | ColorSpace::Ycbcr)
        ) {
            return Err(CodecError::InvalidData(
                "JFIF density requires grayscale or YCbCr".into(),
            ));
        }
        options.density = oxiarc_jpeg::Density {
            units: density.unit as u8,
            x: density.x,
            y: density.y,
        };
    }
    let mut encoder = oxiarc_jpeg::Encoder::with_options(out, options);
    if let Some(metadata) = metadata {
        for (code, payload) in metadata.segments() {
            if code == 0xfe {
                encoder.add_comment(payload)
            } else {
                encoder.add_app_segment(code - 0xe0, payload)
            }
            .map_err(backend("JPEG metadata"))?;
        }
    }
    Ok(encoder)
}
