//! JPEG output from natural-order quantized DCT blocks.
mod exif;
use super::{
    crop_coefficients, entropy, read_coefficients, schedule, transform_coefficients_with_edge,
    DctCrop, DctEdge, DctPlane, DctTransform, ScanSpec,
};
use crate::{
    jpeg_markers::{read_header, visit_markers, Header},
    CodecError,
};
use oxiarc_jpeg::tables::ZIGZAG_TO_NATURAL;

fn invalid() -> CodecError {
    CodecError::InvalidData("invalid JPEG coefficient plane or frame geometry".into())
}

// Single-component scans use one block per MCU regardless of SOF sampling.
pub(super) fn factors(header: &Header, c: &crate::jpeg_markers::Component) -> (usize, usize) {
    if header.components.len() == 1 {
        (1, 1)
    } else {
        (
            usize::from(c.horizontal_sampling),
            usize::from(c.vertical_sampling),
        )
    }
}

pub(super) fn max_factors(header: &Header) -> (usize, usize) {
    header
        .components
        .iter()
        .map(|c| factors(header, c))
        .fold((1, 1), |(x, y), (h, v)| (x.max(h), y.max(v)))
}

pub(super) fn validate_planes(header: &Header, planes: &[DctPlane]) -> Result<(), CodecError> {
    validate_layout(header, planes, false)
}

