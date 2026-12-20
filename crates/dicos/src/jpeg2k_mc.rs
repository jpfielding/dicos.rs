//! DICOM PS3.5 A.4.4. A stored codestream can contain many logical frames.
#[cfg(feature = "jpeg2k")]
use crate::{color::backend, transfer, PixelData, Vr};
use crate::{tag, Dataset, DicosError};
#[cfg(feature = "jpeg2k")]
use jpeg2k::Jpeg2kOptions;

const COLLECTION_SAMPLES: usize = 1 << 24;

fn invalid(reason: &str) -> DicosError {
    DicosError::Validation(reason.into())
}

#[cfg(feature = "jpeg2k")]
fn component_value(value: impl TryInto<i64>) -> Result<i64, DicosError> {
    value
        .try_into()
        .map_err(|_| invalid("component sample exceeds JPEG 2000 precision"))
}

#[cfg(feature = "jpeg2k")]
fn syntax(options: &Jpeg2kOptions) -> &'static str {
    if options.quantization.is_lossy() {
        transfer::JPEG_2000_MC
    } else {
        transfer::JPEG_2000_MC_LOSSLESS
    }
}

#[cfg(feature = "jpeg2k")]
impl Dataset {
    /// Encode 1–38 bit monochrome frames as JPEG 2000 Part 2 collections.
    /// Pass signed samples directly when `options.signed` is true.
    /// `options.part2_transform` selects the transform across frames.
    /// Fixed-size transforms must divide the frame count exactly.
    /// Scalar quantization uses floating-point intermediates. Tile overrides
    /// must preserve the collection size. Set `num_decomp_levels` to zero
    /// to avoid spatial coefficient growth. At 38 bits reversible variable-size groups
    /// that exceed the magnitude limit are retried as individual frames.
    /// With default origins, no explicit tiles or tile overrides and zero
    /// spatial levels, the writer can subdivide a frame to separate the
    /// two 38-bit endpoints.
    pub fn set_jpeg2k_mc_gray_frames<T: Copy + TryInto<i64>>(
        &mut self,
        frames: &[crate::GrayImage<T>],
        options: &Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        if !(1..=38).contains(&options.precision) {
            return Err(invalid("expected 1–38 bit component precision"));
        }
        let size = crate::gray::validate_frames(frames, options.precision.into(), options.signed)?;
        self.encode_component_frames(size, options, syntax(options), (frames.len(), 1), |i, _| {
            frames[i]
                .data()
                .iter()
                .copied()
                .map(component_value)
                .collect()
        })
    }

    /// Encode unsigned RGB frames as JPEG 2000 Part 2 collections. R, G
    /// and B are transformed independently across frames. Leave the Part 1
    /// color transform and high-throughput options disabled. The same
    /// 33–38 bit limits apply as for [`Self::set_jpeg2k_mc_gray_frames`].
    pub fn set_jpeg2k_mc_rgb_frames<T: Copy + TryInto<i64>>(
        &mut self,
        frames: &[crate::img::Image<[T; 3]>],
        options: &Jpeg2kOptions,
    ) -> Result<(), DicosError> {
        if options.signed
            || !(1..=38).contains(&options.precision)
            || usize::from(options.precision) > std::mem::size_of::<T>() * 8
        {
            return Err(invalid("expected unsigned 1–38 bit RGB components"));
        }
        let size = Self::validate_wide_rgb(frames)?;
        self.encode_component_frames(size, options, syntax(options), (frames.len(), 3), |i, c| {
            frames[i]
                .data()
                .iter()
                .map(|p| component_value(p[c]))
                .collect()
        })
    }

    pub(crate) fn set_component_frames(
        &mut self,
        size: (u32, u32),
        bits: u16,
        signed: bool,
        uid: &str,
        shape: (usize, usize),
        plane: impl Fn(usize, usize) -> Vec<i64>,
    ) -> Result<(), DicosError> {
        let options = reversible_options(bits as u8, signed);
        self.encode_component_frames(size, &options, uid, shape, |i, c| Ok(plane(i, c)))
    }

