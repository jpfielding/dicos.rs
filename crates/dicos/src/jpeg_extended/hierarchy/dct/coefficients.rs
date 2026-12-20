use super::{invalid, next, Decoder, Grid, Size, Window, ZIGZAG_TO_NATURAL};
use crate::{jpeg_extended::DctCrop, CodecError};

/// One component's quantized coefficients before IDCT or color conversion.
#[derive(Debug, PartialEq, Eq)]
pub struct DctPlane {
    pub id: u8,
    /// Native sample dimensions before padding to complete blocks.
    pub width: usize,
    pub height: usize,
    /// Quantization values in natural row-major order.
    pub quantization: [u16; 64],
    /// Raster order, excluding dummy MCU blocks. Each 8×8 block is in
    /// natural order, with the DC coefficient at index zero.
    pub blocks: Vec<[i32; 64]>,
}

pub(super) fn natural<T: Copy>(values: &mut [T; 64]) {
    let original = *values;
    for (i, &j) in ZIGZAG_TO_NATURAL.iter().enumerate() {
        values[j] = original[i];
    }
}

/// Read all quantized blocks of an 8- or 12-bit non-hierarchical JPEG
/// in frame component order. Includes all successive approximation scans.
/// Up to 1024 scans and 2^21 blocks including interleaved padding are accepted.
/// See [read_coefficients_with_scan_limit] to change the progressive scan budget.
pub fn read_coefficients(data: &[u8]) -> Result<Vec<DctPlane>, CodecError> {
    read_coefficients_impl(data, false)
}

/// Read quantized blocks as in [read_coefficients], limiting progressive scans.
/// Zero allows every structurally valid scan sequence. Sequential frames
/// retain their normal limits. The block budget is unchanged.
pub fn read_coefficients_with_scan_limit(
    data: &[u8],
    max_scans: u32,
) -> Result<Vec<DctPlane>, CodecError> {
    read_planes(data, false, None, Some(max_scans), None)
}

/// With padding, keep the decoder's full MCU raster and native sample
/// dimensions. Noninterleaved scans leave uncoded padding blocks zero.
pub(crate) fn read_coefficients_impl(
    data: &[u8],
    padded: bool,
) -> Result<Vec<DctPlane>, CodecError> {
    read_planes(data, padded, None, None, None)
}

/// Retain only the visible blocks of an iMCU-aligned crop.
pub(crate) fn read_cropped_coefficients(
    data: &[u8],
    crop: DctCrop,
    max_scans: Option<u32>,
) -> Result<Vec<DctPlane>, CodecError> {
    read_planes(data, false, Some(Selection::Crop(crop)), max_scans, None)
}

enum Selection {
    Crop(DctCrop),
    Skip(std::ops::Range<u16>),
}

/// Omit complete interior iMCU rows while consuming all scan data.
pub(crate) fn read_skipped_coefficients(
    data: &[u8],
    rows: std::ops::Range<u16>,
    max_scans: u32,
) -> Result<Vec<DctPlane>, CodecError> {
    read_planes(
        data,
        false,
        Some(Selection::Skip(rows)),
        Some(max_scans),
        None,
    )
}

/// Visit visible sequential blocks in scan order. The visitor may receive
/// blocks before a later entropy or end-of-image check fails.
pub(crate) fn visit_sequential_blocks(
    data: &[u8],
    mut visit: impl FnMut(usize, usize, usize, &[i32; 64], &[u16; 64]) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    read_planes(data, false, None, None, Some(&mut visit)).map(|_| ())
}

