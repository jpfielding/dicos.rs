//! Optional standalone presentation using the JPEG XL project's Rust decoder.
use super::{invalid, JpegXlAlphaMode, LIMIT};
use crate::{img::Image, CodecError};
use jxl::api::{
    Event, JxlColorType, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlPixelFormat,
    ProfileLevel,
};

pub(super) fn animation(decoder: &JxlDecoder) -> Option<super::JpegXlAnimation> {
    let timing = decoder.basic_info()?.animation.as_ref()?;
    Some(super::JpegXlAnimation {
        ticks_per_second_numerator: timing.tps_numerator,
        ticks_per_second_denominator: timing.tps_denominator,
        loop_count: timing.num_loops,
    })
}

// Keep reference color conversion and unaffected channels. Only use raw
// Modular replay when it recognizes the frame sequence and its grids.
pub(super) fn repair_decoder(data: &[u8], decoder: &JxlDecoder) -> Option<super::JpegXlDecoder> {
    replay_decoder(data, decoder, false)
}

fn replay_decoder(data: &[u8], decoder: &JxlDecoder, prefix: bool) -> Option<super::JpegXlDecoder> {
    let info = decoder.basic_info()?;
    // Still images can also use hidden patch references.
    // Even integer inputs can exceed one after additive blending.
    let primary = super::JpegXlDecoder::for_reference(data, prefix).ok()?;
    let (w, h) = primary.dimensions();
    (info.size == (w as usize, h as usize)
        && info.extra_channels.len() == primary.extra_channels().len())
    .then_some(primary)
}

// jxl-rs 0.8 validates the display buffer against a hidden reference's
// dimensions. Keep all unrelated errors, including malformed inputs.
pub(super) fn oversized(
    error: CodecError,
    primary: Option<&super::JpegXlDecoder>,
    index: usize,
) -> Result<&super::JpegXlDecoder, CodecError> {
    if let CodecError::Backend { source, .. } = &error {
        if let Some(jxl::error::Error::InvalidOutputBufferSize(_, _, width, height, ..)) =
            source.downcast_ref::<jxl::error::Error>()
        {
            if let Some(decoder) =
                primary.filter(|d| d.oversized_reference_before(index, (*width, *height)))
            {
                return Ok(decoder);
            }
        }
    }
    Err(error)
}

pub(super) fn repair(
    primary: Option<&super::JpegXlDecoder>,
    index: usize,
    channel: Option<usize>,
    all_extras: bool,
    // Extra-plane index and RGBA lane respectively. Alpha can feed both.
    copy: impl FnMut(Option<usize>, Option<usize>, &[f32]),
) -> Result<(), CodecError> {
    repair_output(
        primary,
        index,
        channel,
        all_extras,
        (JpegXlAlphaMode::AsEncoded, true),
        false,
        copy,
    )
}