    fn encode_component_frames(
        &mut self,
        size: (u32, u32),
        options: &Jpeg2kOptions,
        uid: &str,
        shape: (usize, usize),
        plane: impl Fn(usize, usize) -> Result<Vec<i64>, DicosError>,
    ) -> Result<(), DicosError> {
        if options.high_throughput || options.requires_raw_part2() {
            return Err(invalid(
                "DICOM JPEG 2000 collections require Part 1 blocks and Annex J transforms",
            ));
        }
        let (w, h) = size;
        let (frames, channels) = shape;
        let bits = options.precision.into();
        // Fixed arrays can require wide component indices. Keep automatic
        // grouping unchanged when no transform specifies a collection size.
        let samples = (w as usize * h as usize)
            .checked_mul(channels)
            .ok_or_else(|| invalid("collection dimensions"))?;
        let limit = (16384 / channels).min((COLLECTION_SAMPLES / samples).max(1));
        let mut fixed = None;
        for transform in
            std::iter::once(&options.part2_transform).chain(options.part2_tile_transforms.values())
        {
            if let Some(n) = transform
                .frames_per_collection()
                .map_err(backend("JPEG 2000 Part 2"))?
            {
                if n > limit || frames % n != 0 || fixed.is_some_and(|size| size != n) {
                    return Err(invalid("incompatible Part 2 collection size"));
                }
                if let jpeg2k::ComponentTransform::IrreversibleMatrix { analysis, .. } = transform {
                    if analysis.len() / n > limit {
                        return Err(invalid("coded planes exceed the Part 2 collection limit"));
                    }
                }
                fixed = Some(n);
            }
        }
        let group = fixed.unwrap_or_else(|| collection_limit(samples, channels));
        let mut streams = Vec::new();
        for start in (0..frames).step_by(group) {
            encode_group(
                size,
                channels,
                options,
                start..frames.min(start + group),
                fixed.is_none(),
                &plane,
                &mut streams,
            )?;
        }
        if options.quantization.is_lossy() {
            self.record_lossy_collection("ISO_15444_1", samples, frames, bits, &streams)?;
        }
        let pd = PixelData::encapsulated(streams, Vec::new());
        if channels == 1 {
            self.install_gray(w, h, bits, options.signed, uid, pd);
        } else {
            self.install_rgb(w, h, bits, uid, pd);
        }
        self.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, frames.to_string());
        Ok(())
    }
}

impl Dataset {
    pub(crate) fn jpeg2k_collection_frame<T>(
        &self,
        index: usize,
        channels: usize,
        reduce: u8,
        decode: impl FnOnce(
            &[u8],
            jpeg2k::DecodeOptions,
        ) -> Result<jpeg2k::PlanarImage<T>, jpeg2k::error::CodecError>,
    ) -> Result<jpeg2k::PlanarImage<T>, DicosError> {
        let boundaries = self.collection_boundaries()?;
        let i = boundaries.partition_point(|&start| start <= index) - 1;
        let end = *boundaries
            .get(i + 1)
            .ok_or_else(|| invalid("frame outside collection"))?;
        let first = (index - boundaries[i]) * channels;
        let stream = self
            .pixel_data()
            .and_then(|pd| pd.encapsulated_frame(i))
            .ok_or_else(|| invalid("missing collection"))?;
        let mut image =
            self.decode_collection(stream, end - boundaries[i], channels, reduce, decode)?;
        image.components = image.components.drain(first..first + channels).collect();
        Ok(image)
    }