fn read_planes(
    data: &[u8],
    padded: bool,
    selection: Option<Selection>,
    max_scans: Option<u32>,
    visitor: Option<&mut super::Visitor<'_>>,
) -> Result<Vec<DctPlane>, CodecError> {
    let data = crate::jpeg_header::resolve_heights(data)?;
    let mut rest = data.strip_prefix(&[255, 216]).ok_or_else(invalid)?;
    let mut decoder = Decoder::default();
    let seg = loop {
        let segment = next(&mut rest)?;
        if matches!(segment.code, 0xc0..=0xc2 | 0xc9 | 0xca) {
            break segment;
        }
        decoder.update(segment)?;
    };
    if let Some(limit) = max_scans.filter(|_| matches!(seg.code, 0xc2 | 0xca)) {
        let ceiling = crate::jpeg_extended::MAX_PROGRESSIVE_SCANS;
        decoder.max_scans = if limit == 0 {
            ceiling
        } else {
            ceiling.min(limit as usize)
        };
    }
    let header = seg.body;
    let n = usize::from(*header.get(5).ok_or_else(invalid)?);
    let size = Size::parse_header(header, n, true)?;
    if !matches!(header[0], 8 | 12) {
        return Err(invalid());
    }
    let input = super::super::FrameInput {
        size,
        grids: Grid::from_header(header, size),
        indices: Vec::new(),
        reference: None,
        expansion: 0,
    };
    let windows = if let Some(selection) = selection {
        let max = input.grids[0].max;
        let ([x, y, w, h], omitted) = match selection {
            Selection::Crop(crop) => (
                [crop.x, crop.y, crop.width, crop.height].map(usize::from),
                0..0,
            ),
            Selection::Skip(rows) => {
                let start = usize::from(rows.start);
                let end = usize::from(rows.end);
                let unit = 8 * max.h;
                if start == 0
                    || start >= end
                    || end >= size.h
                    || start % unit != 0
                    || end % unit != 0
                {
                    return Err(invalid());
                }
                (
                    [0, 0, size.w, size.h - (end - start)],
                    start / unit..end / unit,
                )
            }
        };
        if w == 0
            || h == 0
            || x + w > size.w
            || y + h > size.h
            || x % 8 != 0
            || y % 8 != 0
            || (n > 1 && (x % (8 * max.w) != 0 || y % (8 * max.h) != 0))
        {
            return Err(invalid());
        }
        Some(
            input
                .grids
                .iter()
                .map(|g| Window {
                    left: x * g.factor.w / (8 * max.w),
                    top: y * g.factor.h / (8 * max.h),
                    omitted: omitted.start * g.factor.h..omitted.end * g.factor.h,
                    size: Size {
                        w: (w * g.factor.w).div_ceil(max.w),
                        h: (h * g.factor.h).div_ceil(max.h),
                    },
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let streamed = visitor.is_some();
    let frame = decoder.read_blocks(&mut rest, seg, &input, None, windows.as_deref(), visitor)?;
    if next(&mut rest)?.code != 0xd9
        || !matches!(rest, [] | [0])
        || frame.approximation.iter().any(|a| a[0] == 255)
    {
        return Err(invalid());
    }
    if streamed {
        return Ok(Vec::new());
    }
    let mut planes = Vec::with_capacity(n);
    for (i, (mut blocks, mut quantization)) in frame.blocks.into_iter().zip(frame.quant).enumerate()
    {
        let grid = input.grids[i];
        let Size {
            w: width,
            h: height,
        } = windows.as_ref().map_or(grid.size, |w| w[i].size);
        // A single component always has one block per MCU, even when
        // its frame header declares sampling factors greater than one.
        if windows.is_none() && (!padded || n == 1) {
            let stride = size.w.div_ceil(8 * grid.max.w) * grid.factor.w;
            let cols = width.div_ceil(8);
            let rows = height.div_ceil(8);
            if cols != stride {
                for y in 1..rows {
                    blocks.copy_within(y * stride..y * stride + cols, y * cols);
                }
            }
            blocks.truncate(rows * cols);
        }
        for block in &mut blocks {
            natural(block);
        }
        natural(&mut quantization);
        planes.push(DctPlane {
            id: header[6 + 3 * i],
            width,
            height,
            quantization,
            blocks,
        });
    }
    Ok(planes)
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn crop_retains_only_visible_blocks() {
    use crate::{
        img::Image,
        jpeg_extended::{crop_coefficients, Color, DctOptions},
        jpeg_markers::read_header,
        transfer::{
            JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        },
    };
    let pixels = (0..83 * 55u16)
        .map(|i| [i % 256, i * 7 % 256, i * 13 % 256])
        .collect();
    let image = Image::from_data(83, 55, pixels).unwrap();
    for (bits, uid) in [
        (8, JPEG_EXTENDED),
        (12, JPEG_EXTENDED),
        (8, JPEG_EXTENDED_ARITHMETIC),
        (12, JPEG_EXTENDED_ARITHMETIC),
        (8, JPEG_FULL_PROGRESSION),
        (12, JPEG_FULL_PROGRESSION),
        (8, JPEG_FULL_PROGRESSION_ARITHMETIC),
        (12, JPEG_FULL_PROGRESSION_ARITHMETIC),
    ] {
        let mut opts = DctOptions::new(bits, 90);
        opts.restart_interval = 3;
        let bytes = opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
        for (x, y, width, height) in [(16, 16, 25, 17), (64, 32, 19, 23), (80, 48, 3, 7)] {
            let crop = DctCrop {
                x,
                y,
                width,
                height,
            };
            let mut header = read_header(&bytes).unwrap();
            let mut expected = read_coefficients(&bytes).unwrap();
            crop_coefficients(&mut header, &mut expected, crop).unwrap();
            let actual = read_cropped_coefficients(&bytes, crop, None).unwrap();
            assert_eq!(actual, expected);
            for plane in actual {
                assert_eq!(plane.blocks.capacity(), plane.blocks.len());
            }
        }
        for (x, width) in [(8, 8), (16, 0), (80, 4)] {
            assert!(read_cropped_coefficients(
                &bytes,
                DctCrop {
                    x,
                    y: 0,
                    width,
                    height: 8
                },
                None
            )
            .is_err());
        }
    }
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn coefficient_budget_counts_original_progressive_scans() {
    use crate::{jpeg_extended::DctOptions, transfer, GrayImage};

    let image = GrayImage::new(17, 11, 123u16);
    for uid in [
        transfer::JPEG_FULL_PROGRESSION,
        transfer::JPEG_FULL_PROGRESSION_ARITHMETIC,
    ] {
        let data = DctOptions::new(8, 90).encode_gray(&image, uid).unwrap();
        let mut count = 0;
        crate::jpeg_markers::visit_scans(&data, |_| count += 1).unwrap();
        assert!(count > 1);
        let expected = read_coefficients(&data).unwrap();
        assert!(read_coefficients_with_scan_limit(&data, count - 1).is_err());
        for crop in [
            None,
            Some(DctCrop {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            }),
        ] {
            let transform = crate::jpeg_extended::DctTransformOptions {
                crop,
                ..Default::default()
            };
            assert!(transform.apply_with_scan_limit(&data, count - 1).is_err());
            assert_eq!(
                transform.apply_with_scan_limit(&data, count).unwrap(),
                transform.apply(&data).unwrap()
            );
        }
        for limit in [count, 0, u32::MAX] {
            assert_eq!(
                read_coefficients_with_scan_limit(&data, limit).unwrap(),
                expected
            );
        }
    }
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn skipped_blocks_compact_each_sampling_grid() {
    use crate::{
        img::Image,
        jpeg_extended::{Color, DctOptions},
        transfer::*,
    };
    let image = Image::from_data(
        39,
        71,
        (0..39 * 71u16)
            .map(|i| [i % 256, i * 3 % 256, i * 11 % 256])
            .collect(),
    )
    .unwrap();
    for uid in [
        JPEG_EXTENDED,
        JPEG_EXTENDED_ARITHMETIC,
        JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    ] {
        let mut opts = DctOptions::new(8, 90);
        opts.restart_interval = 3;
        let data = opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
        let mut expected = read_coefficients(&data).unwrap();
        for (plane, factor) in expected.iter_mut().zip([2, 1, 1]) {
            let row = plane.width.div_ceil(8) * factor;
            plane.blocks.drain(row..3 * row);
            plane.height -= 16 * factor;
        }
        let actual = read_skipped_coefficients(&data, 16..48, 64).unwrap();
        assert_eq!(actual, expected);
        assert!(actual.iter().all(|p| p.blocks.capacity() == p.blocks.len()));
        for bad in [0..16, 16..16, 8..48, 16..40, 16..80] {
            assert!(read_skipped_coefficients(&data, bad, 64).is_err());
        }
    }
}

#[cfg(feature = "jpeg-extended")]
#[test]
fn sequential_visitor_emits_only_visible_blocks_in_natural_order() {
    use crate::{
        img::Image,
        jpeg_extended::{Color, DctOptions, ScanSpec},
        transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION},
    };
    let image = Image::from_data(
        37,
        19,
        (0..37 * 19u16)
            .map(|i| [i % 256, i * 7 % 256, i * 13 % 256])
            .collect(),
    )
    .unwrap();
    for (bits, uid) in [
        (8, JPEG_BASELINE),
        (12, JPEG_EXTENDED),
        (12, JPEG_EXTENDED_ARITHMETIC),
    ] {
        for split in [false, true] {
            let mut opts = DctOptions::new(bits, 84);
            opts.restart_interval = 3;
            if split {
                opts.scans = Some(
                    [vec![1], vec![0, 2]]
                        .into_iter()
                        .map(|ids| ScanSpec {
                            spectral_end: 63,
                            ..ScanSpec::dc(ids, 0, 0)
                        })
                        .collect(),
                );
            }
            let bytes = opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
            let planes = read_coefficients(&bytes).unwrap();
            let mut seen: Vec<_> = planes.iter().map(|p| vec![false; p.blocks.len()]).collect();
            visit_sequential_blocks(&bytes, |i, x, y, b, q| {
                let index = y * planes[i].width.div_ceil(8) + x;
                assert!(!std::mem::replace(&mut seen[i][index], true));
                assert_eq!(b, &planes[i].blocks[index]);
                assert_eq!(q, &planes[i].quantization);
                Ok(())
            })
            .unwrap();
            assert!(seen.into_iter().flatten().all(|v| v));
            let mut calls = 0;
            assert!(visit_sequential_blocks(&bytes, |_, _, _, _, _| {
                calls += 1;
                Err(invalid())
            })
            .is_err());
            assert_eq!(calls, 1);
        }
    }
    let progressive = DctOptions::new(8, 80)
        .encode_rgb(&image, JPEG_FULL_PROGRESSION, Color::Ycbcr420)
        .unwrap();
    assert!(visit_sequential_blocks(&progressive, |_, _, _, _, _| panic!()).is_err());
}

#[test]
fn large_progressive_window_charges_masks_and_retained_blocks() {
    // Single DC scan with a one-bit Huffman code for zero difference.
    // 16,384 × 8,200 samples exceed 2^21 blocks by one block row.
    let mut bytes = vec![255, 216, 255, 219, 0, 67, 0];
    bytes.extend([1; 64]);
    bytes.extend([255, 194, 0, 11, 8, 0x20, 8, 0x40, 0, 1, 1, 0x11, 0]);
    bytes.extend([255, 196, 0, 20, 0, 1]);
    bytes.extend([0; 16]);
    bytes.extend([255, 218, 0, 8, 1, 1, 0, 0, 0, 0]);
    bytes.resize(bytes.len() + 2048 * 1025 / 8, 0);
    bytes.extend([255, 217]);
    assert!(read_coefficients(&bytes).is_err());
    let mut crop = DctCrop {
        x: 0,
        y: 0,
        width: 16384,
        height: 8192,
    };
    assert!(read_cropped_coefficients(&bytes, crop, None).is_err());
    crop = DctCrop {
        x: 16376,
        y: 8192,
        width: 8,
        height: 8,
    };
    let planes = read_cropped_coefficients(&bytes, crop, None).unwrap();
    assert_eq!(planes[0].blocks, [[0; 64]]);
}
