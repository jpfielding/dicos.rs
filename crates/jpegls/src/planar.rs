//! Scan input for direct coding and transforms that need other components.
use super::{incremental::DirectEncoder, *};

/// Submit consecutive row-major planes in scan order, then call [Self::finish].
/// Component IDs and mapping selectors remain in frame order. By default,
/// interleaved scans group four components, splitting a final five as 3 + 2.
/// Explicit scans select one to four components and override NEAR and shift.
///
/// Independent scans stream directly. Cross-component transforms and mapped
/// scans with changing presets may need the entire frame for validation.
/// Those paths retain submitted planes until the last scan arrives.
pub struct PlanarEncoder<'a>(Mode<'a>);

enum Mode<'a> {
    Direct(DirectEncoder<'a>),
    Coupled(Coupled<'a>),
}

struct Coupled<'a> {
    width: u32,
    height: u32,
    sampling: Vec<(u8, u8)>,
    opts: &'a EncodeOptions,
    output: FrameWriter<'a>,
    planes: Vec<Plane>,
    scans: std::vec::IntoIter<PlanarScan>,
    index: usize,
    samples: Vec<(usize, Vec<u16>)>,
    failed: bool,
    pending: Vec<Vec<u8>>,
}

impl<'a> PlanarEncoder<'a> {
    /// Start a full-resolution frame. Set the sample precision explicitly.
    pub fn new(
        width: u32,
        height: u32,
        components: u8,
        opts: &'a EncodeOptions,
        output: &'a mut dyn Write,
    ) -> Result<Self, CodecError> {
        Self::new_sampled(
            width,
            height,
            &[(1, 1); 255][..usize::from(components)],
            opts,
            output,
        )
    }

    /// Supply one pair of horizontal and vertical sampling factors per component.
    /// Pass native plane sizes rounded up on each axis, without MCU padding.
    pub fn new_sampled(
        width: u32,
        height: u32,
        sampling: &[(u8, u8)],
        opts: &'a EncodeOptions,
        output: &'a mut dyn Write,
    ) -> Result<Self, CodecError> {
        let mapped_changes = (opts.mapping_tables.iter().any(Option::is_some)
            || opts.external_mapping_selectors.iter().any(|&id| id != 0))
            && opts
                .near_changes
                .iter()
                .chain(opts.scan_extensions.iter().flat_map(|e| &e.near_changes))
                .any(|c| c.presets.is_some());
        if opts.color_transform == crate::ColorTransform::None
            && opts.lifting_transform.is_none()
            && !mapped_changes
        {
            return DirectEncoder::new_sampled(width, height, sampling, opts, output)
                .map(|v| Self(Mode::Direct(v)));
        }
        if opts.precision.is_none() {
            return Err(CodecError::InvalidData(
                "expected explicit precision".into(),
            ));
        }
        let mut frame = prepare(None, width, height, sampling, opts)?;
        if opts.color_transform != crate::ColorTransform::None && opts.lifting_transform.is_some() {
            return Err(CodecError::InvalidData(
                "conflicting JPEG-LS transforms".into(),
            ));
        }

        // Validate each submitted scan in its local buffer coordinates.
        for scan in &mut frame.scans {
            let mut offset = 0;
            for p in &mut scan.order {
                p.offset = offset;
                offset = p.end();
            }
        }
        Ok(Self(Mode::Coupled(Coupled {
            width,
            height,
            sampling: sampling.to_vec(),
            opts,
            output: FrameWriter {
                inner: output,
                written: 0,
            },
            planes: frame.planes,
            scans: frame.scans.into_iter(),
            index: 0,
            samples: Vec::new(),
            failed: false,
            pending: Vec::new(),
        })))
    }

    /// Queue an APP or COM segment for the next scan, after markers set
    /// through [EncodeOptions::add_scan_metadata]. A rejected sample buffer
    /// leaves the queued markers in place for the next submission.
    pub fn add_metadata(&mut self, segment: crate::MetadataSegment<'_>) -> Result<(), CodecError> {
        self.next_planes()?;
        match &mut self.0 {
            Mode::Direct(v) => v.add_metadata(segment),
            Mode::Coupled(v) => {
                v.pending.resize_with(v.index + 1, Vec::new);
                segment.append_to(&mut v.pending[v.index])
            }
        }
    }

    /// Submit one plane for a single-component scan.
    pub fn encode_plane(&mut self, samples: &[u16]) -> Result<(), CodecError> {
        match &mut self.0 {
            Mode::Direct(v) => v.encode_plane(samples),
            Mode::Coupled(v) => v.submit(samples, true),
        }
    }