fn repair_output(
    primary: Option<&super::JpegXlDecoder>,
    index: usize,
    channel: Option<usize>,
    all_extras: bool,
    (mode, render_spots): (JpegXlAlphaMode, bool),
    complete: bool,
    mut copy: impl FnMut(Option<usize>, Option<usize>, &[f32]),
) -> Result<(), CodecError> {
    let Some(primary) = primary else {
        return Ok(());
    };
    let (color, mut affected) = if complete {
        (true, (0..primary.extra_channels().len()).collect())
    } else if let Some(correction) = primary.corrections(index..=index).pop() {
        (correction.color, correction.extras)
    } else {
        return Ok(());
    };
    let alpha = primary.extra_channels().iter().position(|ec| ec.is_alpha());
    let convert = mode.conversion(primary.alpha_associated());
    // A repaired alpha also invalidates RGB already converted by jxl-rs.
    let color = color || (convert.is_some() && alpha.is_some_and(|a| affected.contains(&a)));
    let spots = render_spots
        && !all_extras
        && channel.is_none()
        && primary.extra_channels().iter().enumerate().any(|(c, ec)| {
            matches!(ec.ty, super::JpegXlExtraChannelType::SpotColour { .. })
                && (color || affected.contains(&c))
        });
    affected.retain(|&c| all_extras || channel.or(alpha) == Some(c));
    let color = channel.is_none() && (color || spots);
    if !color && affected.is_empty() {
        return Ok(());
    }
    let mut planes = primary.replay_planes(index)?;
    let first = planes
        .len()
        .checked_sub(primary.extra_channels().len())
        .ok_or_else(invalid)?;
    // Composite inks before alpha conversion, matching jxl-rs.
    if spots && first == 3 {
        let (rgb, extras) = planes.split_at_mut(first);
        for (ec, plane) in primary.extra_channels().iter().zip(extras) {
            if let super::JpegXlExtraChannelType::SpotColour {
                red,
                green,
                blue,
                solidity,
            } = ec.ty
            {
                for (out, ink) in rgb.iter_mut().zip([red, green, blue]) {
                    for (v, &sample) in out.data_mut().iter_mut().zip(plane.data()) {
                        let mix = sample * solidity;
                        *v = *v * (1. - mix) + mix * ink;
                    }
                }
            }
        }
    }
    if color && matches!(first, 1 | 3) {
        if let (Some(scale), Some(a)) = (convert, alpha) {
            let (rgb, extras) = planes.split_at_mut(first);
            for plane in rgb {
                for (v, &a) in plane.data_mut().iter_mut().zip(extras[a].data()) {
                    *v *= scale(a);
                }
            }
        }
        for lane in 0..3 {
            copy(None, Some(lane), planes[lane % first].data());
        }
    }
    for c in affected {
        copy(
            Some(c),
            (Some(c) == alpha).then_some(3),
            planes[first + c].data(),
        );
    }
    Ok(())
}

pub(super) fn repair_progressive(
    data: &[u8],
    decoder: &JxlDecoder,
    index: usize,
    output: (JpegXlAlphaMode, bool),
    expected: Option<(usize, usize)>,
    pixels: &mut [[f32; 4]],
    (selection, extras): (Option<&[usize]>, &mut [Image<f32>]),
) -> Result<(), CodecError> {
    let primary = replay_decoder(data, decoder, true);
    if let Some(size) = expected {
        if !primary
            .as_ref()
            .is_some_and(|d| d.oversized_reference_before(index, size))
        {
            return Err(invalid());
        }
        pixels.fill([0., 0., 0., 1.]);
    }
    repair_output(
        primary.as_ref(),
        index,
        None,
        !extras.is_empty(),
        output,
        expected.is_some(),
        |channel, lane, values| {
            let position = channel.and_then(|i| match selection {
                Some(indices) => indices.binary_search(&i).ok(),
                None => Some(i),
            });
            if let Some(plane) = position.and_then(|i| extras.get_mut(i)) {
                plane.data_mut().copy_from_slice(values);
            }
            if let Some(lane) = lane {
                copy_lane(lane, pixels, values);
            }
        },
    )
}

pub(super) fn copy_lane(lane: usize, pixels: &mut [[f32; 4]], values: &[f32]) {
    for (pixel, &a) in pixels.iter_mut().zip(values) {
        pixel[lane] = a;
    }
}

/// Decode a zero-based visible frame as oriented, coalesced RGBA using jxl-rs.
/// Use this alternative for full-canvas animations mixing replacement and
/// other blend operations. Color and alpha follow the backend's default output
/// profile and source alpha association. To correct clamped multiplication,
/// the primary decoder also inspects the complete animation. If it cannot
/// parse the stream, the reference output is retained.
pub fn decode_jpeg_xl_rgba(data: &[u8], index: usize) -> Result<Image<[f32; 4]>, CodecError> {
    decode(data, index, None, false).map(|(image, _)| image)
}

/// Decode one coalesced, full-resolution extra plane using jxl-rs. Frame
/// and channel indices are zero-based. The channel counts only extras,
/// in codestream order. For complete Modular animations, the primary
/// decoder can replay clamped multiplication and later dependent blends.
/// A failed probe leaves the reference output unchanged.
pub fn decode_jpeg_xl_extra_channel(
    data: &[u8],
    index: usize,
    channel: usize,
) -> Result<Image<f32>, CodecError> {
    decode(data, index, Some(channel), false).map(|(image, _)| image)
}