    fn decode_collection<T>(
        &self,
        stream: &[u8],
        frames: usize,
        channels: usize,
        reduce: u8,
        decode: impl FnOnce(
            &[u8],
            jpeg2k::DecodeOptions,
        ) -> Result<jpeg2k::PlanarImage<T>, jpeg2k::error::CodecError>,
    ) -> Result<jpeg2k::PlanarImage<T>, DicosError> {
        let bad = || invalid("invalid JPEG 2000 Part 2 collection layout");
        let area = usize::from(self.columns().unwrap_or(0)) * usize::from(self.rows().unwrap_or(0));
        let photo = self.get_string(tag::PHOTOMETRIC_INTERPRETATION);
        if area == 0
            || self.get_u16(tag::SAMPLES_PER_PIXEL) != Some(channels as u16)
            || !matches!(self.pixel_representation(), Some(0 | 1))
            || match channels {
                1 => {
                    self.contains(tag::PLANAR_CONFIGURATION)
                        || !matches!(photo, Some("MONOCHROME1" | "MONOCHROME2"))
                }
                3 => {
                    self.get_u16(tag::PLANAR_CONFIGURATION) != Some(0)
                        || self.pixel_representation() != Some(0)
                        || !matches!(photo, Some("RGB" | "YBR_FULL" | "YBR_RCT" | "YBR_ICT"))
                }
                _ => true,
            }
        {
            return Err(bad());
        }
        let count = frames.checked_mul(channels).ok_or_else(bad)?;
        let declared = area.checked_mul(count).ok_or_else(bad)?;
        // A rectangular matrix may use more coded planes than outputs.
        // Keep expected_layout exact and bound additional coded samples by
        // the same collection budget and component count as the writer.
        let extra_limit = area.saturating_mul(16384).min(COLLECTION_SAMPLES);
        let image = self.jpeg2k_image(stream, area, count, reduce, |data, mut opts| {
            // Annex J may decorrelate like channels across frames even
            // when the decoded Y, Cb and Cr planes must stay independent.
            if photo == Some("YBR_FULL") {
                opts.require_independent_components = false;
                opts.forbid_part1_color_transform = true;
                opts.allow_subsampled_chroma = false;
            }
            opts.max_samples = Some(declared.max(extra_limit));
            decode(data, opts)
        })?;
        let component = &image.components[0];
        let depth = u16::from(component.precision);
        if component.signed != (self.pixel_representation() == Some(1))
            || self.get_u16(tag::BITS_STORED) != Some(depth)
            || self.get_u16(tag::HIGH_BIT) != Some(depth - 1)
        {
            return Err(bad());
        }
        Ok(image)
    }

    #[cfg(feature = "jpeg2k")]
    /// Reconstruct once, before dropping any planes involved in the inverse
    /// component transform. Keep frame-major order and the original channel space.
    pub(crate) fn extract_collection<'a, I: ExactSizeIterator<Item = usize>>(
        &self,
        destination: &mut Dataset,
        stream: &[u8],
        frames: usize,
        start: usize,
        selections: impl IntoIterator<Item = (I, &'a mut Vec<Vec<u8>>)>,
    ) -> Result<(), DicosError> {
        // Annex J returns reconstructed triplets. The reversible writer
        // codes like channels across frames without a Part 1 RCT or ICT.
        if matches!(
            self.get_string(tag::PHOTOMETRIC_INTERPRETATION),
            Some("YBR_RCT" | "YBR_ICT")
        ) {
            destination.put_string(tag::PHOTOMETRIC_INTERPRETATION, Vr::CS, "RGB");
        }
        let channels = usize::from(self.get_u16(tag::SAMPLES_PER_PIXEL).unwrap_or_default());
        let bits = self.get_u16(tag::BITS_STORED).unwrap_or_default();
        let signed = self.pixel_representation() == Some(1);
        if bits > 32 {
            let image =
                self.decode_collection(stream, frames, channels, 0, jpeg2k::decode_planar64)?;
            encode_selection(image, channels, start, selections, |v| v as i64)
        } else if bits > 16 {
            let image =
                self.decode_collection(stream, frames, channels, 0, jpeg2k::decode_planar32)?;
            encode_selection(image, channels, start, selections, |v| {
                if signed {
                    i64::from(v as i32)
                } else {
                    i64::from(v)
                }
            })
        } else {
            let image =
                self.decode_collection(stream, frames, channels, 0, jpeg2k::decode_planar)?;
            encode_selection(image, channels, start, selections, |v| {
                if signed {
                    i64::from(v as i16)
                } else {
                    i64::from(v)
                }
            })
        }
    }
}

#[cfg(feature = "jpeg2k")]
fn encode_selection<'a, T: Copy, I: ExactSizeIterator<Item = usize>>(
    image: jpeg2k::PlanarImage<T>,
    channels: usize,
    start: usize,
    selections: impl IntoIterator<Item = (I, &'a mut Vec<Vec<u8>>)>,
    value: impl Fn(T) -> i64,
) -> Result<(), DicosError> {
    let options = reversible_options(image.components[0].precision, image.components[0].signed);
    let (width, height) = (image.width, image.height);
    let samples = width as usize * height as usize * channels;
    let limit = collection_limit(samples, channels);
    let mut components = image.components;
    for (mut indices, output) in selections {
        while indices.len() != 0 {
            let selected: Vec<_> = indices.by_ref().take(limit).collect();
            encode_group(
                (width, height),
                channels,
                &options,
                0..selected.len(),
                true,
                |i, c| {
                    let samples = &mut components[(selected[i] - start) * channels + c].samples;
                    // Only 38-bit collections may need their original samples for a retry.
                    Ok(if options.precision == 38 {
                        samples.iter().copied().map(&value).collect()
                    } else {
                        std::mem::take(samples).into_iter().map(&value).collect()
                    })
                },
                output,
            )?;
        }
    }
    Ok(())
}

