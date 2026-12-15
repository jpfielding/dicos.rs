//! Image planes (PS3.3 C.7.6.2 and C.7.6.16.2).
use crate::{tag, Dataset, DicosError, Element, Tag, Value, Vr};

/// Coordinate system for position and orientation. Both can occur on one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometrySpace {
    /// Image Position and Orientation (Patient), encoded as decimal strings.
    Patient,
    /// Image Position and Orientation (Volume), encoded as binary doubles.
    Volume,
}

impl GeometrySpace {
    fn fields(self) -> [(Tag, Tag); 3] {
        use tag::*;
        let (position, orientation) = match self {
            Self::Patient => (
                (PLANE_POSITION_SEQUENCE, IMAGE_POSITION_PATIENT),
                (PLANE_ORIENTATION_SEQUENCE, IMAGE_ORIENTATION_PATIENT),
            ),
            Self::Volume => (
                (PLANE_POSITION_VOLUME_SEQUENCE, IMAGE_POSITION_VOLUME),
                (PLANE_ORIENTATION_VOLUME_SEQUENCE, IMAGE_ORIENTATION_VOLUME),
            ),
        };
        [
            position,
            orientation,
            (PIXEL_MEASURES_SEQUENCE, PIXEL_SPACING),
        ]
    }
}

/// Physical location and sampling of a single image plane in millimeters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameGeometry {
    /// Center of the pixel at column zero, row zero.
    pub position: [f64; 3],
    /// Direction along the first row, toward increasing column indices.
    pub row_direction: [f64; 3],
    /// Direction along the first column, toward increasing row indices.
    pub column_direction: [f64; 3],
    /// Distance between adjacent rows followed by distance between adjacent columns.
    pub pixel_spacing: [f64; 2],
}

fn invalid(key: Tag, reason: &str) -> DicosError {
    DicosError::InvalidValue {
        group: key.group,
        element: key.element,
        reason: reason.into(),
    }
}

impl FrameGeometry {
    /// Map zero-based (column, row) indices to coordinates, allowing fractional indices.
    pub fn pixel_center(&self, column: f64, row: f64) -> [f64; 3] {
        std::array::from_fn(|i| {
            self.position[i]
                + column * self.pixel_spacing[1] * self.row_direction[i]
                + row * self.pixel_spacing[0] * self.column_direction[i]
        })
    }

    /// Row direction crossed with column direction. Frame order may run either way.
    pub fn normal(&self) -> [f64; 3] {
        let [a, b, c] = self.row_direction;
        let [x, y, z] = self.column_direction;
        [b * z - c * y, c * x - a * z, a * y - b * x]
    }

    fn validate(&self, ds: &Dataset, space: GeometrySpace) -> Result<(), DicosError> {
        let [(_, pos), (_, orient), _] = space.fields();
        self.validate_axes(ds, pos, orient)
    }

    pub(crate) fn validate_axes(
        &self,
        ds: &Dataset,
        pos: Tag,
        orient: Tag,
    ) -> Result<(), DicosError> {
        if !self.position.iter().all(|x| x.is_finite()) {
            return Err(invalid(pos, "expected a finite position"));
        }
        let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let (r, c) = (self.row_direction, self.column_direction);
        // Allow rounding in decimal direction cosines.
        if ![(dot(r, r) - 1.0), (dot(c, c) - 1.0), dot(r, c)]
            .iter()
            .all(|v| v.abs() <= 1e-4)
        {
            return Err(invalid(
                orient,
                "expected orthogonal unit direction vectors",
            ));
        }
        check_spacing(ds, tag::PIXEL_SPACING, self.pixel_spacing)
    }
}

fn check_spacing(ds: &Dataset, key: Tag, pair: [f64; 2]) -> Result<(), DicosError> {
    for (delta, size) in pair.into_iter().zip([ds.rows(), ds.columns()]) {
        if !delta.is_finite() || delta < 0.0 || (delta == 0.0 && size != Some(1)) {
            return Err(invalid(
                key,
                "expected positive spacing except on a singleton axis",
            ));
        }
    }
    Ok(())
}

/// Pixel Spacing Calibration Type (PS3.3 §10.7.1.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpacingCalibration {
    /// Correction for geometric magnification.
    Geometry,
    /// Calibration against an object of known size.
    Fiducial,
}