/// Decode an oriented, coalesced RGBA frame and every extra plane.
/// See [decode_jpeg_xl_extra_channel] for supplemental Modular replay.
/// Use this for additive animations with a subsampled alpha plane one
/// sample wide or tall.
/// Extra planes retain codestream order, including alpha if present. Spot
/// colors stay separate from the RGBA image. The frame index is zero-based.
pub fn decode_jpeg_xl_frame(data: &[u8], index: usize) -> Result<JpegXlFrame, CodecError> {
    let (rgba, extras) = decode(data, index, None, true)?;
    Ok(JpegXlFrame { rgba, extras })
}

/// Decode a nonempty, zero-based range of visible frames.
/// Earlier frames are processed for blending, without retaining their output.
/// Each frame has the same channel semantics as [decode_jpeg_xl_frame].
/// Returns an error if the range exceeds the animation or the combined
/// returned images and their descriptors would exceed 512 MiB.
/// Supplemental blending corrections may inspect frames beyond the range.
pub fn decode_jpeg_xl_frames(
    data: &[u8],
    range: std::ops::Range<usize>,
) -> Result<Vec<JpegXlFrame>, CodecError> {
    frame_range(data, range, None)
}

/// Decode a nonempty range of visible frames with selected extra planes.
/// Channel indices are zero-based and must be strictly increasing. The
/// returned planes follow that order. An empty selection keeps spot inks
/// separate and still includes alpha in RGBA. The combined 512 MiB output
/// limit counts only RGBA, selected planes and their descriptors. Blending
/// and Modular replay can still require unselected channels internally.
pub fn decode_jpeg_xl_frames_with_selected_extra_channels(
    data: &[u8],
    range: std::ops::Range<usize>,
    indices: &[usize],
) -> Result<Vec<JpegXlFrame>, CodecError> {
    frame_range(data, range, Some(indices))
}

pub(super) fn validate_selection(
    indices: &[usize],
    count: Option<usize>,
) -> Result<(), CodecError> {
    if indices.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(CodecError::InvalidData(
            "JPEG XL extra channel indices must be strictly increasing".into(),
        ));
    }
    if indices
        .last()
        .zip(count)
        .is_some_and(|(&last, n)| last >= n)
    {
        return Err(CodecError::InvalidData(
            "JPEG XL extra channel index out of range".into(),
        ));
    }
    Ok(())
}

pub(super) fn output_format(
    count: usize,
    selection: Option<&[usize]>,
    w: usize,
    h: usize,
) -> Result<(JxlPixelFormat, usize), CodecError> {
    let mut format = JxlPixelFormat::rgba_f32(count);
    let selected = if let Some(indices) = selection {
        for &index in indices {
            *format.extra_channel_format.get_mut(index).ok_or_else(|| {
                CodecError::InvalidData("JPEG XL extra channel index out of range".into())
            })? = format.color_data_format;
        }
        indices.len()
    } else {
        format.extra_channel_format.fill(format.color_data_format);
        count
    };
    if w == 0 || h == 0 || selected + 4 > LIMIT / size_of::<f32>() / w / h {
        return Err(CodecError::InvalidData(
            "JPEG XL canvas and extra channels exceed size limit".into(),
        ));
    }
    Ok((format, selected))
}

#[test]
fn only_requested_extra_planes_count_toward_output_limit() {
    // Exactly 512 MiB for RGBA and four extra float planes.
    let indices = [0, 2, 5, 7];
    let (format, planes) = output_format(8, Some(&indices), 4096, 4096).unwrap();
    assert_eq!(planes, 4);
    for (i, channel) in format.extra_channel_format.iter().enumerate() {
        assert_eq!(channel.is_some(), indices.contains(&i));
    }
    assert!(output_format(8, None, 4096, 4096).is_err());
    assert!(output_format(8, Some(&indices), 4096, 4097).is_err());
}

