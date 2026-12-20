//! jxl-frame 0.13 uses the color mode to read every source field.
//! Adapt only the decoder input. Original sources drive canvas replay.
use super::super::invalid;
use super::{normalize, CodecError, JxlImage, LIMIT};
use jxl_oxide::frame::BlendMode::Replace;

type Parsed = (JxlImage, Vec<Vec<jxl_frame::header::BlendingInfo>>);

pub(super) fn read(data: &[u8], prefix: bool) -> Result<Parsed, CodecError> {
    if data.len() <= LIMIT && super::preview_header::present(data) {
        if let Some((bytes, _)) = adapt(data, |stream| {
            Ok(super::preview_header::normalize(stream).map(|v| (v, vec![])))
        })? {
            return read_frames(&bytes, prefix);
        }
    }
    read_frames(data, prefix)
}

fn read_frames(data: &[u8], prefix: bool) -> Result<Parsed, CodecError> {
    let read_image = |bytes: &[u8]| super::super::read_image_inner(bytes, prefix);
    // A misplaced field can either fail parsing or silently change the
    // duration, source or mode of subsequent channels.
    let original = read_image(data);
    if let Ok(image) = &original {
        if (0..image.num_loaded_frames()).all(|i| {
            image.frame(i).is_some_and(|raw| {
                let h = raw.header();
                !super::JpegXlDecoder::covers_canvas(image, h)
                    || h.ec_blending_info
                        .iter()
                        .all(|b| (b.mode == Replace) == (h.blending_info.mode == Replace))
            })
        }) {
            return original.map(|image| (image, vec![]));
        }
    }
    if data.len() <= LIMIT {
        if let Some((bytes, sources)) = adapt(data, |stream| normalize::normalize(stream, prefix))?
        {
            return Ok((read_image(&bytes)?, sources));
        }
    }
    original.map(|image| (image, vec![]))
}

type Adapted = Option<(Vec<u8>, Vec<Vec<jxl_frame::header::BlendingInfo>>)>;
fn adapt(
    data: &[u8],
    rewrite: impl FnOnce(&[u8]) -> Result<Adapted, CodecError>,
) -> Result<Adapted, CodecError> {
    if data.starts_with(&[0xff, 0x0a]) {
        return rewrite(data);
    }
    // Keep ancillary boxes in order and collapse validated partial
    // codestream boxes into a single jxlc at the first fragment.
    if crate::jxl_header::container(data, &mut [], false).is_none() {
        return Ok(None);
    }
    let mut stream = Vec::new();
    let mut boxes = Vec::new();
    let mut at = None;
    let mut rest = data;
    while rest.len() >= 8 {
        let (offset, len) = crate::jxl_header::box_lengths(rest).ok_or_else(invalid)?;
        let (item, next) = rest.split_at(len);
        rest = next;
        match &item[4..8] {
            kind @ (b"jxlc" | b"jxlp") => {
                at.get_or_insert(boxes.len());
                let skip = if kind == b"jxlp" { 4 } else { 0 };
                stream.extend_from_slice(&item[offset + skip..]);
            }
            _ => boxes.extend_from_slice(item),
        }
    }
    let Some((bytes, sources)) = rewrite(&stream)? else {
        return Ok(None);
    };
    drop(stream);
    if boxes.len() + 8 + bytes.len() > LIMIT {
        return Err(invalid());
    }
    let at = at.ok_or_else(invalid)?;
    let len = (bytes.len() + 8) as u32;
    boxes.splice(
        at..at,
        len.to_be_bytes().into_iter().chain(*b"jxlc").chain(bytes),
    );
    Ok(Some((boxes, sources)))
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn prefix_keeps_mixed_frame_before_incomplete_crop() {
    use crate::{
        GrayImage, JpegXlAnimation, JpegXlBitDepth,
        JpegXlBlend::{Add, Replace},
        JpegXlExtraChannel,
        JpegXlExtraChannelType::Alpha,
        JpegXlLayer,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let alpha = JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        ..Default::default()
    };
    let planes = [GrayImage::new(3, 2, 44u32), GrayImage::new(3, 2, 76)];
    let patch = [GrayImage::new(2, 1, 21u32), GrayImage::new(2, 1, 107)];
    let base = JpegXlLayer {
        planes: &planes,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let mixed = JpegXlLayer {
        blend: Add,
        info: 1u32.into(),
        ..base
    };
    let crop = JpegXlLayer {
        planes: &patch,
        origin: (1, 1),
        extra_blends: &[Add],
        info: 1u32.into(),
        ..base
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let data = timing
        .encode_layers((3, 2), &[base, mixed, crop], depth, &[alpha])
        .unwrap();
    let mut stream = data[data.windows(4).position(|w| w == b"jxlc").unwrap() + 4..].to_vec();
    let image = JxlImage::builder().read(stream.as_slice()).unwrap();
    let modes = image.frame_offset(1).unwrap() + 2;
    let last = image.frame_offset(2).unwrap();
    // Replace alpha instead of adding. Its source disappears, so shift the
    // duration and nonfinal flag two bits toward the start of the header.
    assert_eq!(&stream[modes..modes + 3], &[0x55, 9, 0]);
    stream[modes..modes + 3].copy_from_slice(&[0x45, 2, 0]);
    assert_eq!(read(&stream, false).unwrap().0.num_loaded_keyframes(), 2);
    for end in [last, last + 1, stream.len() - 1] {
        assert!(read(&stream[..end], false).is_err());
        let (image, blends) = read(&stream[..end], true).unwrap();
        assert_eq!(image.num_loaded_keyframes(), 1);
        assert_eq!(blends[1][1].mode, jxl_oxide::frame::BlendMode::Replace);
        #[cfg(feature = "jpeg-xl-reference-decode")]
        {
            let decoder = super::JpegXlDecoder::for_reference(&stream[..end], true).unwrap();
            let frame = decoder.rgba_frame(0).unwrap();
            for pixel in frame.data() {
                assert_eq!(pixel.map(|v| (v * 255.).round() as u32), [88, 88, 88, 76]);
            }
        }
    }
}
