//! Common T.81 decoder limits and error handling for the JPEG transfer syntaxes.
use crate::CodecError;
use oxiarc_jpeg::{ColorSpace, DecodeOptions, Decoder};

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
) -> Decoder<&[u8]> {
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
    opts.limits.max_output_bytes = (u64::from(w).next_multiple_of(32)
        * u64::from(h).next_multiple_of(32)
        * 2
        * u64::from(components))
    .min(1 << 29);
    Decoder::with_options(crate::jpeg_header::skip_fill(data), opts)
}