/// Top-level spacing attributes, in millimeters as [row, column] pairs.
/// An absent calibration type does not imply uncalibrated pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PixelSpacing<'a> {
    /// Pixel Spacing (0028,0030), also used by classic image planes.
    pub pixel: Option<[f64; 2]>,
    /// Imager Pixel Spacing (0018,1164) at the detector.
    pub imager: Option<[f64; 2]>,
    /// Nominal Scanned Pixel Spacing (0018,2010) in the scanned medium.
    pub nominal_scanned: Option<[f64; 2]>,
    pub calibration: Option<SpacingCalibration>,
    /// Required when calibration is specified.
    pub description: Option<&'a str>,
}

impl PixelSpacing<'_> {
    fn pairs(&self) -> [(Tag, Option<[f64; 2]>); 3] {
        [
            (tag::PIXEL_SPACING, self.pixel),
            (tag::IMAGER_PIXEL_SPACING, self.imager),
            (tag::NOMINAL_SCANNED_PIXEL_SPACING, self.nominal_scanned),
        ]
    }

    fn validate(&self, ds: &Dataset) -> Result<(), DicosError> {
        for (key, pair) in self.pairs() {
            if let Some(pair) = pair {
                check_spacing(ds, key, pair)?;
            }
        }
        if self.calibration.is_some() && self.pixel.is_none() {
            return Err(invalid(
                tag::PIXEL_SPACING,
                "missing calibrated pixel spacing",
            ));
        }
        let key = tag::PIXEL_SPACING_CALIBRATION_DESCRIPTION;
        if let Some(s) = self.description {
            if s.trim_matches(' ').is_empty()
                || s.contains('\\')
                || !crate::attributes::valid_text(Vr::LO, s)
            {
                return Err(invalid(key, "expected one nonempty LO description"));
            }
        } else if self.calibration.is_some() {
            return Err(invalid(key, "missing calibration description"));
        }
        Ok(())
    }
}

pub(crate) fn numbers<const N: usize>(ds: &Dataset, key: Tag) -> Result<[f64; N], DicosError> {
    let error = || invalid(key, "missing or invalid geometry values");
    let e = ds.get(key).ok_or_else(error)?;
    if matches!(
        key,
        tag::IMAGE_POSITION_VOLUME | tag::IMAGE_ORIENTATION_VOLUME
    ) {
        if e.vr != Vr::FD {
            return Err(error());
        }
        return e
            .value
            .as_f64s()
            .and_then(|v| v.try_into().ok())
            .ok_or_else(error);
    }
    if e.vr != Vr::DS {
        return Err(error());
    }
    let values = match &e.value {
        Value::Str(v) => std::slice::from_ref(v),
        Value::Strings(v) => v.as_slice(),
        _ => return Err(error()),
    };
    let mut parts = values.iter().flat_map(|v| v.split('\\'));
    let mut result = [0.0; N];
    for n in &mut result {
        let s = parts.next().ok_or_else(error)?;
        // Historical CT stacks can carry more than 16 bytes per DS.
        // Parse the full precision here. Validation below rejects NaN and infinity.
        *n = s.trim_matches(' ').parse().map_err(|_| error())?;
    }
    if parts.next().is_some() {
        return Err(error());
    }
    Ok(result)
}

impl Dataset {
    /// Explicit Pixel Aspect Ratio as [vertical, horizontal] in the original
    /// integer scale. Missing and empty fields yield None, even with spacing.
    pub fn pixel_aspect_ratio(&self) -> Result<Option<[u32; 2]>, DicosError> {
        use crate::attributes::positive_is;
        let key = tag::PIXEL_ASPECT_RATIO;
        let Some(element) = self.get(key) else {
            return Ok(None);
        };
        let bad = || invalid(key, "expected two positive IS values");
        if element.vr != Vr::IS {
            return Err(bad());
        }
        let values = match &element.value {
            Value::Str(s) if s.trim_matches(' ').is_empty() => return Ok(None),
            Value::Str(s) => std::slice::from_ref(s),
            Value::Strings(v) => v,
            _ => return Err(bad()),
        };
        let mut parts = values.iter().flat_map(|s| s.split('\\'));
        let [Some(vertical), Some(horizontal), None] = [parts.next(), parts.next(), parts.next()]
        else {
            return Err(bad());
        };
        Ok(Some([
            positive_is(key, vertical)?,
            positive_is(key, horizontal)?,
        ]))
    }