fn frame_range(
    mut data: &[u8],
    range: std::ops::Range<usize>,
    selection: Option<&[usize]>,
) -> Result<Vec<JpegXlFrame>, CodecError> {
    if range.is_empty() {
        return Err(invalid());
    }
    let original = data;
    let mut decoder = prepare_header(&mut data, true)?;
    let info = decoder.basic_info().ok_or_else(invalid)?;
    let (width, height) = info.size;
    let source_count = info.extra_channels.len();
    let all;
    let indices = if let Some(indices) = selection {
        validate_selection(indices, Some(source_count))?;
        indices
    } else {
        all = (0..source_count).collect::<Vec<_>>();
        &all
    };
    let (format, count) = output_format(source_count, Some(indices), width, height)?;
    decoder
        .set_pixel_format(format)
        .map_err(|e| super::backend(Box::new(e)))?;
    // output_format checked the combined pixel storage for a single frame.
    let bytes = width * height * (4 + count) * size_of::<f32>()
        + size_of::<JpegXlFrame>()
        + count * size_of::<Image<f32>>();
    if range.len() > LIMIT / bytes {
        return Err(invalid());
    }
    let primary = repair_decoder(original, &decoder);
    let mut frames = Vec::new();
    let mut skip = range.start;
    for i in range.clone() {
        let ((rgba, extras), more) =
            match read_frame(&mut decoder, &mut data, skip, (width, height, count)) {
                Ok(frame) => frame,
                Err(error) => {
                    let primary = oversized(error, primary.as_ref(), i)?;
                    if range.end > primary.frame_count() {
                        return Err(invalid());
                    }
                    frames.clear();
                    let targets = primary.raw_targets(range)?;
                    primary.replay_targets(&targets, |_, planes| {
                        frames.push(replayed_frame(primary, planes, Some(indices)));
                    })?;
                    return Ok(frames);
                }
            };
        if !more && i + 1 < range.end {
            return Err(invalid());
        }
        frames.push(JpegXlFrame { rgba, extras });
        skip = 0;
    }
    if let Some(primary) = primary {
        let corrections = primary.corrections(range.start..=range.end - 1);
        if !corrections.is_empty() {
            let targets: Vec<_> = corrections.iter().map(|c| c.raw).collect();
            let alpha = primary.extra_channels().iter().position(|ec| ec.is_alpha());
            primary.replay_targets(&targets, |n, planes| {
                let c = &corrections[n];
                let frame = &mut frames[c.visible - range.start];
                let colors = planes.len() - source_count;
                if c.color {
                    for lane in 0..3 {
                        copy_lane(lane, frame.rgba.data_mut(), planes[lane % colors].data());
                    }
                }
                for &i in &c.extras {
                    let samples = planes[colors + i].data();
                    if let Ok(position) = indices.binary_search(&i) {
                        frame.extras[position].data_mut().copy_from_slice(samples);
                    }
                    if Some(i) == alpha {
                        copy_lane(3, frame.rgba.data_mut(), samples);
                    }
                }
            })?;
        }
    }
    Ok(frames)
}

// Keep uncomposited planes reusable across RGBA and separate-channel reads.
pub(super) fn replayed_frame(
    primary: &super::JpegXlDecoder,
    planes: &[Image<f32>],
    selection: Option<&[usize]>,
) -> JpegXlFrame {
    let (width, height) = primary.dimensions();
    let colors = planes.len() - primary.extra_channels().len();
    let extras = &planes[colors..];
    let mut rgba = Image::new(width, height, [0., 0., 0., 1.]);
    for lane in 0..3 {
        copy_lane(lane, rgba.data_mut(), planes[lane % colors].data());
    }
    if let Some(a) = primary.extra_channels().iter().position(|ec| ec.is_alpha()) {
        copy_lane(3, rgba.data_mut(), extras[a].data());
    }
    if selection.is_none() && colors == 3 {
        primary.apply_spots(extras, &mut rgba);
    }
    JpegXlFrame {
        rgba,
        extras: selection
            .unwrap_or_default()
            .iter()
            .map(|&c| extras[c].clone())
            .collect(),
    }
}

/// Coalesced output from the JPEG XL reference decoder.
#[derive(Debug)]
pub struct JpegXlFrame {
    pub rgba: Image<[f32; 4]>,
    pub extras: Vec<Image<f32>>,
}

/// Render a visible frame directly into caller storage. Stride is in RGBA
/// pixels, including padding. Returns the oriented width and height. Padding
/// is untouched. On a decoding error the buffer may contain earlier frames.
pub fn decode_jpeg_xl_rgba_into(
    data: &[u8],
    index: usize,
    pixels: &mut [[f32; 4]],
    stride: usize,
) -> Result<(u32, u32), CodecError> {
    decode_into(data, index, None, pixels, stride)
}

