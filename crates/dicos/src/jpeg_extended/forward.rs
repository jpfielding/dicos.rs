//! Transform and quantize each block once before writing the requested scans.
mod fast;
mod float;
mod integer;
mod sample;

use super::{
    coefficient_writer, CodecError, ColorSpace, DctMethod, DctOptions, DctPlane,
    DctTransformOptions, EncodeOptions, InputColor, QuantTable,
};
use crate::jpeg_markers::{Component, Header};

fn component(
    pixel: &[u16],
    index: usize,
    space: ColorSpace,
    input: InputColor,
    center: i32,
) -> u16 {
    if index == 3
        || !matches!(
            (input, space),
            (InputColor::Rgb, ColorSpace::Ycbcr) | (InputColor::Cmyk, ColorSpace::Ycck)
        )
    {
        return pixel[index];
    }
    let [r, g, b] = std::array::from_fn(|i| {
        let value = i32::from(pixel[i]);
        if space == ColorSpace::Ycck {
            2 * center - 1 - value
        } else {
            value
        }
    });
    // Full-range BT.601. Round chroma ties down so saturation stays in range.
    let value = match index {
        0 => (19595 * r + 38470 * g + 7471 * b + 32768) >> 16,
        1 => center + ((-11059 * r - 21709 * g + 32768 * b + 32767) >> 16),
        _ => center + ((32768 * r - 27439 * g - 5329 * b + 32767) >> 16),
    };
    value as u16
}

