use super::*;

/// Writes T.87 scans from planar input.
/// Supply planes in `EncodeOptions::scans` order, or frame order when empty.
/// With default line or sample interleaving, submit four components at
/// a time, splitting a final five into groups of three and two.
/// Each explicit scan selects one to four components and overrides NEAR and
/// point transform. Mapping tables and component IDs stay in frame order.
/// Call [Self::encode_scan] once per scan, then [Self::finish].
/// Dropping the encoder leaves an incomplete stream.
pub(super) struct DirectEncoder<'a> {
    writer: FrameWriter<'a>,
    opts: &'a EncodeOptions,
    frame: Prepared<'a>,
    state: ScanState,
    next: usize,
    failed: bool,
    pending: Vec<u8>,
}

impl<'a> DirectEncoder<'a> {
    pub fn new_sampled(
        width: u32,
        height: u32,
        sampling: &[(u8, u8)],
        opts: &'a EncodeOptions,
        output: &'a mut dyn Write,
    ) -> Result<Self, CodecError> {
        if opts.precision.is_none()
            || opts.color_transform != crate::ColorTransform::None
            || opts.lifting_transform.is_some()
        {
            return Err(CodecError::Unsupported(
                "expected explicit precision and independent scans".into(),
            ));
        }
        let mut frame = prepare(None, width, height, sampling, opts)?;
        for scan in &mut frame.scans {
            let mut offset = 0usize;
            for plane in &mut scan.order {
                plane.offset = offset;
                offset = offset
                    .checked_add(plane.width * plane.height)
                    .ok_or_else(|| CodecError::InvalidData("scan sample count overflow".into()))?;
            }
        }
        let mut writer = FrameWriter {
            inner: output,
            written: 0,
        };
        let state = write_header(&mut writer, &frame, width, height, sampling, opts)?;
        Ok(Self {
            writer,
            opts,
            frame,
            state,
            next: 0,
            failed: false,
            pending: Vec::new(),
        })
    }
    pub(super) fn add_metadata(
        &mut self,
        segment: crate::MetadataSegment<'_>,
    ) -> Result<(), CodecError> {
        segment.append_to(&mut self.pending)
    }

    pub(super) fn next_planes(&self) -> Option<(&[Plane], u8)> {
        if self.failed {
            return None;
        }
        self.frame
            .scans
            .get(self.next)
            .map(|scan| (scan.order.as_slice(), self.opts.precision.unwrap()))
    }

    /// Consume one row-major plane synchronously. Invalid input can be
    /// corrected and retried. A write failure invalidates the stream.
    pub fn encode_plane(&mut self, samples: &[u16]) -> Result<(), CodecError> {
        if self
            .frame
            .scans
            .get(self.next)
            .is_some_and(|s| s.spec.components.len() != 1)
        {
            return Err(CodecError::InvalidData(
                "interleaved scan requires encode_scan".into(),
            ));
        }
        self.encode_scan(samples)
    }

    /// Consume the next scan as consecutive row-major planes in the order
    /// of its component indices. Both line and sample interleaving are
    /// performed internally. Invalid samples can be corrected and retried.
    pub fn encode_scan(&mut self, samples: &[u16]) -> Result<(), CodecError> {
        if self.failed || self.next >= self.frame.scans.len() {
            return Err(CodecError::InvalidData(
                "cannot append another JPEG-LS plane".into(),
            ));
        }
        let expected = self.frame.scans[self.next].order.last().unwrap().end();
        if samples.len() != expected {
            return Err(CodecError::DimensionMismatch {
                expected,
                actual: samples.len(),
            });
        }
        let max_pixel = samples.iter().copied().max().unwrap_or(0);
        if u32::from(max_pixel) >= 1 << self.frame.precision {
            return Err(CodecError::InvalidParameter {
                name: "precision",
                value: i64::from(self.frame.precision),
                allowed: "large enough to hold every sample",
            });
        }
        let scan = &self.frame.scans[self.next];
        scan.validate_samples(
            samples,
            max_pixel,
            self.frame.precision,
            self.opts,
            self.next,
        )?;
        self.failed = true;
        write_scan_metadata(&mut self.writer, self.opts, self.next, &self.pending)?;
        self.pending.clear();
        self.state.write(
            &mut self.writer,
            samples,
            scan,
            self.opts,
            self.next,
            &mut self.frame.tables,
        )?;
        self.next += 1;
        self.failed = false;
        Ok(())
    }

    pub(super) fn bytes_written(&self) -> u64 {
        self.writer.written
    }

    /// Write EOI and flush only if all scans succeeded.
    pub fn finish(mut self) -> Result<u64, CodecError> {
        if self.failed || self.next != self.frame.scans.len() {
            return Err(CodecError::InvalidData("incomplete JPEG-LS frame".into()));
        }
        if self.opts.even_destination_size && self.writer.written % 2 != 0 {
            self.writer.write_all(&[0xff])?;
        }
        write_marker(&mut self.writer, MARKER_EOI)?;
        self.writer.flush()?;
        Ok(self.writer.written)
    }
}