    /// Set [vertical, horizontal] in relative units, or remove the ratio.
    /// Both values must be positive even for a single row or column.
    pub fn set_pixel_aspect_ratio(&mut self, ratio: Option<[u32; 2]>) -> Result<(), DicosError> {
        let key = tag::PIXEL_ASPECT_RATIO;
        if let Some(pair) = ratio {
            if pair.iter().any(|&v| v == 0 || v > i32::MAX as u32) {
                return Err(invalid(key, "aspect ratio outside positive IS range"));
            }
            self.insert(Element::new(
                key,
                Vr::IS,
                Value::Strings(pair.map(|v| v.to_string()).into()),
            ));
        } else {
            self.remove(key);
        }
        Ok(())
    }

    /// Read top-level spacing without inferring a measurement from another plane.
    pub fn pixel_spacing(&self) -> Result<PixelSpacing<'_>, DicosError> {
        let text = |key, vr| {
            let Some(e) = self.get(key) else {
                return Ok(None);
            };
            let values = self.get_strs(key);
            match values.as_deref() {
                Some([s]) if e.vr == vr => Ok(Some(*s)),
                _ => Err(invalid(
                    key,
                    "expected one text value with the registered VR",
                )),
            }
        };
        let key = tag::PIXEL_SPACING_CALIBRATION_TYPE;
        let calibration = match text(key, Vr::CS)?.map(|s| s.trim_matches(' ')) {
            None => None,
            Some("GEOMETRY") => Some(SpacingCalibration::Geometry),
            Some("FIDUCIAL") => Some(SpacingCalibration::Fiducial),
            _ => return Err(invalid(key, "expected GEOMETRY or FIDUCIAL")),
        };
        let spacing = PixelSpacing {
            pixel: self.optional_decimals(tag::PIXEL_SPACING)?,
            imager: self.optional_decimals(tag::IMAGER_PIXEL_SPACING)?,
            nominal_scanned: self.optional_decimals(tag::NOMINAL_SCANNED_PIXEL_SPACING)?,
            calibration,
            description: text(tag::PIXEL_SPACING_CALIBRATION_DESCRIPTION, Vr::LO)?,
        };
        spacing.validate(self)?;
        Ok(spacing)
    }

    /// Replace all five top-level spacing attributes. Absent fields are removed.
    /// Leaves enhanced functional groups untouched.
    pub fn set_pixel_spacing(&mut self, spacing: PixelSpacing<'_>) -> Result<(), DicosError> {
        spacing.validate(self)?;
        let mut fields = Vec::with_capacity(5);
        for (key, pair) in spacing.pairs() {
            fields.push((
                key,
                Vr::DS,
                pair.map(|v| decimal_values(key, &v)).transpose()?,
            ));
        }
        let calibration = spacing.calibration.map(|kind| match kind {
            SpacingCalibration::Geometry => "GEOMETRY",
            SpacingCalibration::Fiducial => "FIDUCIAL",
        });
        fields.push((
            tag::PIXEL_SPACING_CALIBRATION_TYPE,
            Vr::CS,
            calibration.map(|s| Value::Str(s.into())),
        ));
        fields.push((
            tag::PIXEL_SPACING_CALIBRATION_DESCRIPTION,
            Vr::LO,
            spacing.description.map(|s| Value::Str(s.into())),
        ));
        for (key, vr, value) in fields {
            if let Some(value) = value {
                self.insert(Element::new(key, vr, value));
            } else {
                self.remove(key);
            }
        }
        Ok(())
    }

    /// Read the six DICOS PRCS to RCS Orientation values in stored order.
    /// No patient or volume coordinate convention is assumed.
    pub fn prcs_to_rcs_orientation(&self) -> Result<Option<[f64; 6]>, DicosError> {
        self.optional_decimals(tag::PRCS_TO_RCS_ORIENTATION)
    }

    /// Write the six orientation values, rounding to fit the DS length limit.
    pub fn set_prcs_to_rcs_orientation(&mut self, values: [f64; 6]) -> Result<(), DicosError> {
        let key = tag::PRCS_TO_RCS_ORIENTATION;
        self.put_dicos_attribute(key, decimal_values(key, &values)?)
    }

    /// Read the DICOS Image Scale Representation as one finite decimal.
    pub fn image_scale_representation(&self) -> Result<Option<f64>, DicosError> {
        Ok(self
            .optional_decimals(tag::IMAGE_SCALE_REPRESENTATION)?
            .map(|[x]| x))
    }

    /// Write the scale, rounding to fit the DS length limit.
    pub fn set_image_scale_representation(&mut self, value: f64) -> Result<(), DicosError> {
        let key = tag::IMAGE_SCALE_REPRESENTATION;
        self.put_dicos_attribute(key, Value::Str(crate::attributes::decimal(key, value)?))
    }

    fn optional_decimals<const N: usize>(&self, key: Tag) -> Result<Option<[f64; N]>, DicosError> {
        if !self.contains(key) {
            return Ok(None);
        }
        let values = numbers(self, key)?;
        if !values.iter().all(|n| n.is_finite()) {
            return Err(invalid(key, "expected finite decimal values"));
        }
        Ok(Some(values))
    }

    /// Read only top-level Image Plane attributes. Some multi-frame files
    /// provide a single plane without locating the individual frames.
    pub fn image_plane(&self) -> Result<Option<FrameGeometry>, DicosError> {
        self.read_plane(None, GeometrySpace::Patient)
    }

    /// Read a zero-based frame's plane from functional groups, an RT Dose
    /// Grid Frame Offset Vector (patient coordinates), or the top-level
    /// Image Plane attributes of a classic single-frame image. Returns None
    /// when neither position nor orientation is present in the requested space.
    /// Never infers a position from slice spacing or another coordinate system.
    pub fn frame_geometry(
        &self,
        frame: usize,
        space: GeometrySpace,
    ) -> Result<Option<FrameGeometry>, DicosError> {
        if space == GeometrySpace::Patient && self.contains(tag::GRID_FRAME_OFFSET_VECTOR) {
            return self.dose_plane(frame).map(|(plane, _)| Some(plane));
        }
        if frame == 0
            && space == GeometrySpace::Patient
            && self.frame_count_for_groups()? == 1
            && !self.contains(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            && !self.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
        {
            return self.image_plane();
        }
        self.read_plane(Some(frame), space)
    }

    // PS3.3 C.8.8.3.2. Return offsets relative to the requested plane,
    // including for legacy axial grids encoded as absolute patient Z.
    pub(crate) fn dose_plane(&self, frame: usize) -> Result<(FrameGeometry, Vec<f64>), DicosError> {
        let key = tag::GRID_FRAME_OFFSET_VECTOR;
        let count = self.frame_count_for_groups()?;
        if count < 2
            || frame >= count
            || self.contains(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            || self.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
            || self
                .get(tag::FRAME_INCREMENT_POINTER)
                .is_none_or(|e| e.vr != Vr::AT || self.get_tag(e.tag) != Some(key))
        {
            return Err(invalid(
                key,
                "expected a multi-frame dose grid and its frame pointer",
            ));
        }
        let mut plane = self
            .image_plane()?
            .ok_or_else(|| invalid(key, "missing dose image plane"))?;
        let error = || invalid(key, "expected one finite monotonic offset per frame");
        let mut offsets = self
            .get_strs(key)
            .filter(|_| self.get(key).is_some_and(|e| e.vr == Vr::DS))
            .ok_or_else(error)?
            .into_iter()
            .flat_map(|s| s.split('\\'))
            .map(|s| {
                s.trim_matches(' ')
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(error)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if offsets.len() != count
            || !(offsets.windows(2).all(|v| v[0] < v[1]) || offsets.windows(2).all(|v| v[0] > v[1]))
        {
            return Err(error());
        }
        let origin = offsets[frame];
        if offsets[0] == 0. {
            let normal = plane.normal();
            for (x, n) in plane.position.iter_mut().zip(normal) {
                *x += origin * n;
            }
        } else if offsets[0] == plane.position[2]
            && plane.row_direction == [1., 0., 0.]
            && plane.column_direction == [0., 1., 0.]
        {
            plane.position[2] = origin;
        } else {
            return Err(invalid(
                key,
                "expected relative offsets or axial patient Z coordinates",
            ));
        }
        plane.validate(self, GeometrySpace::Patient)?;
        for offset in &mut offsets {
            *offset -= origin;
        }
        Ok((plane, offsets))
    }

    fn read_plane(
        &self,
        frame: Option<usize>,
        space: GeometrySpace,
    ) -> Result<Option<FrameGeometry>, DicosError> {
        let [(pg, p), (og, o), (mg, m)] = space.fields();
        let source = |group, key| {
            let Some(frame) = frame else {
                return Ok(self.contains(key).then_some(self));
            };
            match self.functional_group(frame, group)? {
                Some([item]) => Ok(Some(item)),
                Some(_) => Err(invalid(group, "expected exactly one item")),
                None => Ok(None),
            }
        };
        let pos = source(pg, p)?;
        let orient = source(og, o)?;
        if pos.is_none() && orient.is_none() {
            return Ok(None);
        }
        let position = numbers(pos.ok_or_else(|| invalid(p, "missing position"))?, p)?;
        let [a, b, c, x, y, z] =
            numbers(orient.ok_or_else(|| invalid(o, "missing orientation"))?, o)?;
        let pixel_spacing = numbers(
            source(mg, m)?.ok_or_else(|| invalid(m, "missing pixel spacing"))?,
            m,
        )?;
        let geometry = FrameGeometry {
            position,
            row_direction: [a, b, c],
            column_direction: [x, y, z],
            pixel_spacing,
        };
        geometry.validate(self, space)?;
        Ok(Some(geometry))
    }
}

pub(crate) fn decimal_values(key: Tag, values: &[f64]) -> Result<Value, DicosError> {
    values
        .iter()
        .map(|&n| crate::attributes::decimal(key, n))
        .collect::<Result<_, _>>()
        .map(Value::Strings)
}

impl FrameGeometry {
    fn elements(&self, ds: &Dataset, space: GeometrySpace) -> Result<[Element; 3], DicosError> {
        self.validate(ds, space)?;
        let [(_, p), (_, o), (_, m)] = space.fields();
        let field = |key, values: &[f64]| -> Result<Element, DicosError> {
            if space == GeometrySpace::Volume && key != tag::PIXEL_SPACING {
                return Ok(Element::new(key, Vr::FD, Value::F64s(values.to_vec())));
            }
            Ok(Element::new(key, Vr::DS, decimal_values(key, values)?))
        };
        let [a, b, c] = self.row_direction;
        let [x, y, z] = self.column_direction;
        Ok([
            field(p, &self.position)?,
            field(o, &[a, b, c, x, y, z])?,
            field(m, &self.pixel_spacing)?,
        ])
    }
}

impl Dataset {
    /// Write top-level patient coordinates for a classic single-frame image.
    /// Decimal strings are rounded when necessary to fit the 16-byte DS limit.
    pub fn set_image_plane(&mut self, geometry: FrameGeometry) -> Result<(), DicosError> {
        if self.frame_count_for_groups()? != 1
            || self.pixel_data().is_some_and(|p| p.num_frames() != 1)
            || self.contains(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            || self.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
        {
            return Err(DicosError::Validation(
                "expected a classic single-frame image".into(),
            ));
        }
        for e in geometry.elements(self, GeometrySpace::Patient)? {
            self.insert(e);
        }
        Ok(())
    }

    /// Write enhanced image functional groups in stored frame order.
    /// Set the frame count or pixel data first. Pixel spacing applies to
    /// both coordinate systems. Other attributes in each group are retained.
    /// This does not convert classic top-level planes to functional groups.
    /// Decimal strings are rounded when necessary to fit the 16-byte DS limit.
    pub fn set_frame_geometries(
        &mut self,
        space: GeometrySpace,
        planes: &[FrameGeometry],
    ) -> Result<(), DicosError> {
        let shared = tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let local = tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        if !self.contains(shared)
            && !self.contains(local)
            && (self.contains(tag::IMAGE_POSITION_PATIENT)
                || self.contains(tag::IMAGE_ORIENTATION_PATIENT))
        {
            return Err(DicosError::Validation(
                "use set_image_plane for classic image geometry".into(),
            ));
        }
        // Patient coordinates and pixel spacing must agree for repeated
        // stack positions. Volume geometry also writes Pixel Spacing.
        if self.contains(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) {
            let mut seen = std::collections::BTreeMap::new();
            for (i, plane) in planes.iter().enumerate() {
                let Some(position) = self.frame_stack_position(i)? else {
                    continue;
                };
                if let Some(previous) = seen.insert(position, plane) {
                    if previous.pixel_spacing != plane.pixel_spacing
                        || (space == GeometrySpace::Patient && previous != plane)
                    {
                        return Err(invalid(
                            tag::IN_STACK_POSITION_NUMBER,
                            "conflicting geometry at the same stack position",
                        ));
                    }
                }
            }
        }
        let values = planes
            .iter()
            .map(|plane| {
                plane
                    .elements(self, space)
                    .map(|fields| fields.map(|e| [e]))
            })
            .collect::<Result<_, _>>()?;
        self.set_frame_groups(space.fields().map(|(key, _)| key), values, &[])
    }
}