/// Render one zero-based extra channel directly into caller storage. Stride
/// is in samples. See [decode_jpeg_xl_rgba_into] for output and error behavior.
pub fn decode_jpeg_xl_extra_channel_into(
    data: &[u8],
    index: usize,
    channel: usize,
    pixels: &mut [f32],
    stride: usize,
) -> Result<(u32, u32), CodecError> {
    decode_into(data, index, Some(channel), pixels, stride)
}

fn decode_into<T: bytemuck::Pod>(
    mut data: &[u8],
    index: usize,
    channel: Option<usize>,
    pixels: &mut [T],
    stride: usize,
) -> Result<(u32, u32), CodecError> {
    let original = data;
    let (mut decoder, width, height, _) =
        prepare::<T>(&mut data, channel, false, JxlColorType::Rgba)?;
    let required = stride
        .checked_mul(height - 1)
        .and_then(|n| n.checked_add(width))
        .ok_or_else(invalid)?;
    if stride < width || pixels.len() < required {
        return Err(CodecError::InvalidData(
            "JPEG XL output stride or buffer too small".into(),
        ));
    }
    let byte_stride = stride.checked_mul(size_of::<T>()).ok_or_else(invalid)?;
    let output = JxlOutputBuffer::new_with_stride(
        bytemuck::cast_slice_mut(pixels),
        height,
        width * size_of::<T>(),
        byte_stride,
    );
    let result = render(&mut decoder, &mut data, index, &mut [output]);
    let primary = repair_decoder(original, &decoder);
    let complete = result.is_err();
    if let Err(error) = result {
        oversized(error, primary.as_ref(), index)?;
        if channel.is_none() {
            for row in pixels.chunks_mut(stride).take(height) {
                bytemuck::cast_slice_mut::<T, [f32; 4]>(&mut row[..width]).fill([0., 0., 0., 1.]);
            }
        }
    }
    repair_output(
        primary.as_ref(),
        index,
        channel,
        false,
        (JpegXlAlphaMode::AsEncoded, true),
        complete,
        |_, lane, v| {
            for (row, src) in pixels.chunks_mut(stride).zip(v.chunks_exact(width)) {
                if channel.is_some() {
                    bytemuck::cast_slice_mut::<T, f32>(&mut row[..width]).copy_from_slice(src);
                } else if let Some(lane) = lane {
                    copy_lane(lane, bytemuck::cast_slice_mut(&mut row[..width]), src);
                }
            }
        },
    )?;
    Ok((width as u32, height as u32))
}

pub(super) fn prepare_header(
    data: &mut &[u8],
    separate_spots: bool,
) -> Result<JxlDecoder, CodecError> {
    if data.len() > LIMIT {
        return Err(invalid());
    }
    let mut options = JxlDecoderOptions::default();
    if separate_spots {
        options.render_spot_colors = false;
    }
    options.max_profile_level = ProfileLevel::Main10;
    options.sample_limit = Some(LIMIT / size_of::<f32>());
    let mut decoder = JxlDecoder::new(options);
    let backend = |e| super::backend(Box::new(e));
    if decoder.process(data, None, None).map_err(backend)? != Event::BasicInfo {
        return Err(invalid());
    }
    Ok(decoder)
}

pub(super) fn prepare<T>(
    data: &mut &[u8],
    channel: Option<usize>,
    all_extras: bool,
    color_type: JxlColorType,
) -> Result<(JxlDecoder, usize, usize, usize), CodecError> {
    let mut decoder = prepare_header(data, all_extras)?;
    let backend = |e| super::backend(Box::new(e));
    let info = decoder.basic_info().ok_or_else(invalid)?;
    let (width, height) = info.size;
    let stride = width.checked_mul(size_of::<T>()).ok_or_else(invalid)?;
    let count = if all_extras {
        info.extra_channels.len()
    } else {
        0
    };
    let extra_stride = width.checked_mul(size_of::<f32>()).ok_or_else(invalid)?;
    let row = count
        .checked_mul(extra_stride)
        .and_then(|v| stride.checked_add(v))
        .ok_or_else(invalid)?;
    if stride == 0 || height == 0 || height > LIMIT / row {
        return Err(invalid());
    }
    let mut format = JxlPixelFormat::rgba_f32(info.extra_channels.len());
    format.color_type = color_type;
    if all_extras {
        format.extra_channel_format.fill(format.color_data_format);
    }
    if let Some(index) = channel {
        *format
            .extra_channel_format
            .get_mut(index)
            .ok_or_else(invalid)? = format.color_data_format.take();
    }
    decoder.set_pixel_format(format).map_err(backend)?;
    Ok((decoder, width, height, count))
}

