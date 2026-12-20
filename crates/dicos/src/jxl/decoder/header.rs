//! Adapt full-canvas source fields to jxl-frame 0.13's color-mode predicate.
//! Preserve original blends for canvas replay, including auxiliary selectors.
use crate::CodecError;
use jxl_bitstream::{unpack_signed, Bitstream, U};
use jxl_frame::header::{
    BlendMode, BlendingInfo, Encoding, FrameFlags, FrameType, Passes, RestorationFilter,
};
use jxl_oxide::{image::Extensions, ImageHeader};
use jxl_oxide_common::{Bundle, Name};

type Replacement = (Vec<u8>, usize, Vec<BlendingInfo>);

pub(super) fn normalize(
    input: &[u8],
    image: &ImageHeader,
) -> Result<Option<Replacement>, CodecError> {
    rewrite(input, image).map_err(|e| super::super::backend(Box::new(e)))
}

fn coordinate(bits: &mut Bitstream<'_>) -> Result<u32, jxl_frame::Error> {
    Ok(bits.read_u32(U(8), 256 + U(11), 2304 + U(14), 18688 + U(30))?)
}

fn blend(bits: &mut Bitstream<'_>) -> Result<BlendingInfo, jxl_frame::Error> {
    let mode = BlendMode::parse(bits, ())?;
    let alpha_channel = if mode.use_alpha() {
        bits.read_u32(0, 1, 2, 3 + U(3))?
    } else {
        0
    };
    let clamp = (mode.use_alpha() || mode == BlendMode::Mul) && bits.read_bool()?;
    Ok(BlendingInfo {
        mode,
        alpha_channel,
        clamp,
        source: 0,
    })
}

fn rewrite(input: &[u8], image: &ImageHeader) -> Result<Option<Replacement>, jxl_frame::Error> {
    let count = image.metadata.ec_info.len();
    let mut bits = Bitstream::new(input);
    if count == 0 || bits.read_bool()? || !FrameType::parse(&mut bits, ())?.is_normal_frame() {
        return Ok(None);
    }
    let encoding = Encoding::parse(&mut bits, ())?;
    let flags = FrameFlags::parse(&mut bits, ())?;
    let xyb = image.metadata.xyb_encoded;
    let ycbcr = !xyb && bits.read_bool()?;
    let mut upsampling = 1;
    if !flags.use_lf_frame() {
        if ycbcr {
            bits.skip_bits(6)?;
        }
        upsampling = 1u64 << bits.read_bits(2)?;
        bits.skip_bits(2 * count)?;
    }
    let group_size = if encoding == Encoding::Modular {
        128u64 << bits.read_bits(2)?
    } else {
        if xyb {
            bits.skip_bits(6)?;
        }
        256
    };
    let passes = Passes::parse(&mut bits, ())?.num_passes;
    let (mut width, mut height) = (image.size.width, image.size.height);
    let mut full = true;
    if bits.read_bool()? {
        let x = i64::from(unpack_signed(coordinate(&mut bits)?));
        let y = i64::from(unpack_signed(coordinate(&mut bits)?));
        width = coordinate(&mut bits)?;
        height = coordinate(&mut bits)?;
        let right = x + i64::from(width);
        let bottom = y + i64::from(height);
        full = x <= 0
            && y <= 0
            && right >= i64::from(image.size.width)
            && bottom >= i64::from(image.size.height);
    }

    let mut color_source = false;
    let mut sources = Vec::with_capacity(count + 1);
    let mut edits = Vec::new();
    for channel in 0..=count {
        let start = bits.num_read_bits();
        let mut b = blend(&mut bits)?;
        let source = !full || b.mode != BlendMode::Replace;
        if channel == 0 {
            color_source = source;
        }
        let pos = bits.num_read_bits();
        if b.mode.use_alpha() {
            let selected = image.metadata.ec_info.get(b.alpha_channel as usize).ok_or(
                jxl_bitstream::Error::ValidationFailed("invalid blend selector"),
            )?;
            if !selected.is_alpha() {
                // jxl-frame requires a declared alpha. Add has identical source
                // and reference predicates and needs no selector.
                edits.push((start, pos, Some(1u8)));
            }
        }
        if source {
            b.source = bits.read_bits(2)?;
        }
        if source != color_source {
            edits.push((pos, bits.num_read_bits(), color_source.then_some(0)));
        }
        sources.push(b);
    }
    if edits.is_empty() {
        return Ok(None);
    }

    // Locate the TOC alignment boundary in the original stream. The
    // duration and save-before-CT predicates still depend on color alone.
    let mut duration = 0;
    if let Some(animation) = &image.metadata.animation {
        duration = bits.read_u32(0, 1, U(8), U(32))?;
        if animation.have_timecodes {
            bits.skip_bits(32)?;
        }
    }
    if !bits.read_bool()? {
        let save = bits.read_bits(2)?;
        if !color_source && (duration == 0 || save != 0) {
            bits.read_bool()?;
        }
    }
    Name::parse(&mut bits, ())?;
    RestorationFilter::parse(&mut bits, encoding)?;
    Extensions::parse(&mut bits, ())?;
    if bits.read_bool()? {
        // A permuted TOC has an entropy-coded permutation before the
        // alignment boundary. Decode only to locate its end. Use wide
        // counts because the frame geometry has not been validated yet.
        let groups = |size| u64::from(width).div_ceil(size) * u64::from(height).div_ceil(size);
        let step = group_size * upsampling;
        let n = groups(step);
        let entries = if n == 1 && passes == 1 {
            1
        } else {
            2 + groups(step * 8) + n * u64::from(passes)
        };
        if entries > 65536 {
            return Err(
                jxl_bitstream::Error::ValidationFailed("too many JPEG XL TOC entries").into(),
            );
        }
        let mut decoder = jxl_coding::Decoder::parse(&mut bits, 8)?;
        decoder.begin(&mut bits)?;
        jxl_coding::read_permutation(&mut bits, &mut decoder, entries as u32, 0)?;
        decoder.finalize()?;
    }
    let end = bits.num_read_bits();
    bits.zero_pad_to_byte()?;
    let consumed = bits.num_read_bits() / 8;
    // Each replacement is either a two-bit field or a deletion.
    let length = edits.iter().fold(end, |len, (at, until, value)| {
        len - (until - at) + 2 * usize::from(value.is_some())
    });
    let mut output = vec![0; length.div_ceil(8)];
    let mut from = 0;
    let mut to = 0;
    for (at, until, value) in edits {
        copy_bits(input, from, at, &mut output, to);
        to += at - from;
        from = until;
        if let Some(v) = value {
            output[to / 8] |= v << (to % 8);
            to += 2;
        }
    }
    copy_bits(input, from, end, &mut output, to);
    Ok(Some((output, consumed, sources)))
}