    /// Submit one scan. Line and sample interleaving are performed internally.
    pub fn encode_scan(&mut self, samples: &[u16]) -> Result<(), CodecError> {
        match &mut self.0 {
            Mode::Direct(v) => v.encode_scan(samples),
            Mode::Coupled(v) => v.submit(samples, false),
        }
    }

    /// Submit planar rows in scan order, with `stride` measured in u16 samples.
    /// Zero packs each plane at its native width. Otherwise every row starts
    /// one stride after the previous row, including across plane boundaries.
    /// Padding after the final row is optional. Padding samples are ignored.
    pub fn encode_scan_strided(
        &mut self,
        samples: &[u16],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.encode_scan_from(samples, stride, InterleaveMode::Planar)
    }

    /// Submit one scan in planar, line or pixel order, independently of the
    /// encoded interleave mode. Components follow the scan's component order.
    /// Stride counts samples between row starts, with zero for tightly packed
    /// rows. Line and pixel layouts require equal native plane dimensions and
    /// include all components in a row. Final row padding is optional.
    pub fn encode_scan_from(
        &mut self,
        samples: &[u16],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        let (planes, _) = self.next_planes()?;
        if (layout == InterleaveMode::Planar || planes.len() == 1)
            && (stride == 0 || planes.iter().all(|p| p.width == stride))
        {
            let count = planes.iter().map(|p| p.width * p.height).sum::<usize>();
            return self.encode_scan(&samples[..count.min(samples.len())]);
        }
        self.encode_scan(&pack_rows(planes, samples, stride, layout)?)
    }

    /// Byte input for [Self::encode_scan_strided] at precisions 2 through 8.
    pub fn encode_scan_strided_u8(
        &mut self,
        samples: &[u8],
        stride: usize,
    ) -> Result<(), CodecError> {
        self.encode_scan_from_u8(samples, stride, InterleaveMode::Planar)
    }

    /// Byte input for [Self::encode_scan_from] at precisions 2 through 8.
    pub fn encode_scan_from_u8(
        &mut self,
        samples: &[u8],
        stride: usize,
        layout: InterleaveMode,
    ) -> Result<(), CodecError> {
        let (planes, bits) = self.next_planes()?;
        if !(2..=8).contains(&bits) {
            return Err(CodecError::InvalidParameter {
                name: "precision",
                value: i64::from(bits),
                allowed: "2..=8 for byte buffers",
            });
        }
        self.encode_scan(&pack_rows(planes, samples, stride, layout)?)
    }

    fn next_planes(&self) -> Result<(&[Plane], u8), CodecError> {
        match &self.0 {
            Mode::Direct(v) => v.next_planes(),
            Mode::Coupled(v) if !v.failed => v
                .scans
                .as_slice()
                .first()
                .map(|scan| (scan.order.as_slice(), v.opts.precision.unwrap())),
            _ => None,
        }
        .ok_or_else(|| CodecError::InvalidData("no remaining scan".into()))
    }

    /// Bytes accepted by the destination for this frame so far, including
    /// partial writes. Buffered scans count only when emitted. Use
    /// [Self::finish_with_size] for the final count including padding and EOI.
    pub fn bytes_written(&self) -> u64 {
        match &self.0 {
            Mode::Direct(v) => v.bytes_written(),
            Mode::Coupled(v) => v.output.written,
        }
    }

    /// Require all scans and flush the completed stream.
    pub fn finish(self) -> Result<(), CodecError> {
        self.finish_with_size().map(|_| ())
    }

    /// Finish and flush the frame, returning its encoded length in bytes.
    /// Excludes any data already present when the encoder was created.
    pub fn finish_with_size(self) -> Result<u64, CodecError> {
        match self.0 {
            Mode::Direct(v) => v.finish(),
            Mode::Coupled(mut v) if !v.failed && v.scans.len() == 0 => {
                v.output.flush()?;
                Ok(v.output.written)
            }
            _ => Err(CodecError::InvalidData("incomplete JPEG-LS frame".into())),
        }
    }
}