pub(super) fn hdr_planes(
    mut data: &[u8],
    index: usize,
    target: &jxl_color::EnumColourEncoding,
) -> Result<Vec<Image<f32>>, CodecError> {
    use jxl::api::{
        JxlColorEncoding, JxlColorProfile, JxlPrimaries, JxlTransferFunction, JxlWhitePoint,
    };
    use jxl_color::{ColourSpace, Primaries, TransferFunction, WhitePoint};
    let gray = target.colour_space == ColourSpace::Grey;
    let (mut decoder, width, height, count) = if gray {
        prepare::<f32>(&mut data, None, true, JxlColorType::Grayscale)?
    } else {
        prepare::<[f32; 3]>(&mut data, None, true, JxlColorType::Rgb)?
    };
    // jxl-rs may choose an sRGB fallback. Never return those samples
    // under the source HDR profile.
    let matches = match decoder.output_color_profile() {
        Some(JxlColorProfile::Simple(JxlColorEncoding::GrayscaleColorSpace {
            white_point: JxlWhitePoint::D65,
            transfer_function,
            ..
        })) => {
            gray && matches!(
                (transfer_function, target.tf),
                (JxlTransferFunction::HLG, TransferFunction::Hlg)
                    | (JxlTransferFunction::PQ, TransferFunction::Pq)
            )
        }
        Some(JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace {
            white_point: JxlWhitePoint::D65,
            primaries: JxlPrimaries::BT2100,
            transfer_function: JxlTransferFunction::PQ,
            ..
        })) => {
            target.colour_space == ColourSpace::Rgb
                && target.primaries == Primaries::Bt2100
                && target.tf == TransferFunction::Pq
        }
        _ => false,
    };
    if target.white_point != WhitePoint::D65 || !matches {
        return Err(CodecError::Unsupported(
            "JPEG XL reference output does not match HDR target".into(),
        ));
    }
    // During RGB deinterleaving both the packed and planar samples are live.
    let plane_bytes = width * height * size_of::<f32>() + size_of::<Image<f32>>();
    if count + if gray { 1 } else { 6 } > LIMIT / plane_bytes {
        return Err(invalid());
    }
    let dims = (width, height, count);
    if gray {
        let ((gray, mut extras), _) = read_frame::<f32>(&mut decoder, &mut data, index, dims)?;
        extras.insert(0, gray);
        return Ok(extras);
    }
    let ((rgb, extras), _) = read_frame::<[f32; 3]>(&mut decoder, &mut data, index, dims)?;
    let mut planes = Vec::with_capacity(count + 3);
    for c in 0..3 {
        let values = rgb.data().iter().map(|pixel| pixel[c]).collect();
        planes.push(Image::from_data(rgb.width(), rgb.height(), values).ok_or_else(invalid)?);
    }
    planes.extend(extras);
    Ok(planes)
}

type FramePlanes<T> = (Image<T>, Vec<Image<f32>>);

fn decode<T: bytemuck::Pod>(
    mut data: &[u8],
    index: usize,
    channel: Option<usize>,
    all_extras: bool,
) -> Result<FramePlanes<T>, CodecError> {
    let original = data;
    let (mut decoder, width, height, count) =
        prepare::<T>(&mut data, channel, all_extras, JxlColorType::Rgba)?;
    let result = read_frame(&mut decoder, &mut data, index, (width, height, count));
    let primary = repair_decoder(original, &decoder);
    let complete = result.is_err();
    let mut planes = match result {
        Ok((planes, _)) => planes,
        Err(error) => {
            oversized(error, primary.as_ref(), index)?;
            let mut fill = T::zeroed();
            if channel.is_none() {
                bytemuck::cast_mut::<T, [f32; 4]>(&mut fill)[3] = 1.;
            }
            (
                Image::new(width as u32, height as u32, fill),
                (0..count)
                    .map(|_| Image::new(width as u32, height as u32, 0.))
                    .collect(),
            )
        }
    };
    repair_output(
        primary.as_ref(),
        index,
        channel,
        all_extras,
        (JpegXlAlphaMode::AsEncoded, true),
        complete,
        |c, lane, v| {
            if channel.is_some() {
                bytemuck::cast_slice_mut::<T, f32>(planes.0.data_mut()).copy_from_slice(v);
            } else {
                if let Some(lane) = lane {
                    copy_lane(lane, bytemuck::cast_slice_mut(planes.0.data_mut()), v);
                }
                if let Some(c) = c.filter(|_| all_extras) {
                    planes.1[c].data_mut().copy_from_slice(v);
                }
            }
        },
    )?;
    Ok(planes)
}

