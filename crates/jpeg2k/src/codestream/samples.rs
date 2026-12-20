use super::{CodecError, PlanarImage, Sample};

/// Per-component sample conversion, following OpenJPEG's `-p` option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    /// Preserve samples and precision.
    Keep,
    /// Saturate to the target range without rescaling.
    Clip(u8),
    /// Discard low bits when narrowing. When widening, shift signed samples
    /// left and scale unsigned samples to the new maximum, rounding down.
    Scale(u8),
}

fn range(bits: u8, signed: bool) -> (i64, i64) {
    let end = 1i64 << (bits - u8::from(signed));
    (if signed { -end } else { 0 }, end - 1)
}

fn convert<S: Sample>(image: &mut PlanarImage<S>, modes: &[Precision]) -> Result<(), CodecError> {
    let last = modes
        .last()
        .ok_or_else(|| CodecError::InvalidData("empty precision list".into()))?;
    let modes = modes.iter().copied().chain(std::iter::repeat(*last));
    // Validate all planes before modifying the first one.
    for (plane, mode) in image.components.iter().zip(modes.clone()) {
        let target = match mode {
            Precision::Keep => 0,
            Precision::Clip(bits) | Precision::Scale(bits) => bits,
        };
        if plane.precision == 0 || plane.precision.max(target) > S::BITS.min(38) {
            return Err(CodecError::InvalidData(
                "invalid JPEG 2000 sample precision".into(),
            ));
        }
        let (min, max) = range(plane.precision, plane.signed);
        if plane
            .samples
            .iter()
            .any(|&v| !(min..=max).contains(&v.value(plane.signed)))
        {
            return Err(CodecError::InvalidData(
                "sample outside declared precision".into(),
            ));
        }
    }
    for (plane, mode) in image.components.iter_mut().zip(modes) {
        let (Precision::Clip(bits) | Precision::Scale(bits)) = mode else {
            continue;
        };
        let old = plane.precision;
        if bits == 0 || bits == old {
            continue;
        }
        let (min, max) = range(bits, plane.signed);
        let (_, old_max) = range(old, plane.signed);
        for word in &mut plane.samples {
            let value = word.value(plane.signed);
            *word = S::word(if matches!(mode, Precision::Clip(_)) {
                value.clamp(min, max)
            } else if bits < old {
                value >> (old - bits)
            } else if plane.signed {
                value << (bits - old)
            } else {
                // The product can exceed 64 bits for wide native planes.
                (i128::from(value) * i128::from(max) / i128::from(old_max)) as i64
            });
        }
        plane.precision = bits;
    }
    Ok(())
}

fn validate_planes<S: Sample>(image: &PlanarImage<S>) -> Result<(), CodecError> {
    let frame = image.frame()?;
    for plane in &image.components {
        let (dx, dy) = plane.sampling;
        if dx == 0 || dy == 0 || !(1..=38).contains(&plane.precision) {
            return Err(CodecError::InvalidData("invalid native component".into()));
        }
        S::check(plane.precision)?;
        let expected = frame.sampled(plane.sampling);
        if (plane.width, plane.height) != (expected.width(), expected.height())
            || plane.samples.len() != expected.area() as usize
        {
            return Err(CodecError::InvalidData(
                "invalid native plane dimensions".into(),
            ));
        }
    }

    Ok(())
}

fn expand_gray<S: Sample>(
    image: &mut PlanarImage<S>,
    max_samples: usize,
) -> Result<(), CodecError> {
    validate_planes(image)?;
    let gray = &image.components[0];
    let total = image
        .components
        .iter()
        .map(|p| p.samples.len() as u64)
        .sum::<u64>()
        + 2 * gray.samples.len() as u64;
    if image.components.len() > 16382 || total > S::MAX_SAMPLES.min(max_samples as u64) {
        return Err(CodecError::InvalidData(
            "expanded grayscale image exceeds limits".into(),
        ));
    }
    let copies = [gray.clone(), gray.clone()];
    image.components.splice(1..1, copies);
    Ok(())
}

fn upsample<S: Sample>(image: &mut PlanarImage<S>, max_samples: usize) -> Result<(), CodecError> {
    let frame = image.frame()?;
    let total = frame.area() * image.components.len() as u64;
    if total > S::MAX_SAMPLES.min(max_samples as u64) {
        return Err(CodecError::InvalidData(
            "upsampled image exceeds sample limit".into(),
        ));
    }
    validate_planes(image)?;
    // Distance to the next sampling-grid point without overflowing at u32::MAX.
    let lead = |origin: u32, step: u8| {
        let step = u32::from(step);
        ((step - origin % step) % step) as usize
    };
    let width = image.width as usize;
    for plane in &mut image.components {
        if plane.sampling == (1, 1) {
            continue;
        }
        let (dx, dy) = plane.sampling;
        let left = lead(frame.x0, dx);
        let top = lead(frame.y0, dy);
        let mut samples = vec![S::default(); frame.area() as usize];
        if !plane.samples.is_empty() {
            for (src, rows) in plane.samples.chunks_exact(plane.width as usize).zip(
                samples[top * width..]
                    .chunks_mut(usize::from(dy).min(image.height as usize) * width),
            ) {
                let (row, copies) = rows.split_at_mut(width);
                for (run, &value) in row[left..].chunks_mut(usize::from(dx)).zip(src) {
                    run.fill(value);
                }
                for copy in copies.chunks_exact_mut(width) {
                    copy.copy_from_slice(row);
                }
            }
        }
        plane.samples = samples;
        plane.sampling = (1, 1);
        plane.width = image.width;
        plane.height = image.height;
    }
    Ok(())
}

macro_rules! sample_api {
    ($word:ty) => {
        impl PlanarImage<$word> {
            /// Replicate native samples onto the full reference grid without
            /// color conversion. Leading positions before the first native
            /// sample are zero. The limit counts all output samples across
            /// all planes. Layout and budget errors leave the image unchanged.
            pub fn upsample(&mut self, max_samples: usize) -> Result<(), CodecError> {
                upsample(self, max_samples)
            }

            /// Replicate the first plane into R, G and B, keeping subsequent
            /// planes (for example opacity) in order. The caller identifies
            /// grayscale input. No color transform or resampling is applied.
            /// The budget includes every output sample across all planes.
            pub fn expand_gray_to_rgb(&mut self, max_samples: usize) -> Result<(), CodecError> {
                expand_gray(self, max_samples)
            }

            /// Convert samples and declared precision in place. The last mode
            /// repeats for remaining planes. Extra modes are ignored. Zero
            /// keeps the original precision. Signedness and geometry are unchanged.
            /// Rejects an empty list, out-of-range samples and precisions above
            /// 38 bits or the storage width, leaving the image unchanged on error.
            pub fn convert_precision(&mut self, modes: &[Precision]) -> Result<(), CodecError> {
                convert(self, modes)
            }
        }
    };
}
sample_api!(u16);
sample_api!(u32);
sample_api!(u64);