#[cfg(feature = "jpeg2k")]
fn encode_group(
    (width, height): (u32, u32),
    channels: usize,
    options: &Jpeg2kOptions,
    frames: std::ops::Range<usize>,
    can_split: bool,
    mut plane: impl FnMut(usize, usize) -> Result<Vec<i64>, DicosError>,
    output: &mut Vec<Vec<u8>>,
) -> Result<(), DicosError> {
    // A 38-bit component transform may require a 39th bit. Retry only
    // coefficient overflow, discarding any partially encoded tile data.
    let reversible_38 = !options.quantization.is_lossy() && options.precision == 38;
    let mut group = frames.len();
    let mut start = frames.start;
    while start < frames.end {
        let mut planes = Vec::with_capacity(group * channels);
        for i in start..start + group {
            for c in 0..channels {
                planes.push(plane(i, c)?);
            }
        }
        let mut data = Vec::new();
        let tiled = if reversible_38
            && group == 1
            && options.part2_tile_transforms.is_empty()
            && options.tile_width == 0
            && options.tile_height == 0
            && options.image_origin == (0, 0)
            && options.tile_origin == (0, 0)
            && options.num_decomp_levels == 0
        {
            endpoint_tiles(&planes, width, height, options)?
        } else {
            None
        };
        let coding = tiled.as_ref().unwrap_or(options);
        match jpeg2k::encode_component_planes(planes, width, height, channels, coding, &mut data) {
            Ok(()) => {
                output.push(data);
                start += group;
            }
            Err(jpeg2k::error::CodecError::CoefficientOverflow)
                if reversible_38 && group > 1 && can_split =>
            {
                group = 1
            }
            Err(e) => return Err(backend("JPEG 2000 Part 2")(e)),
        }
    }
    Ok(())
}

// A single offset covers all but one 38-bit value. Refine only an axis
// along which two conflicting samples differ, within the SOT tile limit.
#[cfg(feature = "jpeg2k")]
fn endpoint_tiles(
    planes: &[Vec<i64>],
    width: u32,
    height: u32,
    options: &Jpeg2kOptions,
) -> Result<Option<Jpeg2kOptions>, DicosError> {
    let min = if options.signed { -(1i64 << 37) } else { 0 };
    let max = min + (1i64 << 38) - 1;
    let (mut w, mut h) = (width, height);
    for plane in planes {
        if !plane.contains(&min) || !plane.contains(&max) {
            continue;
        }
        loop {
            let cols = width.div_ceil(w);
            let count = cols * height.div_ceil(h);
            if count > u32::from(u16::MAX) {
                return Err(invalid("38-bit endpoints require too many JPEG 2000 tiles"));
            }
            let mut first = vec![None; count as usize];
            let conflict = plane.iter().enumerate().find_map(|(i, &v)| {
                if v != min && v != max {
                    return None;
                }
                let (x, y) = (i as u32 % width, i as u32 / width);
                let &mut (px, py, prior) =
                    first[((y / h) * cols + x / w) as usize].get_or_insert((x, y, v));
                (prior != v).then_some((x.abs_diff(px), y.abs_diff(py)))
            });
            let Some((dx, dy)) = conflict else { break };
            if dx > dy {
                w = w.next_power_of_two() / 2;
            } else {
                h = h.next_power_of_two() / 2;
            }
        }
    }
    Ok(((w, h) != (width, height)).then(|| {
        let mut tiled = options.clone();
        tiled.tile_width = w;
        tiled.tile_height = h;
        tiled
    }))
}

#[cfg(feature = "jpeg2k")]
fn collection_limit(samples: usize, channels: usize) -> usize {
    (256 / channels).min((COLLECTION_SAMPLES / samples).max(1))
}

#[cfg(feature = "jpeg2k")]
fn reversible_options(precision: u8, signed: bool) -> Jpeg2kOptions {
    let mut options = Jpeg2kOptions::default();
    options.precision = precision;
    options.signed = signed;
    // The component wavelet already needs a guard bit. Avoid spatial
    // growth near the 37 magnitude-plane limit of reversible QCD.
    if precision > 34 {
        options.num_decomp_levels = 0;
    }
    options
}