pub(super) fn read_frame<T: bytemuck::Pod>(
    decoder: &mut JxlDecoder,
    data: &mut &[u8],
    index: usize,
    (width, height, count): (usize, usize, usize),
) -> Result<(FramePlanes<T>, bool), CodecError> {
    let stride = width * size_of::<T>();
    let extra_stride = width * size_of::<f32>();
    let mut pixels = Image::new(width as u32, height as u32, T::zeroed());
    let mut extras: Vec<_> = (0..count)
        .map(|_| Image::new(width as u32, height as u32, 0f32))
        .collect();
    let mut buffers = vec![JxlOutputBuffer::new(
        bytemuck::cast_slice_mut(pixels.data_mut()),
        height,
        stride,
    )];
    buffers.extend(extras.iter_mut().map(|plane| {
        JxlOutputBuffer::new(
            bytemuck::cast_slice_mut(plane.data_mut()),
            height,
            extra_stride,
        )
    }));
    let more = render(decoder, data, index, &mut buffers)?;
    Ok(((pixels, extras), more))
}

pub(super) fn render(
    decoder: &mut JxlDecoder,
    data: &mut &[u8],
    mut index: usize,
    buffers: &mut [JxlOutputBuffer<'_>],
) -> Result<bool, CodecError> {
    let backend = |e| super::backend(Box::new(e));
    loop {
        match decoder
            .process(data, Some(buffers), None)
            .map_err(backend)?
        {
            Event::FrameHeader => (),
            Event::FrameComplete { has_more_frames } if index == 0 => return Ok(has_more_frames),
            Event::FrameComplete {
                has_more_frames: true,
            } => index -= 1,
            _ => return Err(invalid()),
        }
    }
}

#[cfg(all(test, feature = "jpeg-xl-encode"))]
#[test]
fn hdr_planes_verify_profile_and_preserve_extra_order() {
    use jxl_color::{EnumColourEncoding, RenderingIntent, TransferFunction};
    let intent = RenderingIntent::Relative;
    let rgb = EnumColourEncoding::bt2100_pq(intent);
    let mut gray = EnumColourEncoding::gray_srgb(intent);
    gray.tf = TransferFunction::Pq;
    let writer = super::JpegXlPerceptual::new(98)
        .unwrap()
        .with_pq(1000.)
        .unwrap();
    let rgba =
        Image::from_data(17, 9, (0..17 * 9).map(|i| [520, 640, 405, i * 5]).collect()).unwrap();
    let bytes = writer.encode(&rgba, 10).unwrap();
    let planes = hdr_planes(&bytes, 0, &rgb).unwrap();
    assert_eq!(planes.len(), 4);
    let reference = decode_jpeg_xl_rgba(&bytes, 0).unwrap();
    for (i, pixel) in reference.data().iter().enumerate() {
        for (plane, &sample) in planes.iter().zip(pixel) {
            assert_eq!(plane.data()[i], sample);
        }
    }
    assert!(hdr_planes(&bytes, 0, &gray).is_err());
    assert!(hdr_planes(&bytes, 0, &EnumColourEncoding::display_p3_pq(intent)).is_err());
    let bytes = writer.encode(&Image::new(17, 9, [530]), 10).unwrap();
    assert_eq!(hdr_planes(&bytes, 0, &gray).unwrap().len(), 1);
    gray.tf = TransferFunction::Hlg;
    assert!(hdr_planes(&bytes, 0, &gray).is_err());
}