pub(super) enum Source<'a> {
    Interleaved(&'a [u16], InputColor),
    Ycbcr([&'a super::GrayImage<u16>; 3]),
}

pub(super) fn encode(
    settings: &DctOptions,
    input: Source<'_>,
    (width, height): (u16, u16),
    opts: &EncodeOptions,
    process: &super::Process,
) -> Result<Vec<u8>, CodecError> {
    let marker = process.sof;
    use super::CoefficientCoding::*;
    let coding = match process.sof {
        0xc0 | 0xc1 => Sequential,
        0xc2 if process.spectral() => Spectral,
        0xc2 => Progressive,
        0xc9 => Arithmetic,
        0xca if process.spectral() => SpectralArithmetic,
        0xca => ProgressiveArithmetic,
        _ => return Err(CodecError::InvalidData("invalid JPEG DCT process".into())),
    };
    let writer = DctTransformOptions {
        coding,
        scans: settings.scans.as_deref(),
        arithmetic_tables: settings.arithmetic_tables.as_ref(),
        huffman_tables: settings.huffman_tables.as_ref(),
        restart_interval: settings.restart_interval,
        restart_rows: settings.restart_rows,
        ..Default::default()
    };
    let space = opts
        .jpeg_color_space
        .ok_or_else(super::sample_count_error)?;
    let mut out = vec![255, 216];
    if settings.metadata.density().is_some()
        && !matches!(space, ColorSpace::Luma | ColorSpace::Ycbcr)
    {
        return Err(CodecError::InvalidData(
            "JFIF density requires grayscale or YCbCr".into(),
        ));
    }
    let ids: &[u8] = match space {
        ColorSpace::Luma | ColorSpace::Ycbcr => {
            coefficient_writer::segment(&mut out, 0xe0, &settings.metadata.jfif_header());
            if space == ColorSpace::Luma {
                &[1]
            } else {
                &[1, 2, 3]
            }
        }
        ColorSpace::Rgb | ColorSpace::Cmyk | ColorSpace::Ycck => {
            let mut adobe = *b"Adobe\0\x64\0\0\0\0\0";
            if space == ColorSpace::Ycck {
                adobe[11] = 2;
            }
            coefficient_writer::segment(&mut out, 0xee, &adobe);
            match space {
                ColorSpace::Rgb => b"RGB",
                ColorSpace::Cmyk => b"CMYK",
                _ => &[1, 2, 3, 4],
            }
        }
        ColorSpace::Unknown(2) => &[1, 2],
        _ => return Err(super::sample_count_error()),
    };
    for (code, payload) in settings.metadata.segments() {
        coefficient_writer::segment(&mut out, code, payload);
    }
    let custom = settings.component_quantization.as_ref();
    if let Some(layout) = custom {
        layout.validate(ids.len(), opts.force_baseline)?;
    }
    let defaults = settings.quant_tables.unwrap_or_else(|| {
        [QuantTable::annex_k_luma(), QuantTable::annex_k_chroma()].map(|t| {
            *t.scaled_for_quality(opts.quality, opts.force_baseline)
                .natural()
        })
    });
    if let Some(factors) = &settings.sampling_factors {
        if factors.len() != ids.len()
            || factors
                .iter()
                .any(|&(x, y)| !(1..=4).contains(&x) || !(1..=4).contains(&y))
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG component sampling factors".into(),
            ));
        }
    }
    let luma = opts.subsampling.luma_factors();
    let components = ids
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            let chroma =
                matches!(space, ColorSpace::Ycbcr | ColorSpace::Ycck) && matches!(i, 1 | 2);
            let (horizontal_sampling, vertical_sampling) = settings
                .sampling_factors
                .as_ref()
                .map_or(if chroma { (1, 1) } else { luma }, |f| f[i]);
            Component {
                id,
                horizontal_sampling,
                vertical_sampling,
                quantization_table: custom.map_or(u8::from(chroma), |q| q.slots[i]),
            }
        })
        .collect();
    let header = Header {
        marker,
        precision: opts.precision,
        width,
        height,
        components,
    };
    coefficient_writer::check_source_blocks(&header, 1 << 21)?;
    let (mx, my) = coefficient_writer::max_factors(&header);
    if matches!(input, Source::Ycbcr(_))
        && coefficient_writer::factors(&header, &header.components[0]) != (mx, my)
    {
        return Err(CodecError::InvalidData(
            "native JPEG luma must be full resolution".into(),
        ));
    }
    let center = 1i32 << (opts.precision - 1);
    let (w, h) = (usize::from(width), usize::from(height));
    let mut planes = Vec::with_capacity(ids.len());
    let mut source = Vec::new();
    let mut slots = Vec::with_capacity(ids.len());
    for (i, c) in header.components.iter().enumerate() {
        let (hx, vy) = coefficient_writer::factors(&header, c);
        let (width, height) = ((w * hx).div_ceil(mx), (h * vy).div_ceil(my));
        let (samples, size, ratio) = match &input {
            Source::Ycbcr(native) => {
                let plane = native[i];
                if (plane.width() as usize, plane.height() as usize) != (width, height) {
                    return Err(CodecError::InvalidData(
                        "incorrect JPEG plane dimensions".into(),
                    ));
                }
                (plane.data(), (width, height), (1, 1))
            }
            Source::Interleaved(pixels, format) => {
                if mx % hx != 0 || my % vy != 0 {
                    return Err(CodecError::InvalidData(
                        "packed JPEG input requires integer sampling ratios".into(),
                    ));
                }
                let (sx, sy) = (mx / hx, my / vy);
                source.clear();
                source.extend(
                    pixels
                        .chunks_exact(ids.len())
                        .map(|p| component(p, i, space, *format, center)),
                );
                (source.as_slice(), (w, h), (sx, sy))
            }
        };
        let slot = usize::from(c.quantization_table);
        slots.push(c.quantization_table);
        let quantization = custom.map_or_else(|| defaults[slot], |q| q.tables[slot]);
        let mut blocks = Vec::with_capacity(width.div_ceil(8) * height.div_ceil(8));
        for y in (0..height).step_by(8) {
            for x in (0..width).step_by(8) {
                let samples =
                    sample::block(samples, size, ratio, (x, y), settings.smoothing, center);
                blocks.push(match settings.method {
                    DctMethod::Fast => fast::quantize(&samples, &quantization),
                    DctMethod::Float => float::quantize(&samples, &quantization),
                    DctMethod::Integer => {
                        integer::quantize(&samples, &quantization, opts.precision)
                    }
                });
            }
        }
        planes.push(DctPlane {
            id: c.id,
            width,
            height,
            quantization,
            blocks,
        });
    }
    coefficient_writer::write_image(&mut out, &header, &planes, writer, Some(&slots), false)?;
    super::confirm_process(out, process, opts.precision)
}