impl Coupled<'_> {
    fn submit(&mut self, input: &[u16], single: bool) -> Result<(), CodecError> {
        let last = self.scans.len() == 1;
        let Some(scan) = self.scans.as_slice().first() else {
            return Err(CodecError::InvalidData("no remaining scan".into()));
        };
        let order = &scan.order;
        if self.failed || (single && order.len() != 1) {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS scan submission".into(),
            ));
        }
        let expected = order.iter().map(|p| p.width * p.height).sum();
        if input.len() != expected {
            return Err(CodecError::DimensionMismatch {
                expected,
                actual: input.len(),
            });
        }
        let precision = u32::from(self.opts.precision.unwrap());
        let max_pixel = input.iter().copied().max().unwrap_or(0);
        if u32::from(max_pixel) >= 1 << precision {
            return Err(CodecError::InvalidParameter {
                name: "precision",
                value: i64::from(precision),
                allowed: "large enough to hold every sample",
            });
        }
        // Validate indices in input order. Only untransformed scans can
        // check strip maxima before all components have arrived.
        for (p, &component) in order.iter().zip(&scan.spec.components) {
            if mapping_selector(self.opts, component) != 0
                && input[p.offset..p.end()]
                    .iter()
                    .any(|&v| i32::from(v) > scan.maximum)
            {
                return Err(CodecError::InvalidData(
                    "mapping table cannot cover restored JPEG-LS indices".into(),
                ));
            }
        }
        if self.opts.color_transform == crate::ColorTransform::None
            && self.opts.lifting_transform.is_none()
        {
            scan.validate_samples(input, max_pixel, precision, self.opts, self.index)?;
        }
        let submitted = || {
            order
                .iter()
                .zip(&scan.spec.components)
                .map(|(p, &c)| (self.planes[c].offset, &input[p.offset..p.end()]))
        };
        if !last {
            self.samples
                .extend(submitted().map(|(offset, plane)| (offset, plane.to_vec())));
        } else {
            // Retain earlier planes until reconstruction validation succeeds.
            let result = if self.samples.is_empty()
                && scan.spec.components.windows(2).all(|p| p[0] < p[1])
            {
                self.encode(input)
            } else {
                let mut frame = Vec::new();
                let count = input.len() + self.samples.iter().map(|p| p.1.len()).sum::<usize>();
                frame
                    .try_reserve_exact(count)
                    .map_err(|_| CodecError::InvalidData("frame too large".into()))?;
                frame.resize(count, 0);
                for (offset, plane) in &self.samples {
                    frame[*offset..*offset + plane.len()].copy_from_slice(plane);
                }
                for (offset, plane) in submitted() {
                    frame[offset..offset + plane.len()].copy_from_slice(plane);
                }
                self.encode(&frame)
            };
            if let Err(err) = result {
                self.failed = self.output.written != 0 || matches!(err, CodecError::Io(_));
                return Err(err);
            }
            self.samples.clear();
        }
        self.scans.next();
        self.index += 1;
        Ok(())
    }

    fn encode(&mut self, samples: &[u16]) -> Result<(), CodecError> {
        encode_sampled(
            samples,
            self.width,
            self.height,
            &self.sampling,
            self.opts,
            &mut self.output,
            &self.pending,
        )
    }
}

fn pack_rows<T: Copy + Into<u16>>(
    planes: &[Plane],
    samples: &[T],
    stride: usize,
    layout: InterleaveMode,
) -> Result<Vec<u16>, CodecError> {
    let invalid = || CodecError::InvalidData("invalid JPEG-LS buffer stride or length".into());
    // The prepared frame already bounds the total native sample count.
    let count = planes.iter().map(|p| p.width * p.height).sum::<usize>();
    if layout != InterleaveMode::Planar {
        let (w, h, n) = (planes[0].width, planes[0].height, planes.len());
        if planes.iter().any(|p| (p.width, p.height) != (w, h)) {
            return Err(CodecError::InvalidData(
                "interleaved input requires equal JPEG-LS plane dimensions".into(),
            ));
        }
        let stride = if stride == 0 { w * n } else { stride };
        layout.validate_stride(w, h, n, stride, samples.len())?;
        return gather(samples, (w, h, n), stride, layout, count);
    }
    let span = if stride == 0 {
        count
    } else {
        if planes.iter().any(|p| p.width > stride) {
            return Err(invalid());
        }
        let rows = planes.iter().map(|p| p.height).sum::<usize>();
        (rows - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(planes.last()?.width))
            .ok_or_else(invalid)?
    };
    if samples.len() < span {
        return Err(invalid());
    }
    let mut packed = Vec::new();
    packed.try_reserve_exact(count).map_err(|_| invalid())?;
    if stride == 0 {
        packed.extend(samples[..count].iter().copied().map(Into::into));
    } else {
        let widths = planes
            .iter()
            .flat_map(|p| std::iter::repeat_n(p.width, p.height));
        for (row, width) in samples.chunks(stride).zip(widths) {
            packed.extend(row[..width].iter().copied().map(Into::into));
        }
    }
    Ok(packed)
}