pub(super) fn copy_bits(
    input: &[u8],
    mut from: usize,
    end: usize,
    output: &mut [u8],
    mut to: usize,
) {
    while from < end {
        let n = (end - from).min(8 - from % 8).min(8 - to % 8);
        let mask = u8::MAX >> (8 - n);
        output[to / 8] |= ((input[from / 8] >> (from % 8)) & mask) << (to % 8);
        from += n;
        to += n;
    }
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn normalize_both_source_layouts_without_consuming_toc_sizes() {
    let data =
        crate::encode_jpeg_xl_gray_alpha(&crate::img::Image::new(4, 4, [1u8, 2]), 8).unwrap();
    let image = super::read_image(&data).unwrap();
    let header = image.image_header();
    // Regular Modular still, one extra, no filters. The two source layouts
    // straddle a byte boundary. The final byte belongs to the TOC sizes.
    for (input, expected, source) in [
        ([8, 8, 0x74, 0, 0, 99], vec![8, 8, 0x14, 0], 3),
        ([8, 8, 0x49, 0, 0, 99], vec![8, 8, 9, 1, 0], 0),
    ] {
        let (bytes, n, sources) = normalize(&input, header).unwrap().unwrap();
        assert_eq!(n, 5);
        assert_eq!(sources[1].source, source);
        assert_eq!(bytes, expected);
        let mut bits = Bitstream::new(&bytes);
        let parsed = jxl_frame::FrameHeader::parse(&mut bits, header).unwrap();
        assert!(parsed.is_last);
        assert!(!bits.read_bool().unwrap());
        bits.zero_pad_to_byte().unwrap();
        assert_eq!(bits.num_read_bits(), bytes.len() * 8);
        for len in 0..n {
            assert!(normalize(&input[..len], header).is_err());
        }
        let mut permuted = input;
        permuted[4] |= 2;
        assert!(normalize(&permuted, header).is_err());
    }
}

#[cfg(feature = "jpeg-xl")]
#[test]
fn mixed_sources_realign_permutation_before_group_sizes() {
    let data =
        crate::encode_jpeg_xl_gray_alpha(&crate::img::Image::new(4, 4, [1u8, 2]), 8).unwrap();
    let image = super::read_image(&data).unwrap();
    // A single prefix cluster emits only zero, the identity permutation.
    // Its bits begin at bit 34 in the original and bit 32 after rewriting.
    let input = [8, 8, 0x74, 0, 0xca, 7, 99];
    let (bytes, n, sources) = normalize(&input, image.image_header()).unwrap().unwrap();
    assert_eq!(sources[1].source, 3);
    assert_eq!(n, 6);
    assert_eq!(bytes, [8, 8, 0x14, 0x80, 0xf2, 1]);
    let mut normalized = bytes;
    normalized.extend([0, 0]);
    let mut bits = Bitstream::new(&normalized);
    let parsed = jxl_frame::FrameHeader::parse(&mut bits, image.image_header()).unwrap();
    let toc = jxl_frame::data::Toc::parse(&mut bits, &parsed).unwrap();
    assert!(toc.is_single_entry());
    assert_eq!(bits.num_read_bits(), 64);
}
