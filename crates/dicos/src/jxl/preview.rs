use super::{invalid, LIMIT};
use crate::{img::Image, CodecError};
use jxl::api::{
    Event, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlPixelFormat, ProfileLevel,
};

/// Render the embedded preview as floating-point RGBA, if present.
/// Stops after the preview, without decoding or validating the main image.
pub fn decode_jpeg_xl_preview(mut data: &[u8]) -> Result<Option<Image<[f32; 4]>>, CodecError> {
    if data.len() > LIMIT {
        return Err(invalid());
    }
    let mut options = JxlDecoderOptions::default();
    options.skip_preview = false;
    options.max_profile_level = ProfileLevel::Main10;
    options.sample_limit = Some(LIMIT / size_of::<f32>());
    let mut decoder = JxlDecoder::new(options);
    let backend = |e| super::backend(Box::new(e));
    if decoder.process(&mut data, None, None).map_err(backend)? != Event::BasicInfo {
        return Err(invalid());
    }
    let info = decoder.basic_info().ok_or_else(invalid)?;
    let Some((width, height)) = info.preview_size else {
        return Ok(None);
    };
    // jxl-rs reports preview_size before applying the orientation transform.
    let (width, height) = if info.orientation.is_transposing() {
        (height, width)
    } else {
        (width, height)
    };
    let stride = width
        .checked_mul(size_of::<[f32; 4]>())
        .ok_or_else(invalid)?;
    if stride == 0 || height == 0 || height > LIMIT / stride {
        return Err(invalid());
    }
    let format = JxlPixelFormat::rgba_f32(info.extra_channels.len());
    decoder.set_pixel_format(format).map_err(backend)?;
    let mut image = Image::new(width as u32, height as u32, [0f32; 4]);
    let mut buffers = [JxlOutputBuffer::new(
        bytemuck::cast_slice_mut(image.data_mut()),
        height,
        stride,
    )];
    loop {
        match decoder
            .process(&mut data, Some(&mut buffers), None)
            .map_err(backend)?
        {
            Event::FrameHeader => (),
            Event::FrameComplete { .. } => return Ok(Some(image)),
            _ => return Err(invalid()),
        }
    }
}