pub(super) fn validate_layout(
    header: &Header,
    planes: &[DctPlane],
    padded: bool,
) -> Result<(), CodecError> {
    if !matches!(header.marker, 0xc0..=0xc2 | 0xc9 | 0xca)
        || !matches!(header.precision, 8 | 12)
        || header.width == 0
        || header.height == 0
        || !(1..=4).contains(&planes.len())
        || planes.len() != header.components.len()
    {
        return Err(invalid());
    }
    let mut ids = [false; 256];
    let (mut max_h, mut max_v) = (1, 1);
    for c in &header.components {
        if std::mem::replace(&mut ids[c.id as usize], true)
            || !(1..=4).contains(&c.horizontal_sampling)
            || !(1..=4).contains(&c.vertical_sampling)
        {
            return Err(invalid());
        }
        max_h = max_h.max(usize::from(c.horizontal_sampling));
        max_v = max_v.max(usize::from(c.vertical_sampling));
    }
    let w = usize::from(header.width);
    let h = usize::from(header.height);
    check_block_budget(header, max_h, max_v)?;
    for (c, p) in header.components.iter().zip(planes) {
        let x = usize::from(c.horizontal_sampling);
        let y = usize::from(c.vertical_sampling);

        let expected = if padded && planes.len() > 1 {
            w.div_ceil(8 * max_h) * x * h.div_ceil(8 * max_v) * y
        } else {
            (w * x).div_ceil(8 * max_h) * (h * y).div_ceil(8 * max_v)
        };
        if c.id != p.id
            || p.width != (w * x).div_ceil(max_h)
            || p.height != (h * y).div_ceil(max_v)
            || p.blocks.len() != expected
            || p.quantization.contains(&0)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Write one to four components as sequential Huffman JPEG without an IDCT.
/// The header supplies frame geometry, precision, identifiers and sampling.
/// Quantization slots are assigned from the actual plane tables. Output is
/// Baseline for 8-bit samples with 8-bit tables and Extended otherwise.
/// No application metadata is added. Use [transform_jpeg] to retain markers.
pub fn write_coefficients(header: &Header, planes: &[DctPlane]) -> Result<Vec<u8>, CodecError> {
    CoefficientCoding::Sequential.write(header, planes)
}

/// Output process for already quantized blocks. Changing the process does
/// not change the quantizers or perform a pixel-domain round trip.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CoefficientCoding {
    /// Sequential Huffman, Baseline when precision and tables permit.
    #[default]
    Sequential,
    /// Progressive Huffman with successive approximation.
    Progressive,
    /// Progressive Huffman without successive approximation.
    Spectral,
    /// Sequential arithmetic.
    Arithmetic,
    /// Progressive arithmetic with successive approximation.
    ProgressiveArithmetic,
    /// Progressive arithmetic without successive approximation.
    SpectralArithmetic,
}

impl CoefficientCoding {
    /// Encode one to four planes in header order, without application markers.
    /// The input header's process is replaced by the selected output process.
    pub fn write(self, header: &Header, planes: &[DctPlane]) -> Result<Vec<u8>, CodecError> {
        self.write_with_options(header, planes, None, 0)
    }

    /// Encode a complete scan sequence with an optional restart interval
    /// measured in MCUs. Zero disables restarts. See [DctTransformOptions::scans].
    pub fn write_with_options(
        self,
        header: &Header,
        planes: &[DctPlane],
        scans: Option<&[ScanSpec]>,
        restart_interval: u16,
    ) -> Result<Vec<u8>, CodecError> {
        DctTransformOptions {
            coding: self,
            scans,
            restart_interval,
            ..Default::default()
        }
        .write_bare(header, planes)
    }

    /// Encode with explicit DAC values for arithmetic coding. Huffman modes
    /// accept only the default values and emit no DAC marker.
    pub fn write_with_conditioning(
        self,
        header: &Header,
        planes: &[DctPlane],
        scans: Option<&[ScanSpec]>,
        restart_interval: u16,
        conditioning: super::ArithmeticConditioning,
    ) -> Result<Vec<u8>, CodecError> {
        let mut tables = super::ComponentConditioning::default();
        tables.slots[0] = conditioning;
        self.write_with_tables(header, planes, scans, restart_interval, &tables)
    }

    /// Encode arithmetic scans with independent DC and AC table selectors.
    /// Huffman processes accept only the default (empty) table configuration.
    pub fn write_with_tables(
        self,
        header: &Header,
        planes: &[DctPlane],
        scans: Option<&[ScanSpec]>,
        restart_interval: u16,
        tables: &super::ComponentConditioning,
    ) -> Result<Vec<u8>, CodecError> {
        DctTransformOptions {
            coding: self,
            scans,
            restart_interval,
            arithmetic_tables: Some(tables),
            ..Default::default()
        }
        .write_bare(header, planes)
    }

    /// Encode with independent Huffman destinations and optional fixed codes.
    pub fn write_with_huffman_tables(
        self,
        header: &Header,
        planes: &[DctPlane],
        scans: Option<&[ScanSpec]>,
        restart_interval: u16,
        tables: &super::ComponentHuffman,
    ) -> Result<Vec<u8>, CodecError> {
        DctTransformOptions {
            coding: self,
            scans,
            restart_interval,
            huffman_tables: Some(tables),
            ..Default::default()
        }
        .write_bare(header, planes)
    }
}

pub(super) fn segment(out: &mut Vec<u8>, code: u8, body: &[u8]) {
    // Marker bodies come from a checked JPEG length or the small tables below.
    out.extend([255, code]);
    out.extend(((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

pub(super) fn write_image(
    out: &mut Vec<u8>,
    header: &Header,
    planes: &[DctPlane],
    options: DctTransformOptions<'_>,
    slots: Option<&[u8]>,
    require_complete: bool,
) -> Result<(), CodecError> {
    validate_planes(header, planes)?;
    let coding = options.coding;
    let restart = schedule::Restarts::new(options.restart_interval, options.restart_rows)?;
    let scans = options.scans;
    let default_scans;
    let scans = match scans {
        Some(scans) => scans,
        None => {
            default_scans = schedule::defaults(header, coding);
            &default_scans
        }
    };
    schedule::validate(header, coding, scans, require_complete)?;
    let mut sof = vec![header.precision];
    sof.extend(header.height.to_be_bytes());
    sof.extend(header.width.to_be_bytes());
    sof.push(planes.len() as u8);
    let mut extended = header.precision == 12
        || options
            .huffman_tables
            .is_some_and(|tables| tables.selectors.iter().any(|&(d, a)| d > 1 || a > 1));
    let mut tables = [None; 4];
    for (i, (c, p)) in header.components.iter().zip(planes).enumerate() {
        let slot = match slots {
            Some(ids) => usize::from(*ids.get(i).ok_or_else(invalid)?),
            None => tables
                .iter()
                .position(|t| t.is_none() || *t == Some(&p.quantization))
                .ok_or_else(invalid)?,
        };
        let entry = tables.get_mut(slot).ok_or_else(invalid)?;
        if let Some(previous) = *entry {
            if previous != &p.quantization {
                return Err(invalid());
            }
        } else {
            *entry = Some(&p.quantization);
            let wide = p.quantization.iter().any(|&q| q > 255);
            extended |= wide;
            let mut body = vec![slot as u8 | (u8::from(wide) << 4)];
            for idx in ZIGZAG_TO_NATURAL {
                let q = p.quantization[idx];
                if wide {
                    body.extend(q.to_be_bytes());
                } else {
                    body.push(q as u8);
                }
            }
            segment(out, 0xdb, &body);
        }
        sof.extend([
            c.id,
            c.horizontal_sampling << 4 | c.vertical_sampling,
            slot as u8,
        ]);
    }
    use CoefficientCoding::*;
    let marker = match coding {
        Sequential if extended => 0xc1,
        Sequential => 0xc0,
        Progressive | Spectral => 0xc2,
        Arithmetic => 0xc9,
        ProgressiveArithmetic | SpectralArithmetic => 0xca,
    };
    segment(out, marker, &sof);
    if options.restart_interval != 0 {
        segment(out, 0xdd, &options.restart_interval.to_be_bytes());
    }
    match coding {
        Sequential | Progressive | Spectral => {
            if options
                .arithmetic_tables
                .is_some_and(|dac| *dac != Default::default())
            {
                return Err(CodecError::InvalidData(
                    "DAC requires arithmetic JPEG".into(),
                ));
            }
            entropy::write_scans(
                out,
                header,
                planes,
                scans,
                restart,
                options.huffman_tables.unwrap_or(&Default::default()),
            )?
        }
        Arithmetic | ProgressiveArithmetic | SpectralArithmetic => {
            if options.huffman_tables.is_some() {
                return Err(CodecError::InvalidData("DHT requires Huffman JPEG".into()));
            }
            super::arithmetic::write_scans(
                out,
                header,
                planes,
                scans,
                restart,
                options.arithmetic_tables.unwrap_or(&Default::default()),
            )?
        }
    }
    out.extend([255, 217]);
    Ok(())
}

/// Transform quantized JPEG blocks and write a sequential Huffman stream.
/// Partial edge MCUs follow jpegtran's default behavior. APP and COM
/// payloads are copied in order, including ICC and Adobe color markers.
/// Geometry changes update existing Exif pixel dimensions. Orientation and
/// embedded thumbnails remain unchanged.
pub fn transform_jpeg(data: &[u8], transform: DctTransform) -> Result<Vec<u8>, CodecError> {
    DctTransformOptions {
        transform,
        ..Default::default()
    }
    .apply(data)
}

/// Optional metadata retained on a coefficient rewrite. JFIF and Adobe
/// color markers are retained independently of this choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MarkerCopy {
    None,
    Comments,
    Icc,
    #[default]
    All,
    /// Keep all metadata except ICC profile chunks, including unrelated APP2 data.
    AllExceptIcc,
}

/// Lossless JPEG block operations in display order, without EXIF orientation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DctTransformOptions<'a> {
    /// Maximum source pixels before cropping. Zero adds no limit.
    pub max_pixels: u64,
    /// Maximum source blocks including interleaved padding and discarded
    /// components. Zero keeps the existing limit of 2^21 blocks.
    pub max_blocks: usize,
    /// Output coding process. Defaults to sequential Huffman.
    pub coding: CoefficientCoding,
    /// Optional conditioning and selectors in output plane order.
    pub arithmetic_tables: Option<&'a super::ComponentConditioning>,
    /// Optional Huffman tables and selectors in output plane order.
    pub huffman_tables: Option<&'a super::ComponentHuffman>,
    /// Optional complete scan schedule in output component order. Use
    /// zero-based component indices and transmit every band through bit zero.
    /// Sequential scans cover 0–63. Progressive DC scans cover 0 alone,
    /// and each AC scan covers a band of one component. Only full
    /// progression modes permit and require refinement. Each coefficient
    /// permits one initial transmission and up to 13 refinement scans.
    pub scans: Option<&'a [ScanSpec]>,
    /// MCUs between restart markers, or zero to disable.
    pub restart_interval: u16,
    /// MCU rows per restart, recalculated per scan and capped at 65535 MCUs.
    /// Set either this or `restart_interval`, leaving the other zero.
    pub restart_rows: u16,
    pub transform: DctTransform,
    pub edge: DctEdge,
    /// Rectangle in transformed image coordinates. The origin rounds
    /// down to an MCU boundary, keeping the requested bottom-right corner.
    pub crop: Option<DctCrop>,
    /// Discard chroma before transforming. Requires gray or full-size Y
    /// in a YCbCr frame. Embedded color ICC and Adobe markers are removed
    /// when reducing a color image to gray.
    pub grayscale: bool,
    pub markers: MarkerCopy,
}

impl DctTransformOptions<'_> {
    fn write_bare(self, header: &Header, planes: &[DctPlane]) -> Result<Vec<u8>, CodecError> {
        let mut out = vec![255, 216];
        write_image(&mut out, header, planes, self, None, true)?;
        Ok(out)
    }

    /// Rewrite quantized blocks with the selected coding process. Metadata is
    /// copied verbatim according to [MarkerCopy]. Embedded thumbnails and
    /// EXIF dimensions and orientation can therefore become stale.
    pub fn apply(self, data: &[u8]) -> Result<Vec<u8>, CodecError> {
        self.apply_with(data, |_, _| Ok(()))
    }

    /// As [Self::apply], with a caller-selected progressive input scan limit.
    /// Zero allows any structurally valid progression. The output schedule
    /// is independent of this limit.
    pub fn apply_with_scan_limit(self, data: &[u8], max_scans: u32) -> Result<Vec<u8>, CodecError> {
        self.apply_impl(data, Some(max_scans), |_, _| Ok(()))
    }

    /// Edit quantized planes after grayscale conversion, orientation and crop.
    /// The callback sees the resulting geometry. Its changes are validated
    /// before encoding. Metadata selection is the same as for [Self::apply].
    ///
    /// ```no_run
    /// use dicos::jpeg_extended::{DctTransformOptions, roll_coefficients};
    /// # fn example(bytes: &[u8]) -> Result<(), dicos::CodecError> {
    /// let shifted = DctTransformOptions::default().apply_with(bytes, |header, planes| {
    ///     roll_coefficients(header, planes, 16, 0)
    /// })?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn apply_with(
        self,
        data: &[u8],
        edit: impl FnOnce(&Header, &mut [DctPlane]) -> Result<(), CodecError>,
    ) -> Result<Vec<u8>, CodecError> {
        self.apply_impl(data, None, edit)
    }

    /// Transform one JPEG into multiple outputs in the requested order.
    ///
    /// Each transform starts from the original coefficients. All source limits
    /// are checked before decoding. For multiple outputs the full coefficient
    /// grid is read once, even for crops, and at most one working copy is
    /// retained alongside the source. An empty request returns no images.
    /// If any transform fails, the entire batch returns an error.
    pub fn apply_many(data: &[u8], outputs: &[Self]) -> Result<Vec<Vec<u8>>, CodecError> {
        let Some((&last, rest)) = outputs.split_last() else {
            return Ok(Vec::new());
        };
        if rest.is_empty() {
            return last.apply(data).map(|bytes| vec![bytes]);
        }
        let resolved = crate::jpeg_header::resolve_heights(data)?;
        let header = read_header(&resolved)?;
        for options in outputs {
            options.check_source(&header)?;
        }
        let planes = read_coefficients(&resolved)?;
        let mut images = Vec::with_capacity(outputs.len());
        for &options in rest {
            let bytes = if !options.grayscale
                && options.crop.is_none()
                && options.transform == DctTransform::Identity
            {
                options.write_edited(data, &header, &planes, false)?
            } else {
                let copy = planes
                    .iter()
                    .map(|p| DctPlane {
                        blocks: p.blocks.clone(),
                        ..*p
                    })
                    .collect();
                options.apply_decoded(data, &resolved, header.clone(), copy, |_, _| Ok(()))?
            };
            images.push(bytes);
        }
        images.push(last.apply_decoded(data, &resolved, header, planes, |_, _| Ok(()))?);
        Ok(images)
    }

    fn check_source(self, header: &Header) -> Result<(), CodecError> {
        super::check_source_pixels(header.width.into(), header.height.into(), self.max_pixels)?;
        check_source_blocks(header, self.max_blocks)
    }

    fn apply_impl(
        self,
        data: &[u8],
        max_scans: Option<u32>,
        edit: impl FnOnce(&Header, &mut [DctPlane]) -> Result<(), CodecError>,
    ) -> Result<Vec<u8>, CodecError> {
        let resolved = crate::jpeg_header::resolve_heights(data)?;
        let mut header = read_header(&resolved)?;
        self.check_source(&header)?;
        // Decode all entropy data for DC prediction and refinement,
        // retaining full coefficients only for blocks needed by the edit.
        if let Some(crop) = self
            .crop
            .filter(|_| !self.grayscale && self.transform == DctTransform::Identity)
        {
            let crop = crop.aligned(&header)?;
            let mut planes =
                super::hierarchy::dct::read_cropped_coefficients(&resolved, crop, max_scans)?;
            header.width = crop.width;
            header.height = crop.height;
            validate_planes(&header, &planes)?;
            edit(&header, &mut planes)?;
            return self.write_edited(data, &header, &planes, false);
        }
        let planes = match max_scans {
            Some(limit) => super::read_coefficients_with_scan_limit(&resolved, limit)?,
            None => read_coefficients(&resolved)?,
        };
        self.apply_decoded(data, &resolved, header, planes, edit)
    }

    fn apply_decoded(
        self,
        data: &[u8],
        resolved: &[u8],
        mut header: Header,
        mut planes: Vec<DctPlane>,
        edit: impl FnOnce(&Header, &mut [DctPlane]) -> Result<(), CodecError>,
    ) -> Result<Vec<u8>, CodecError> {
        let discard_chroma = self.grayscale && planes.len() != 1;
        if discard_chroma {
            let mut decoder = crate::jpeg::decoder(
                resolved,
                header.width,
                header.height,
                planes.len() as u8,
                header.marker,
                Some(oxiarc_jpeg::ColorSpace::Luma),
            );
            if planes.len() != 3
                || planes[0].width != usize::from(header.width)
                || planes[0].height != usize::from(header.height)
                || decoder
                    .read_info()
                    .map_err(super::backend("JPEG"))?
                    .input_color_space
                    != oxiarc_jpeg::ColorSpace::Ycbcr
            {
                return Err(CodecError::Unsupported(
                    "JPEG grayscale extraction requires full-resolution YCbCr luminance".into(),
                ));
            }
            planes.truncate(1);
            header.components.truncate(1);
            header.components[0].horizontal_sampling = 1;
            header.components[0].vertical_sampling = 1;
        }
        transform_coefficients_with_edge(&mut header, &mut planes, self.transform, self.edge)?;
        if let Some(crop) = self.crop {
            crop_coefficients(&mut header, &mut planes, crop)?;
        }
        edit(&header, &mut planes)?;
        self.write_edited(data, &header, &planes, discard_chroma)
    }

    pub(super) fn write_edited(
        self,
        data: &[u8],
        header: &Header,
        planes: &[DctPlane],
        discard_chroma: bool,
    ) -> Result<Vec<u8>, CodecError> {
        let mut out = vec![255, 216];
        let mut resized = None;
        visit_markers(data, |code, body| {
            let adobe = code == 0xee && body.starts_with(b"Adobe");
            let jfif = code == 0xe0 && body.starts_with(b"JFIF\0");
            let icc = code == 0xe2 && body.starts_with(b"ICC_PROFILE\0");
            if discard_chroma && (adobe || icc) {
                return;
            }
            if jfif
                || adobe
                || match self.markers {
                    MarkerCopy::All => true,
                    MarkerCopy::AllExceptIcc => !icc,
                    MarkerCopy::Comments => code == 0xfe,
                    MarkerCopy::Icc => icc,
                    MarkerCopy::None => false,
                }
            {
                segment(&mut out, code, body);
                if code == 0xe1
                    && body.starts_with(b"Exif\0\0")
                    && *resized.get_or_insert_with(|| {
                        read_header(data).is_ok_and(|old| {
                            old.width != header.width || old.height != header.height
                        })
                    })
                {
                    let start = out.len() - body.len();
                    exif::resize(&mut out[start..], header.width, header.height);
                }
            }
        })?;
        write_image(&mut out, header, planes, self, None, true)?;
        Ok(out)
    }
}

pub(super) fn check_block_budget(
    header: &Header,
    max_h: usize,
    max_v: usize,
) -> Result<(), CodecError> {
    check_blocks(header, max_h, max_v, 1 << 21)
}

pub(super) fn check_source_blocks(header: &Header, max_blocks: usize) -> Result<(), CodecError> {
    if max_blocks == 0 {
        return Ok(());
    }
    // Match Decoder::read_blocks, including padding for single-component
    // frames that declare sampling factors greater than one.
    let (h, v) = header.components.iter().fold((1, 1), |(h, v), c| {
        (
            h.max(usize::from(c.horizontal_sampling)),
            v.max(usize::from(c.vertical_sampling)),
        )
    });
    check_blocks(header, h, v, max_blocks)
}

fn check_blocks(
    header: &Header,
    max_h: usize,
    max_v: usize,
    mut budget: usize,
) -> Result<(), CodecError> {
    let w = usize::from(header.width);
    let h = usize::from(header.height);
    let mcus = w.div_ceil(max_h * 8) * h.div_ceil(max_v * 8);
    for c in &header.components {
        let x = usize::from(c.horizontal_sampling);
        let y = usize::from(c.vertical_sampling);
        budget = budget
            .checked_sub(mcus * x * y)
            .ok_or_else(|| CodecError::InvalidData("JPEG source block limit exceeded".into()))?;
    }
    Ok(())
}

#[cfg(all(test, feature = "jpeg-extended"))]
mod batch_tests {
    use super::*;
    use crate::{
        jpeg_extended::{encode_rgb, Color},
        RgbImage,
    };

    fn source() -> Vec<u8> {
        let mut image = RgbImage::new(37, 23, [0; 3]);
        for (i, pixel) in image.data_mut().iter_mut().enumerate() {
            *pixel = [(i % 256) as u16, ((i * 13) % 256) as u16, 99];
        }
        encode_rgb(&image, 8, 90, Color::Ycbcr420).unwrap()
    }

    #[test]
    fn independent_batch_matches_separate_transforms() {
        let data = source();
        let crop = Some(DctCrop {
            x: 17,
            y: 3,
            width: 17,
            height: 15,
        });
        let outputs = [
            DctTransformOptions {
                grayscale: true,
                transform: DctTransform::Rotate90,
                ..Default::default()
            },
            DctTransformOptions {
                crop,
                ..Default::default()
            },
            DctTransformOptions {
                coding: CoefficientCoding::Progressive,
                ..Default::default()
            },
            DctTransformOptions {
                transform: DctTransform::FlipHorizontal,
                edge: DctEdge::Trim,
                ..Default::default()
            },
        ];
        let expected: Vec<_> = outputs
            .iter()
            .map(|opt| opt.apply(&data).unwrap())
            .collect();
        assert_eq!(
            DctTransformOptions::apply_many(&data, &outputs).unwrap(),
            expected
        );
        assert_eq!(
            DctTransformOptions::apply_many(&data, &outputs[1..2]).unwrap(),
            expected[1..2]
        );
        assert!(DctTransformOptions::apply_many(&[], &[])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn every_output_must_meet_source_limits_and_edge_policy() {
        let data = source();
        for restricted in [
            DctTransformOptions {
                max_pixels: 850,
                ..Default::default()
            },
            DctTransformOptions {
                max_blocks: 35,
                ..Default::default()
            },
            DctTransformOptions {
                edge: DctEdge::Perfect,
                transform: DctTransform::FlipHorizontal,
                ..Default::default()
            },
        ] {
            assert!(
                DctTransformOptions::apply_many(&data, &[Default::default(), restricted]).is_err()
            );
        }
    }
}
