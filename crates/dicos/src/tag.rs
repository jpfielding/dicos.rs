//! DICOS/DICOM Tag definitions.
//!
//! A Tag is a `(group, element)` pair that uniquely identifies a data element
//! within a DICOS dataset. Tags are organized by functional modules following
//! the NEMA DICOS and DICOM standards.

use std::fmt;

/// A DICOM/DICOS tag consisting of a group number and element number.
///
/// Tags are ordered first by group, then by element, matching the on-disk
/// ordering required by the DICOM file format.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Tag {
    pub group: u16,
    pub element: u16,
}

impl Tag {
    /// Creates a new Tag from group and element numbers.
    #[inline]
    pub const fn new(group: u16, element: u16) -> Self {
        Self { group, element }
    }

    /// Returns `true` if this is a private tag (odd group number).
    #[inline]
    pub fn is_private(self) -> bool {
        self.group % 2 == 1
    }

    /// Returns `true` if this tag is in the File Meta Information group (0002).
    #[inline]
    pub fn is_group_0002(self) -> bool {
        self.group == 0x0002
    }

    /// True for the sixteen even overlay groups 6000 through 601E.
    pub fn is_overlay_group(self) -> bool {
        (0x6000..=0x601e).contains(&self.group) && !self.is_private()
    }

    /// Returns a human-readable name for well-known tags, or an empty string
    /// for unrecognized tags.
    pub fn name(self) -> &'static str {
        dictionary(self).map_or("", |(keyword, _)| keyword)
    }
}

impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name();
        if name.is_empty() {
            write!(f, "({:04X},{:04X})", self.group, self.element)
        } else {
            write!(f, "({:04X},{:04X}) {}", self.group, self.element, name)
        }
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({:04X},{:04X})", self.group, self.element)
    }
}

mod registry;
use crate::Vr;

#[derive(Clone, Copy)]
enum Representation {
    Fixed(Vr),
    PixelWord,
    ByteOrWord,
    Lut,
    GrayLut,
}

impl Representation {
    fn implicit(self, signed: bool) -> Vr {
        match self {
            Self::Fixed(vr) => vr,
            Self::PixelWord if signed => Vr::SS,
            Self::PixelWord => Vr::US,
            Self::ByteOrWord | Self::Lut | Self::GrayLut => Vr::OW,
        }
    }
}

fn entry(key: Tag) -> Option<(&'static str, Representation, ValueMultiplicity)> {
    if key.is_private() {
        return None;
    }
    let address = u32::from(key.group) << 16 | u32::from(key.element);
    if let Ok(i) = registry::EXACT.binary_search_by_key(&address, |e| e.0) {
        let (_, keyword, vr, vm) = registry::EXACT[i];
        return Some((keyword, vr, vm));
    }
    // PS3.5 §7.6 restricts repeating overlays to sixteen even groups.
    // An exact entry takes precedence over retired coefficient patterns.
    match key.group {
        0x0020 | 0x0028 | 0x1000 | 0x1010 | 0x5000..=0x501e | 0x6000..=0x601e | 0x7f00..=0x7ffe => {
        }
        _ => return None,
    }
    registry::REPEATING
        .iter()
        .find_map(|&(mask, value, keyword, vr, vm)| {
            (address & mask == value).then_some((keyword, vr, vm))
        })
}

/// Only a unique public representation can replace an explicit UN.
pub(crate) fn fixed_vr(key: Tag) -> Option<Vr> {
    match entry(key)?.1 {
        Representation::Fixed(vr) => Some(vr),
        _ => None,
    }
}

pub(crate) fn dictionary(key: Tag) -> Option<(&'static str, Vr)> {
    entry(key).map(|(name, vr, _)| (name, vr.implicit(false)))
}

/// Number of values in a populated element. A sequence counts as one value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueMultiplicity {
    Exact(u8),
    Bounded(u8, u8),
    AtLeast(u8),
    MultipleOf(u8),
}

impl ValueMultiplicity {
    pub fn allows(self, count: usize) -> bool {
        match self {
            Self::Exact(n) => count == usize::from(n),
            Self::Bounded(min, max) => (usize::from(min)..=usize::from(max)).contains(&count),
            Self::AtLeast(min) => count >= usize::from(min),
            Self::MultipleOf(n) => count > 0 && n != 0 && count % usize::from(n) == 0,
        }
    }
}

impl fmt::Display for ValueMultiplicity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(n) => write!(f, "{n}"),
            Self::Bounded(min, max) => write!(f, "{min}-{max}"),
            Self::AtLeast(min) => write!(f, "{min}-n"),
            Self::MultipleOf(n) => write!(f, "{n}-{n}n"),
        }
    }
}

impl Tag {
    pub(crate) fn is_pixel_word(self) -> bool {
        matches!(entry(self), Some((_, Representation::PixelWord, _)))
    }

    pub(crate) fn is_lut_descriptor(self) -> bool {
        matches!(
            self,
            LUT_DESCRIPTOR
                | RED_PALETTE_COLOR_LUT_DESCRIPTOR
                | GREEN_PALETTE_COLOR_LUT_DESCRIPTOR
                | BLUE_PALETTE_COLOR_LUT_DESCRIPTOR
        )
    }

    /// Registered multiplicity for this VR. Numeric LUT data may have
    /// multiple values, while OW counts as one. Unregistered pairs return None.
    pub fn value_multiplicity(self, vr: Vr) -> Option<ValueMultiplicity> {
        let (_, encoding, vm) = entry(self)?;
        match (encoding, vr) {
            (Representation::GrayLut, Vr::US | Vr::SS) | (Representation::Lut, Vr::US) => {
                Some(ValueMultiplicity::AtLeast(1))
            }
            (Representation::PixelWord, Vr::SS) | (Representation::ByteOrWord, Vr::OB) => Some(vm),
            _ if encoding.implicit(false) == vr => Some(vm),
            _ => None,
        }
    }

    /// Resolve Implicit VR Little Endian using the enclosing pixel signedness.
    /// Private creator reservations use LO. Unknown elements return None.
    pub fn implicit_vr(self, signed_pixels: bool) -> Option<Vr> {
        if self.is_private_creator() {
            return Some(Vr::LO);
        }
        entry(self).map(|(_, vr, _)| vr.implicit(signed_pixels))
    }
}

// Stable Rust names for common DICOS and DICOM attributes.

pub const FILE_META_INFORMATION_GROUP_LENGTH: Tag = Tag::new(0x0002, 0x0000);
pub const FILE_META_INFORMATION_VERSION: Tag = Tag::new(0x0002, 0x0001);
pub const MEDIA_STORAGE_SOP_CLASS_UID: Tag = Tag::new(0x0002, 0x0002);
pub const MEDIA_STORAGE_SOP_INSTANCE_UID: Tag = Tag::new(0x0002, 0x0003);
pub const TRANSFER_SYNTAX_UID: Tag = Tag::new(0x0002, 0x0010);
pub const IMPLEMENTATION_CLASS_UID: Tag = Tag::new(0x0002, 0x0012);
pub const IMPLEMENTATION_VERSION_NAME: Tag = Tag::new(0x0002, 0x0013);
pub const SOURCE_APPLICATION_ENTITY_TITLE: Tag = Tag::new(0x0002, 0x0016);
pub const SENDING_APPLICATION_ENTITY_TITLE: Tag = Tag::new(0x0002, 0x0017);
pub const RECEIVING_APPLICATION_ENTITY_TITLE: Tag = Tag::new(0x0002, 0x0018);
pub const SOURCE_PRESENTATION_ADDRESS: Tag = Tag::new(0x0002, 0x0026);
pub const SENDING_PRESENTATION_ADDRESS: Tag = Tag::new(0x0002, 0x0027);
pub const RECEIVING_PRESENTATION_ADDRESS: Tag = Tag::new(0x0002, 0x0028);
pub const RTV_META_INFORMATION_VERSION: Tag = Tag::new(0x0002, 0x0031);
pub const RTV_COMMUNICATION_SOP_CLASS_UID: Tag = Tag::new(0x0002, 0x0032);
pub const RTV_COMMUNICATION_SOP_INSTANCE_UID: Tag = Tag::new(0x0002, 0x0033);
pub const RTV_SOURCE_IDENTIFIER: Tag = Tag::new(0x0002, 0x0035);
pub const RTV_FLOW_IDENTIFIER: Tag = Tag::new(0x0002, 0x0036);
pub const RTV_FLOW_RTP_SAMPLING_RATE: Tag = Tag::new(0x0002, 0x0037);
pub const RTV_FLOW_ACTUAL_FRAME_DURATION: Tag = Tag::new(0x0002, 0x0038);
pub const PRIVATE_INFORMATION_CREATOR_UID: Tag = Tag::new(0x0002, 0x0100);
pub const PRIVATE_INFORMATION: Tag = Tag::new(0x0002, 0x0102);

pub const SPECIFIC_CHARACTER_SET: Tag = Tag::new(0x0008, 0x0005);
pub const IMAGE_TYPE: Tag = Tag::new(0x0008, 0x0008);
pub const INSTANCE_CREATION_DATE: Tag = Tag::new(0x0008, 0x0012);
pub const INSTANCE_CREATION_TIME: Tag = Tag::new(0x0008, 0x0013);
pub const INSTANCE_CREATOR_UID: Tag = Tag::new(0x0008, 0x0014);
pub const RECOGNITION_CODE: Tag = Tag::new(0x0008, 0x0010);
pub const SOP_CLASS_UID: Tag = Tag::new(0x0008, 0x0016);
pub const SOP_INSTANCE_UID: Tag = Tag::new(0x0008, 0x0018);
pub const STUDY_DATE: Tag = Tag::new(0x0008, 0x0020);
pub const SERIES_DATE: Tag = Tag::new(0x0008, 0x0021);
pub const ACQUISITION_DATE: Tag = Tag::new(0x0008, 0x0022);
pub const CONTENT_DATE: Tag = Tag::new(0x0008, 0x0023);
pub const ACQUISITION_DATE_TIME: Tag = Tag::new(0x0008, 0x002A);
pub const STUDY_TIME: Tag = Tag::new(0x0008, 0x0030);
pub const SERIES_TIME: Tag = Tag::new(0x0008, 0x0031);
pub const ACQUISITION_TIME: Tag = Tag::new(0x0008, 0x0032);
pub const CONTENT_TIME: Tag = Tag::new(0x0008, 0x0033);
pub const ACCESSION_NUMBER: Tag = Tag::new(0x0008, 0x0050);
pub const MODALITY: Tag = Tag::new(0x0008, 0x0060);
pub const PRESENTATION_INTENT_TYPE: Tag = Tag::new(0x0008, 0x0068);
pub const MANUFACTURER: Tag = Tag::new(0x0008, 0x0070);
pub const INSTITUTION_NAME: Tag = Tag::new(0x0008, 0x0080);
pub const INSTITUTION_ADDRESS: Tag = Tag::new(0x0008, 0x0081);
pub const INSTITUTION_CODE_SEQUENCE: Tag = Tag::new(0x0008, 0x0082);
pub const CODE_VALUE: Tag = Tag::new(0x0008, 0x0100);
pub const EXTENDED_CODE_VALUE: Tag = Tag::new(0x0008, 0x0101);
pub const CODING_SCHEME_DESIGNATOR: Tag = Tag::new(0x0008, 0x0102);
pub const CODING_SCHEME_VERSION: Tag = Tag::new(0x0008, 0x0103);
pub const CODE_MEANING: Tag = Tag::new(0x0008, 0x0104);
pub const MAPPING_RESOURCE: Tag = Tag::new(0x0008, 0x0105);
pub const CONTEXT_GROUP_VERSION: Tag = Tag::new(0x0008, 0x0106);
pub const CONTEXT_GROUP_LOCAL_VERSION: Tag = Tag::new(0x0008, 0x0107);
pub const EXTENDED_CODE_MEANING: Tag = Tag::new(0x0008, 0x0108);
pub const CODING_SCHEME_RESOURCES_SEQUENCE: Tag = Tag::new(0x0008, 0x0109);
pub const CODING_SCHEME_URL_TYPE: Tag = Tag::new(0x0008, 0x010A);
pub const CONTEXT_GROUP_EXTENSION_FLAG: Tag = Tag::new(0x0008, 0x010B);
pub const CODING_SCHEME_UID: Tag = Tag::new(0x0008, 0x010C);
pub const CONTEXT_GROUP_EXTENSION_CREATOR_UID: Tag = Tag::new(0x0008, 0x010D);
pub const CODING_SCHEME_URL: Tag = Tag::new(0x0008, 0x010E);
pub const CONTEXT_IDENTIFIER: Tag = Tag::new(0x0008, 0x010F);
pub const CODING_SCHEME_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0008, 0x0110);
pub const CODING_SCHEME_REGISTRY: Tag = Tag::new(0x0008, 0x0112);
pub const CODING_SCHEME_EXTERNAL_ID: Tag = Tag::new(0x0008, 0x0114);
pub const CODING_SCHEME_NAME: Tag = Tag::new(0x0008, 0x0115);
pub const CODING_SCHEME_RESPONSIBLE_ORGANIZATION: Tag = Tag::new(0x0008, 0x0116);
pub const CONTEXT_UID: Tag = Tag::new(0x0008, 0x0117);
pub const MAPPING_RESOURCE_UID: Tag = Tag::new(0x0008, 0x0118);
pub const LONG_CODE_VALUE: Tag = Tag::new(0x0008, 0x0119);
pub const URN_CODE_VALUE: Tag = Tag::new(0x0008, 0x0120);
pub const EQUIVALENT_CODE_SEQUENCE: Tag = Tag::new(0x0008, 0x0121);
pub const MAPPING_RESOURCE_NAME: Tag = Tag::new(0x0008, 0x0122);
pub const CONTEXT_GROUP_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0008, 0x0123);
pub const MAPPING_RESOURCE_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0008, 0x0124);
pub const TIMEZONE_OFFSET_FROM_UTC: Tag = Tag::new(0x0008, 0x0201);
pub const PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE: Tag = Tag::new(0x0008, 0x0300);
pub const PRIVATE_GROUP_REFERENCE: Tag = Tag::new(0x0008, 0x0301);
pub const PRIVATE_CREATOR_REFERENCE: Tag = Tag::new(0x0008, 0x0302);
pub const BLOCK_IDENTIFYING_INFORMATION_STATUS: Tag = Tag::new(0x0008, 0x0303);
pub const NONIDENTIFYING_PRIVATE_ELEMENTS: Tag = Tag::new(0x0008, 0x0304);
pub const DEIDENTIFICATION_ACTION_SEQUENCE: Tag = Tag::new(0x0008, 0x0305);
pub const IDENTIFYING_PRIVATE_ELEMENTS: Tag = Tag::new(0x0008, 0x0306);
pub const DEIDENTIFICATION_ACTION: Tag = Tag::new(0x0008, 0x0307);
pub const PRIVATE_DATA_ELEMENT: Tag = Tag::new(0x0008, 0x0308);
pub const PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY: Tag = Tag::new(0x0008, 0x0309);
pub const PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION: Tag = Tag::new(0x0008, 0x030A);
pub const PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS: Tag = Tag::new(0x0008, 0x030B);
pub const PRIVATE_DATA_ELEMENT_NAME: Tag = Tag::new(0x0008, 0x030C);
pub const PRIVATE_DATA_ELEMENT_KEYWORD: Tag = Tag::new(0x0008, 0x030D);
pub const PRIVATE_DATA_ELEMENT_DESCRIPTION: Tag = Tag::new(0x0008, 0x030E);
pub const PRIVATE_DATA_ELEMENT_ENCODING: Tag = Tag::new(0x0008, 0x030F);
pub const PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE: Tag = Tag::new(0x0008, 0x0310);
pub const STATION_NAME: Tag = Tag::new(0x0008, 0x1010);
pub const INSTITUTIONAL_DEPARTMENT_NAME: Tag = Tag::new(0x0008, 0x1040);
pub const INSTITUTIONAL_DEPARTMENT_TYPE_CODE_SEQUENCE: Tag = Tag::new(0x0008, 0x1041);
pub const OPERATORS_NAME: Tag = Tag::new(0x0008, 0x1070);
pub const OPERATOR_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0008, 0x1072);
pub const STUDY_DESCRIPTION: Tag = Tag::new(0x0008, 0x1030);
pub const SERIES_DESCRIPTION: Tag = Tag::new(0x0008, 0x103E);
pub const MANUFACTURER_MODEL_NAME: Tag = Tag::new(0x0008, 0x1090);
pub const REFERENCED_STUDY_SEQUENCE: Tag = Tag::new(0x0008, 0x1110);
pub const REFERENCED_PERFORMED_PROCEDURE_STEP_SEQUENCE: Tag = Tag::new(0x0008, 0x1111);
pub const REFERENCED_SERIES_SEQUENCE: Tag = Tag::new(0x0008, 0x1115);
pub const REFERENCED_IMAGE_SEQUENCE: Tag = Tag::new(0x0008, 0x1140);
pub const REFERENCED_INSTANCE_SEQUENCE: Tag = Tag::new(0x0008, 0x114A);
pub const REFERENCED_SOP_CLASS_UID: Tag = Tag::new(0x0008, 0x1150);
pub const REFERENCED_SOP_INSTANCE_UID: Tag = Tag::new(0x0008, 0x1155);
pub const REFERENCED_FRAME_NUMBER: Tag = Tag::new(0x0008, 0x1160);
pub const SIMPLE_FRAME_LIST: Tag = Tag::new(0x0008, 0x1161);
pub const CALCULATED_FRAME_LIST: Tag = Tag::new(0x0008, 0x1162);
pub const TIME_RANGE: Tag = Tag::new(0x0008, 0x1163);
pub const FRAME_EXTRACTION_SEQUENCE: Tag = Tag::new(0x0008, 0x1164);
pub const MULTI_FRAME_SOURCE_SOP_INSTANCE_UID: Tag = Tag::new(0x0008, 0x1167);
pub const REFERENCED_SOP_SEQUENCE: Tag = Tag::new(0x0008, 0x1199);
pub const STUDIES_CONTAINING_OTHER_REFERENCED_INSTANCES_SEQUENCE: Tag = Tag::new(0x0008, 0x1200);
pub const DERIVATION_DESCRIPTION: Tag = Tag::new(0x0008, 0x2111);
pub const SOURCE_IMAGE_SEQUENCE: Tag = Tag::new(0x0008, 0x2112);
pub const START_TRIM: Tag = Tag::new(0x0008, 0x2142);
pub const STOP_TRIM: Tag = Tag::new(0x0008, 0x2143);
pub const ANATOMIC_REGION_SEQUENCE: Tag = Tag::new(0x0008, 0x2218);
pub const FRAME_TYPE: Tag = Tag::new(0x0008, 0x9007);
pub const REFERENCED_RAW_DATA_SEQUENCE: Tag = Tag::new(0x0008, 0x9121);
pub const DERIVATION_IMAGE_SEQUENCE: Tag = Tag::new(0x0008, 0x9124);
pub const PIXEL_PRESENTATION: Tag = Tag::new(0x0008, 0x9205);
pub const DERIVATION_CODE_SEQUENCE: Tag = Tag::new(0x0008, 0x9215);

pub const PATIENT_NAME: Tag = Tag::new(0x0010, 0x0010);
pub const PATIENT_ID: Tag = Tag::new(0x0010, 0x0020);
pub const PATIENT_BIRTH_DATE: Tag = Tag::new(0x0010, 0x0030);
pub const PATIENT_SEX: Tag = Tag::new(0x0010, 0x0040);
pub const OTHER_PATIENT_IDS_SEQUENCE: Tag = Tag::new(0x0010, 0x1002);
pub const PATIENT_AGE: Tag = Tag::new(0x0010, 0x1010);
pub const PATIENT_COMMENTS: Tag = Tag::new(0x0010, 0x4000);

pub const CONTRAST_BOLUS_AGENT_SEQUENCE: Tag = Tag::new(0x0018, 0x0012);
pub const CONTRAST_BOLUS_ADMINISTRATION_ROUTE_SEQUENCE: Tag = Tag::new(0x0018, 0x0014);
pub const SCAN_OPTIONS: Tag = Tag::new(0x0018, 0x0022);
pub const SLICE_THICKNESS: Tag = Tag::new(0x0018, 0x0050);
pub const KVP: Tag = Tag::new(0x0018, 0x0060);
pub const SPACING_BETWEEN_SLICES: Tag = Tag::new(0x0018, 0x0088);
pub const DATA_COLLECTION_DIAMETER: Tag = Tag::new(0x0018, 0x0090);
pub const DEVICE_SERIAL_NUMBER: Tag = Tag::new(0x0018, 0x1000);
pub const DEVICE_UID: Tag = Tag::new(0x0018, 0x1002);
pub const UNIQUE_DEVICE_IDENTIFIER: Tag = Tag::new(0x0018, 0x1009);
pub const UDI_SEQUENCE: Tag = Tag::new(0x0018, 0x100A);
pub const MANUFACTURER_DEVICE_CLASS_UID: Tag = Tag::new(0x0018, 0x100B);
pub const SOFTWARE_VERSIONS: Tag = Tag::new(0x0018, 0x1020);
pub const SPATIAL_RESOLUTION: Tag = Tag::new(0x0018, 0x1050);
pub const PAGE_NUMBER_VECTOR: Tag = Tag::new(0x0018, 0x2001);
pub const FRAME_LABEL_VECTOR: Tag = Tag::new(0x0018, 0x2002);
pub const FRAME_PRIMARY_ANGLE_VECTOR: Tag = Tag::new(0x0018, 0x2003);
pub const FRAME_SECONDARY_ANGLE_VECTOR: Tag = Tag::new(0x0018, 0x2004);
pub const SLICE_LOCATION_VECTOR: Tag = Tag::new(0x0018, 0x2005);
pub const DISPLAY_WINDOW_LABEL_VECTOR: Tag = Tag::new(0x0018, 0x2006);
pub const GRID_FRAME_OFFSET_VECTOR: Tag = Tag::new(0x3004, 0x000C);
pub const FRAME_TIME: Tag = Tag::new(0x0018, 0x1063);
pub const FRAME_TIME_VECTOR: Tag = Tag::new(0x0018, 0x1065);
pub const FRAME_DELAY: Tag = Tag::new(0x0018, 0x1066);
pub const RECONSTRUCTION_DIAMETER: Tag = Tag::new(0x0018, 0x1100);
pub const DISTANCE_SOURCE_TO_DETECTOR: Tag = Tag::new(0x0018, 0x1110);
pub const DISTANCE_SOURCE_TO_PATIENT: Tag = Tag::new(0x0018, 0x1111);
pub const GANTRY_DETECTOR_TILT: Tag = Tag::new(0x0018, 0x1120);
pub const TABLE_HEIGHT: Tag = Tag::new(0x0018, 0x1130);
pub const ROTATION_DIRECTION: Tag = Tag::new(0x0018, 0x1140);
pub const FIELD_OF_VIEW_SHAPE: Tag = Tag::new(0x0018, 0x1147);
pub const FIELD_OF_VIEW_DIMENSIONS: Tag = Tag::new(0x0018, 0x1149);
pub const EXPOSURE_TIME: Tag = Tag::new(0x0018, 0x1150);
pub const XRAY_TUBE_CURRENT: Tag = Tag::new(0x0018, 0x1151);
pub const EXPOSURE: Tag = Tag::new(0x0018, 0x1152);
pub const EXPOSURE_IN_UAS: Tag = Tag::new(0x0018, 0x1153);
pub const IMAGE_AND_FLUOROSCOPY_AREA_DOSE_PRODUCT: Tag = Tag::new(0x0018, 0x115E);
pub const FILTER_TYPE: Tag = Tag::new(0x0018, 0x1160);
pub const IMAGER_PIXEL_SPACING: Tag = Tag::new(0x0018, 0x1164);
pub const GRID: Tag = Tag::new(0x0018, 0x1166);
pub const GENERATOR_POWER: Tag = Tag::new(0x0018, 0x1170);
pub const FOCAL_SPOT_SIZE: Tag = Tag::new(0x0018, 0x1190);
pub const ANODE_TARGET_MATERIAL: Tag = Tag::new(0x0018, 0x1191);
pub const BODY_PART_THICKNESS: Tag = Tag::new(0x0018, 0x11A0);
pub const COMPRESSION_FORCE: Tag = Tag::new(0x0018, 0x11A2);
pub const DATE_OF_LAST_CALIBRATION: Tag = Tag::new(0x0018, 0x1200);
pub const TIME_OF_LAST_CALIBRATION: Tag = Tag::new(0x0018, 0x1201);
pub const DATE_TIME_OF_LAST_CALIBRATION: Tag = Tag::new(0x0018, 0x1202);
pub const CALIBRATION_DATE_TIME: Tag = Tag::new(0x0018, 0x1203);
pub const DATE_OF_MANUFACTURE: Tag = Tag::new(0x0018, 0x1204);
pub const DATE_OF_INSTALLATION: Tag = Tag::new(0x0018, 0x1205);
pub const CONVOLUTION_KERNEL: Tag = Tag::new(0x0018, 0x1210);
pub const WATER_EQUIVALENT_DIAMETER: Tag = Tag::new(0x0018, 0x1271);
pub const WATER_EQUIVALENT_DIAMETER_CALCULATION_METHOD_CODE_SEQUENCE: Tag =
    Tag::new(0x0018, 0x1272);
pub const NOMINAL_SCANNED_PIXEL_SPACING: Tag = Tag::new(0x0018, 0x2010);
pub const SENSITIVITY_VALUE: Tag = Tag::new(0x0018, 0x6000);
pub const SEQUENCE_OF_ULTRASOUND_REGIONS: Tag = Tag::new(0x0018, 0x6011);
pub const DETECTOR_CONDITIONS_NOMINAL_FLAG: Tag = Tag::new(0x0018, 0x7000);
pub const DETECTOR_TEMPERATURE: Tag = Tag::new(0x0018, 0x7001);
pub const DETECTOR_TYPE: Tag = Tag::new(0x0018, 0x7004);
pub const DETECTOR_CONFIGURATION: Tag = Tag::new(0x0018, 0x7005);
pub const DETECTOR_DESCRIPTION: Tag = Tag::new(0x0018, 0x7006);
pub const DETECTOR_ID: Tag = Tag::new(0x0018, 0x700A);
pub const DETECTOR_ACTIVE_TIME: Tag = Tag::new(0x0018, 0x7014);
pub const DETECTOR_ACTIVATION_OFFSET: Tag = Tag::new(0x0018, 0x7016);
pub const DETECTOR_BINNING: Tag = Tag::new(0x0018, 0x701A);
pub const DETECTOR_ELEMENT_PHYSICAL_SIZE: Tag = Tag::new(0x0018, 0x7020);
pub const DETECTOR_ELEMENT_SPACING: Tag = Tag::new(0x0018, 0x7022);
pub const DETECTOR_ACTIVE_DIMENSIONS: Tag = Tag::new(0x0018, 0x7026);
pub const DETECTOR_MANUFACTURER_NAME: Tag = Tag::new(0x0018, 0x702A);
pub const DETECTOR_MANUFACTURER_MODEL_NAME: Tag = Tag::new(0x0018, 0x702B);
pub const EXPOSURE_CONTROL_MODE: Tag = Tag::new(0x0018, 0x7060);
pub const EXPOSURE_CONTROL_MODE_DESCRIPTION: Tag = Tag::new(0x0018, 0x7062);
pub const EXPOSURE_STATUS: Tag = Tag::new(0x0018, 0x7064);
pub const PHOTOTIMER_SETTING: Tag = Tag::new(0x0018, 0x7065);
pub const EXPOSURE_TIME_IN_US: Tag = Tag::new(0x0018, 0x8150);
pub const XRAY_TUBE_CURRENT_IN_UA: Tag = Tag::new(0x0018, 0x8151);
pub const FRAME_ACQUISITION_DATE_TIME: Tag = Tag::new(0x0018, 0x9074);
pub const FRAME_REFERENCE_DATE_TIME: Tag = Tag::new(0x0018, 0x9151);
pub const FRAME_ACQUISITION_DURATION: Tag = Tag::new(0x0018, 0x9220);
pub const MR_IMAGE_FRAME_TYPE_SEQUENCE: Tag = Tag::new(0x0018, 0x9226);
pub const CT_ACQUISITION_TYPE_SEQUENCE: Tag = Tag::new(0x0018, 0x9301);
pub const ACQUISITION_TYPE: Tag = Tag::new(0x0018, 0x9302);
pub const TUBE_ANGLE: Tag = Tag::new(0x0018, 0x9303);
pub const CT_ACQUISITION_DETAILS_SEQUENCE: Tag = Tag::new(0x0018, 0x9304);
pub const SINGLE_COLLIMATION_WIDTH: Tag = Tag::new(0x0018, 0x9306);
pub const TOTAL_COLLIMATION_WIDTH: Tag = Tag::new(0x0018, 0x9307);
pub const CT_TABLE_DYNAMICS_SEQUENCE: Tag = Tag::new(0x0018, 0x9308);
pub const TABLE_SPEED: Tag = Tag::new(0x0018, 0x9309);
pub const TABLE_FEED_PER_ROTATION: Tag = Tag::new(0x0018, 0x9310);
pub const SPIRAL_PITCH_FACTOR: Tag = Tag::new(0x0018, 0x9311);
pub const CT_GEOMETRY_SEQUENCE: Tag = Tag::new(0x0018, 0x9312);
pub const CT_RECONSTRUCTION_SEQUENCE: Tag = Tag::new(0x0018, 0x9314);
pub const CT_EXPOSURE_SEQUENCE: Tag = Tag::new(0x0018, 0x9321);
pub const EXPOSURE_MODULATION_TYPE: Tag = Tag::new(0x0018, 0x9323);
pub const ESTIMATED_DOSE_SAVING: Tag = Tag::new(0x0018, 0x9324);
pub const CT_XRAY_DETAILS_SEQUENCE: Tag = Tag::new(0x0018, 0x9325);
pub const CT_POSITION_SEQUENCE: Tag = Tag::new(0x0018, 0x9326);
pub const EXPOSURE_TIME_IN_MS: Tag = Tag::new(0x0018, 0x9328);
pub const CT_IMAGE_FRAME_TYPE_SEQUENCE: Tag = Tag::new(0x0018, 0x9329);
pub const CT_XRAY_TUBE_CURRENT_IN_MA: Tag = Tag::new(0x0018, 0x9330);
pub const CT_EXPOSURE_IN_MAS: Tag = Tag::new(0x0018, 0x9332);

pub const CONTRAST_BOLUS_INGREDIENT_CODE_SEQUENCE: Tag = Tag::new(0x0018, 0x9338);
pub const CONTRAST_BOLUS_USAGE_SEQUENCE: Tag = Tag::new(0x0018, 0x9341);
pub const CTDI_VOL: Tag = Tag::new(0x0018, 0x9345);
pub const CTDI_PHANTOM_TYPE_CODE_SEQUENCE: Tag = Tag::new(0x0018, 0x9346);
pub const MULTIENERGY_CT_ACQUISITION: Tag = Tag::new(0x0018, 0x9361);
pub const MULTIENERGY_CT_ACQUISITION_SEQUENCE: Tag = Tag::new(0x0018, 0x9362);
pub const MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE: Tag = Tag::new(0x0018, 0x9365);
pub const XRAY_SOURCE_INDEX: Tag = Tag::new(0x0018, 0x9366);
pub const XRAY_SOURCE_ID: Tag = Tag::new(0x0018, 0x9367);
pub const MULTIENERGY_SOURCE_TECHNIQUE: Tag = Tag::new(0x0018, 0x9368);
pub const SOURCE_START_DATE_TIME: Tag = Tag::new(0x0018, 0x9369);
pub const SOURCE_END_DATE_TIME: Tag = Tag::new(0x0018, 0x936A);
pub const SWITCHING_PHASE_NUMBER: Tag = Tag::new(0x0018, 0x936B);
pub const SWITCHING_PHASE_NOMINAL_DURATION: Tag = Tag::new(0x0018, 0x936C);
pub const SWITCHING_PHASE_TRANSITION_DURATION: Tag = Tag::new(0x0018, 0x936D);
pub const EFFECTIVE_BIN_ENERGY: Tag = Tag::new(0x0018, 0x936E);
pub const MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE: Tag = Tag::new(0x0018, 0x936F);
pub const XRAY_DETECTOR_INDEX: Tag = Tag::new(0x0018, 0x9370);
pub const XRAY_DETECTOR_ID: Tag = Tag::new(0x0018, 0x9371);
pub const MULTIENERGY_DETECTOR_TYPE: Tag = Tag::new(0x0018, 0x9372);
pub const XRAY_DETECTOR_LABEL: Tag = Tag::new(0x0018, 0x9373);
pub const NOMINAL_MAX_ENERGY: Tag = Tag::new(0x0018, 0x9374);
pub const NOMINAL_MIN_ENERGY: Tag = Tag::new(0x0018, 0x9375);
pub const REFERENCED_XRAY_DETECTOR_INDEX: Tag = Tag::new(0x0018, 0x9376);
pub const REFERENCED_XRAY_SOURCE_INDEX: Tag = Tag::new(0x0018, 0x9377);
pub const REFERENCED_PATH_INDEX: Tag = Tag::new(0x0018, 0x9378);
pub const MULTIENERGY_CT_PATH_SEQUENCE: Tag = Tag::new(0x0018, 0x9379);
pub const MULTIENERGY_CT_PATH_INDEX: Tag = Tag::new(0x0018, 0x937A);
pub const MULTIENERGY_ACQUISITION_DESCRIPTION: Tag = Tag::new(0x0018, 0x937B);
pub const IRRADIATION_EVENT_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0018, 0x9477);
pub const FUNCTIONAL_MR_SEQUENCE: Tag = Tag::new(0x0018, 0x9621);
pub const US_IMAGE_DESCRIPTION_SEQUENCE: Tag = Tag::new(0x0018, 0x9806);
pub const IMAGE_DATA_TYPE_SEQUENCE: Tag = Tag::new(0x0018, 0x9807);
pub const DATA_TYPE: Tag = Tag::new(0x0018, 0x9808);
pub const ALIASED_DATA_TYPE: Tag = Tag::new(0x0018, 0x980B);
pub const ZERO_VELOCITY_PIXEL_VALUE: Tag = Tag::new(0x0018, 0x9810);
pub const CONTRIBUTING_EQUIPMENT_SEQUENCE: Tag = Tag::new(0x0018, 0xA001);
pub const CONTRIBUTION_DATE_TIME: Tag = Tag::new(0x0018, 0xA002);
pub const CONTRIBUTION_DESCRIPTION: Tag = Tag::new(0x0018, 0xA003);
pub const STUDY_INSTANCE_UID: Tag = Tag::new(0x0020, 0x000D);
pub const SERIES_INSTANCE_UID: Tag = Tag::new(0x0020, 0x000E);
pub const STUDY_ID: Tag = Tag::new(0x0020, 0x0010);
pub const SERIES_NUMBER: Tag = Tag::new(0x0020, 0x0011);
pub const INSTANCE_NUMBER: Tag = Tag::new(0x0020, 0x0013);
pub const IMAGE_POSITION_PATIENT: Tag = Tag::new(0x0020, 0x0032);
pub const IMAGE_ORIENTATION_PATIENT: Tag = Tag::new(0x0020, 0x0037);
pub const PATIENT_ORIENTATION: Tag = Tag::new(0x0020, 0x0020);
pub const FRAME_OF_REFERENCE_UID: Tag = Tag::new(0x0020, 0x0052);
pub const SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE: Tag = Tag::new(0x0020, 0x0242);
pub const POSITION_REFERENCE_INDICATOR: Tag = Tag::new(0x0020, 0x1040);
pub const SLICE_LOCATION: Tag = Tag::new(0x0020, 0x1041);
pub const IMAGE_COMMENTS: Tag = Tag::new(0x0020, 0x4000);
pub const STACK_ID: Tag = Tag::new(0x0020, 0x9056);
pub const IN_STACK_POSITION_NUMBER: Tag = Tag::new(0x0020, 0x9057);
pub const FRAME_ANATOMY_SEQUENCE: Tag = Tag::new(0x0020, 0x9071);
pub const FRAME_LATERALITY: Tag = Tag::new(0x0020, 0x9072);
pub const FRAME_CONTENT_SEQUENCE: Tag = Tag::new(0x0020, 0x9111);
pub const PLANE_POSITION_SEQUENCE: Tag = Tag::new(0x0020, 0x9113);
pub const PLANE_ORIENTATION_SEQUENCE: Tag = Tag::new(0x0020, 0x9116);
pub const TEMPORAL_POSITION_INDEX: Tag = Tag::new(0x0020, 0x9128);
pub const FRAME_ACQUISITION_NUMBER: Tag = Tag::new(0x0020, 0x9156);
pub const DIMENSION_INDEX_VALUES: Tag = Tag::new(0x0020, 0x9157);
pub const FRAME_COMMENTS: Tag = Tag::new(0x0020, 0x9158);
pub const CONCATENATION_UID: Tag = Tag::new(0x0020, 0x9161);
pub const IN_CONCATENATION_NUMBER: Tag = Tag::new(0x0020, 0x9162);
pub const IN_CONCATENATION_TOTAL_NUMBER: Tag = Tag::new(0x0020, 0x9163);
pub const DIMENSION_ORGANIZATION_UID: Tag = Tag::new(0x0020, 0x9164);
pub const DIMENSION_INDEX_POINTER: Tag = Tag::new(0x0020, 0x9165);
pub const FUNCTIONAL_GROUP_POINTER: Tag = Tag::new(0x0020, 0x9167);
pub const TOTAL_NUMBER_OF_FRAMES_IN_CONCATENATION: Tag = Tag::new(0x0020, 0x9168);
pub const DIMENSION_INDEX_PRIVATE_CREATOR: Tag = Tag::new(0x0020, 0x9213);
pub const DIMENSION_ORGANIZATION_SEQUENCE: Tag = Tag::new(0x0020, 0x9221);
pub const DIMENSION_INDEX_SEQUENCE: Tag = Tag::new(0x0020, 0x9222);

pub const CONCATENATION_FRAME_OFFSET_NUMBER: Tag = Tag::new(0x0020, 0x9228);
pub const FUNCTIONAL_GROUP_PRIVATE_CREATOR: Tag = Tag::new(0x0020, 0x9238);
pub const IMAGE_POSITION_VOLUME: Tag = Tag::new(0x0020, 0x9301);
pub const IMAGE_ORIENTATION_VOLUME: Tag = Tag::new(0x0020, 0x9302);
pub const TEMPORAL_POSITION_TIME_OFFSET: Tag = Tag::new(0x0020, 0x930D);
pub const PLANE_POSITION_VOLUME_SEQUENCE: Tag = Tag::new(0x0020, 0x930E);
pub const PLANE_ORIENTATION_VOLUME_SEQUENCE: Tag = Tag::new(0x0020, 0x930F);
pub const TEMPORAL_POSITION_SEQUENCE: Tag = Tag::new(0x0020, 0x9310);
pub const DIMENSION_ORGANIZATION_TYPE: Tag = Tag::new(0x0020, 0x9311);
pub const VOLUME_FRAME_OF_REFERENCE_UID: Tag = Tag::new(0x0020, 0x9312);
pub const TABLE_FRAME_OF_REFERENCE_UID: Tag = Tag::new(0x0020, 0x9313);
pub const DIMENSION_DESCRIPTION_LABEL: Tag = Tag::new(0x0020, 0x9421);
pub const FRAME_LABEL: Tag = Tag::new(0x0020, 0x9453);

pub const STEREO_PAIRS_PRESENT: Tag = Tag::new(0x0022, 0x0028);

pub const SAMPLES_PER_PIXEL: Tag = Tag::new(0x0028, 0x0002);
pub const PHOTOMETRIC_INTERPRETATION: Tag = Tag::new(0x0028, 0x0004);
pub const PLANAR_CONFIGURATION: Tag = Tag::new(0x0028, 0x0006);
pub const NUMBER_OF_FRAMES: Tag = Tag::new(0x0028, 0x0008);
pub const FRAME_INCREMENT_POINTER: Tag = Tag::new(0x0028, 0x0009);
pub const FRAME_DIMENSION_POINTER: Tag = Tag::new(0x0028, 0x000A);
pub const ROWS: Tag = Tag::new(0x0028, 0x0010);
pub const COLUMNS: Tag = Tag::new(0x0028, 0x0011);
pub const PIXEL_SPACING: Tag = Tag::new(0x0028, 0x0030);
pub const PIXEL_ASPECT_RATIO: Tag = Tag::new(0x0028, 0x0034);
pub const BITS_ALLOCATED: Tag = Tag::new(0x0028, 0x0100);
pub const BITS_STORED: Tag = Tag::new(0x0028, 0x0101);
pub const HIGH_BIT: Tag = Tag::new(0x0028, 0x0102);
pub const PIXEL_REPRESENTATION: Tag = Tag::new(0x0028, 0x0103);
pub const SMALLEST_IMAGE_PIXEL_VALUE: Tag = Tag::new(0x0028, 0x0106);
pub const LARGEST_IMAGE_PIXEL_VALUE: Tag = Tag::new(0x0028, 0x0107);
pub const PIXEL_PADDING_VALUE: Tag = Tag::new(0x0028, 0x0120);
pub const PIXEL_PADDING_RANGE_LIMIT: Tag = Tag::new(0x0028, 0x0121);
pub const FLOAT_PIXEL_PADDING_VALUE: Tag = Tag::new(0x0028, 0x0122);
pub const DOUBLE_FLOAT_PIXEL_PADDING_VALUE: Tag = Tag::new(0x0028, 0x0123);
pub const FLOAT_PIXEL_PADDING_RANGE_LIMIT: Tag = Tag::new(0x0028, 0x0124);
pub const DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT: Tag = Tag::new(0x0028, 0x0125);
pub const PIXEL_SPACING_CALIBRATION_TYPE: Tag = Tag::new(0x0028, 0x0A02);
pub const PIXEL_SPACING_CALIBRATION_DESCRIPTION: Tag = Tag::new(0x0028, 0x0A04);
pub const WINDOW_CENTER: Tag = Tag::new(0x0028, 0x1050);
pub const WINDOW_WIDTH: Tag = Tag::new(0x0028, 0x1051);
pub const RESCALE_INTERCEPT: Tag = Tag::new(0x0028, 0x1052);
pub const RESCALE_SLOPE: Tag = Tag::new(0x0028, 0x1053);
pub const RESCALE_TYPE: Tag = Tag::new(0x0028, 0x1054);
pub const WINDOW_CENTER_WIDTH_EXPLANATION: Tag = Tag::new(0x0028, 0x1055);
pub const VOI_LUT_FUNCTION: Tag = Tag::new(0x0028, 0x1056);
pub const RED_PALETTE_COLOR_LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x1101);
pub const GREEN_PALETTE_COLOR_LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x1102);
pub const BLUE_PALETTE_COLOR_LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x1103);
pub const ALPHA_PALETTE_COLOR_LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x1104);
pub const PALETTE_COLOR_LUT_UID: Tag = Tag::new(0x0028, 0x1199);
pub const RED_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1201);
pub const GREEN_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1202);
pub const BLUE_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1203);
pub const ALPHA_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1204);
pub const SEGMENTED_RED_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1221);
pub const SEGMENTED_GREEN_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1222);
pub const SEGMENTED_BLUE_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1223);
pub const SEGMENTED_ALPHA_PALETTE_COLOR_LUT_DATA: Tag = Tag::new(0x0028, 0x1224);
pub const DATA_FRAME_ASSIGNMENT_SEQUENCE: Tag = Tag::new(0x0028, 0x1401);
pub const DATA_PATH_ASSIGNMENT: Tag = Tag::new(0x0028, 0x1402);
pub const BITS_MAPPED_TO_COLOR_LUT: Tag = Tag::new(0x0028, 0x1403);
pub const BLENDING_LUT_1_SEQUENCE: Tag = Tag::new(0x0028, 0x1404);
pub const BLENDING_LUT_1_TRANSFER_FUNCTION: Tag = Tag::new(0x0028, 0x1405);
pub const BLENDING_WEIGHT_CONSTANT: Tag = Tag::new(0x0028, 0x1406);
pub const BLENDING_LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x1407);
pub const BLENDING_LUT_DATA: Tag = Tag::new(0x0028, 0x1408);
pub const ENHANCED_PALETTE_COLOR_LUT_SEQUENCE: Tag = Tag::new(0x0028, 0x140B);
pub const BLENDING_LUT_2_SEQUENCE: Tag = Tag::new(0x0028, 0x140C);
pub const BLENDING_LUT_2_TRANSFER_FUNCTION: Tag = Tag::new(0x0028, 0x140D);
pub const DATA_PATH_ID: Tag = Tag::new(0x0028, 0x140E);
pub const RGB_LUT_TRANSFER_FUNCTION: Tag = Tag::new(0x0028, 0x140F);
pub const ALPHA_LUT_TRANSFER_FUNCTION: Tag = Tag::new(0x0028, 0x1410);
pub const ICC_PROFILE: Tag = Tag::new(0x0028, 0x2000);
pub const COLOR_SPACE: Tag = Tag::new(0x0028, 0x2002);
pub const SPATIAL_LOCATIONS_PRESERVED: Tag = Tag::new(0x0028, 0x135A);
pub const LOSSY_IMAGE_COMPRESSION: Tag = Tag::new(0x0028, 0x2110);
pub const LOSSY_IMAGE_COMPRESSION_RATIO: Tag = Tag::new(0x0028, 0x2112);
pub const LOSSY_IMAGE_COMPRESSION_METHOD: Tag = Tag::new(0x0028, 0x2114);
pub const MODALITY_LUT_SEQUENCE: Tag = Tag::new(0x0028, 0x3000);
pub const LUT_DESCRIPTOR: Tag = Tag::new(0x0028, 0x3002);
pub const LUT_EXPLANATION: Tag = Tag::new(0x0028, 0x3003);
pub const MODALITY_LUT_TYPE: Tag = Tag::new(0x0028, 0x3004);
pub const LUT_DATA: Tag = Tag::new(0x0028, 0x3006);
pub const VOI_LUT_SEQUENCE: Tag = Tag::new(0x0028, 0x3010);
pub const REPRESENTATIVE_FRAME_NUMBER: Tag = Tag::new(0x0028, 0x6010);
pub const FRAME_NUMBERS_OF_INTEREST: Tag = Tag::new(0x0028, 0x6020);
pub const FRAME_OF_INTEREST_DESCRIPTION: Tag = Tag::new(0x0028, 0x6022);
pub const FRAME_OF_INTEREST_TYPE: Tag = Tag::new(0x0028, 0x6023);
pub const PIXEL_DATA_PROVIDER_URL: Tag = Tag::new(0x0028, 0x7FE0);
pub const PIXEL_MEASURES_SEQUENCE: Tag = Tag::new(0x0028, 0x9110);
pub const FRAME_VOI_LUT_SEQUENCE: Tag = Tag::new(0x0028, 0x9132);
pub const PIXEL_VALUE_TRANSFORMATION_SEQUENCE: Tag = Tag::new(0x0028, 0x9145);

pub const REQUEST_ATTRIBUTES_SEQUENCE: Tag = Tag::new(0x0040, 0x0275);
pub const ACQUISITION_CONTEXT_SEQUENCE: Tag = Tag::new(0x0040, 0x0555);
pub const MEASUREMENT_UNITS_CODE_SEQUENCE: Tag = Tag::new(0x0040, 0x08EA);
pub const PERSON_IDENTIFICATION_CODE_SEQUENCE: Tag = Tag::new(0x0040, 0x1101);
pub const REAL_WORLD_VALUE_MAPPING_SEQUENCE: Tag = Tag::new(0x0040, 0x9096);
pub const LUT_LABEL: Tag = Tag::new(0x0040, 0x9210);
pub const REAL_WORLD_VALUE_LAST_VALUE_MAPPED: Tag = Tag::new(0x0040, 0x9211);
pub const REAL_WORLD_VALUE_LUT_DATA: Tag = Tag::new(0x0040, 0x9212);
pub const DOUBLE_FLOAT_REAL_WORLD_VALUE_LAST_VALUE_MAPPED: Tag = Tag::new(0x0040, 0x9213);
pub const DOUBLE_FLOAT_REAL_WORLD_VALUE_FIRST_VALUE_MAPPED: Tag = Tag::new(0x0040, 0x9214);
pub const REAL_WORLD_VALUE_FIRST_VALUE_MAPPED: Tag = Tag::new(0x0040, 0x9216);
pub const QUANTITY_DEFINITION_SEQUENCE: Tag = Tag::new(0x0040, 0x9220);
pub const REAL_WORLD_VALUE_INTERCEPT: Tag = Tag::new(0x0040, 0x9224);
pub const REAL_WORLD_VALUE_SLOPE: Tag = Tag::new(0x0040, 0x9225);
pub const PURPOSE_OF_REFERENCE_CODE_SEQUENCE: Tag = Tag::new(0x0040, 0xA170);
pub const PREDECESSOR_DOCUMENTS_SEQUENCE: Tag = Tag::new(0x0040, 0xA360);
pub const CONTENT_SEQUENCE: Tag = Tag::new(0x0040, 0xA730);
pub const RETRIEVE_URI: Tag = Tag::new(0x0040, 0xE010);

// Slide coordinates and tiled images (PS3.3 C.8.12).
pub const X_OFFSET_IN_SLIDE_COORDINATE_SYSTEM: Tag = Tag::new(0x0040, 0x072A);
pub const Y_OFFSET_IN_SLIDE_COORDINATE_SYSTEM: Tag = Tag::new(0x0040, 0x073A);
pub const Z_OFFSET_IN_SLIDE_COORDINATE_SYSTEM: Tag = Tag::new(0x0040, 0x074A);
pub const TOTAL_PIXEL_MATRIX_COLUMNS: Tag = Tag::new(0x0048, 0x0006);
pub const TOTAL_PIXEL_MATRIX_ROWS: Tag = Tag::new(0x0048, 0x0007);
pub const TOTAL_PIXEL_MATRIX_ORIGIN_SEQUENCE: Tag = Tag::new(0x0048, 0x0008);
pub const IMAGE_ORIENTATION_SLIDE: Tag = Tag::new(0x0048, 0x0102);
pub const OPTICAL_PATH_SEQUENCE: Tag = Tag::new(0x0048, 0x0105);
pub const OPTICAL_PATH_IDENTIFIER: Tag = Tag::new(0x0048, 0x0106);
pub const OPTICAL_PATH_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0048, 0x0207);
pub const PLANE_POSITION_SLIDE_SEQUENCE: Tag = Tag::new(0x0048, 0x021A);
pub const COLUMN_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX: Tag = Tag::new(0x0048, 0x021E);
pub const ROW_POSITION_IN_TOTAL_IMAGE_PIXEL_MATRIX: Tag = Tag::new(0x0048, 0x021F);
pub const NUMBER_OF_OPTICAL_PATHS: Tag = Tag::new(0x0048, 0x0302);
pub const TOTAL_PIXEL_MATRIX_FOCAL_PLANES: Tag = Tag::new(0x0048, 0x0303);
pub const SEGMENTATION_TYPE: Tag = Tag::new(0x0062, 0x0001);

pub const SEGMENT_SEQUENCE: Tag = Tag::new(0x0062, 0x0002);
pub const SEGMENTED_PROPERTY_CATEGORY_CODE_SEQUENCE: Tag = Tag::new(0x0062, 0x0003);
pub const SEGMENT_NUMBER: Tag = Tag::new(0x0062, 0x0004);
pub const SEGMENT_IDENTIFICATION_SEQUENCE: Tag = Tag::new(0x0062, 0x000A);
pub const REFERENCED_SEGMENT_NUMBER: Tag = Tag::new(0x0062, 0x000B);

pub const SEGMENTED_PROPERTY_TYPE_CODE_SEQUENCE: Tag = Tag::new(0x0062, 0x000F);
pub const PRESENTATION_STATE_CLASSIFICATION_COMPONENT_SEQUENCE: Tag = Tag::new(0x0070, 0x1801);
pub const COMPONENT_TYPE: Tag = Tag::new(0x0070, 0x1802);
pub const COMPONENT_INPUT_SEQUENCE: Tag = Tag::new(0x0070, 0x1803);
pub const ICON_IMAGE_SEQUENCE: Tag = Tag::new(0x0088, 0x0200);
pub const PRESENTATION_LUT_SEQUENCE: Tag = Tag::new(0x2050, 0x0010);
pub const PRESENTATION_LUT_SHAPE: Tag = Tag::new(0x2050, 0x0020);
pub const STRUCTURE_SET_LABEL: Tag = Tag::new(0x3006, 0x0002);
pub const STRUCTURE_SET_NAME: Tag = Tag::new(0x3006, 0x0004);
pub const STRUCTURE_SET_DATE: Tag = Tag::new(0x3006, 0x0008);
pub const STRUCTURE_SET_TIME: Tag = Tag::new(0x3006, 0x0009);
pub const REFERENCED_FRAME_OF_REFERENCE_SEQUENCE: Tag = Tag::new(0x3006, 0x0010);
pub const RT_REFERENCED_STUDY_SEQUENCE: Tag = Tag::new(0x3006, 0x0012);
pub const RT_REFERENCED_SERIES_SEQUENCE: Tag = Tag::new(0x3006, 0x0014);
pub const STRUCTURE_SET_ROI_SEQUENCE: Tag = Tag::new(0x3006, 0x0020);
pub const ROI_NUMBER: Tag = Tag::new(0x3006, 0x0022);
pub const REFERENCED_FRAME_OF_REFERENCE_UID: Tag = Tag::new(0x3006, 0x0024);
pub const ROI_NAME: Tag = Tag::new(0x3006, 0x0026);
pub const ROI_DESCRIPTION: Tag = Tag::new(0x3006, 0x0028);
pub const ROI_DISPLAY_COLOR: Tag = Tag::new(0x3006, 0x002A);
pub const ROI_VOLUME: Tag = Tag::new(0x3006, 0x002C);
pub const ROI_GENERATION_ALGORITHM: Tag = Tag::new(0x3006, 0x0036);
pub const ROI_CONTOUR_SEQUENCE: Tag = Tag::new(0x3006, 0x0039);
pub const CONTOUR_SEQUENCE: Tag = Tag::new(0x3006, 0x0040);
pub const CONTOUR_GEOMETRIC_TYPE: Tag = Tag::new(0x3006, 0x0042);
pub const NUMBER_OF_CONTOUR_POINTS: Tag = Tag::new(0x3006, 0x0046);
pub const CONTOUR_NUMBER: Tag = Tag::new(0x3006, 0x0048);
pub const CONTOUR_DATA: Tag = Tag::new(0x3006, 0x0050);
pub const RT_ROI_OBSERVATIONS_SEQUENCE: Tag = Tag::new(0x3006, 0x0080);
pub const OBSERVATION_NUMBER: Tag = Tag::new(0x3006, 0x0082);
pub const REFERENCED_ROI_NUMBER: Tag = Tag::new(0x3006, 0x0084);
pub const ROI_OBSERVATION_LABEL: Tag = Tag::new(0x3006, 0x0085);
pub const ROI_OBSERVATION_DESCRIPTION: Tag = Tag::new(0x3006, 0x0088);
pub const RT_ROI_INTERPRETED_TYPE: Tag = Tag::new(0x3006, 0x00A4);
pub const ROI_INTERPRETER: Tag = Tag::new(0x3006, 0x00A6);
pub const ROI_PHYSICAL_PROPERTIES_SEQUENCE: Tag = Tag::new(0x3006, 0x00B0);
pub const ROI_PHYSICAL_PROPERTY: Tag = Tag::new(0x3006, 0x00B2);
pub const ROI_PHYSICAL_PROPERTY_VALUE: Tag = Tag::new(0x3006, 0x00B4);

pub const REFERENCED_RT_PLAN_SEQUENCE: Tag = Tag::new(0x300C, 0x0002);
pub const REFERENCED_BEAM_SEQUENCE: Tag = Tag::new(0x300C, 0x0004);
pub const REFERENCED_FRACTION_GROUP_SEQUENCE: Tag = Tag::new(0x300C, 0x0020);
pub const LOW_ENERGY_DETECTORS: Tag = Tag::new(0x4010, 0x0001);
pub const HIGH_ENERGY_DETECTORS: Tag = Tag::new(0x4010, 0x0002);
pub const DETECTOR_GEOMETRY_SEQUENCE: Tag = Tag::new(0x4010, 0x0004);
pub const THREAT_ROI_VOXEL_SEQUENCE: Tag = Tag::new(0x4010, 0x1001);
pub const THREAT_ROI_BASE: Tag = Tag::new(0x4010, 0x1004);
pub const THREAT_ROI_EXTENTS: Tag = Tag::new(0x4010, 0x1005);
pub const THREAT_ROI_BITMAP: Tag = Tag::new(0x4010, 0x1006);
pub const ROUTE_SEGMENT_ID: Tag = Tag::new(0x4010, 0x1007);
pub const GANTRY_TYPE: Tag = Tag::new(0x4010, 0x1008);
pub const OOI_OWNER_TYPE: Tag = Tag::new(0x4010, 0x1009);
pub const ROUTE_SEGMENT_SEQUENCE: Tag = Tag::new(0x4010, 0x100A);
pub const POTENTIAL_THREAT_OBJECT_ID: Tag = Tag::new(0x4010, 0x1010);
pub const THREAT_SEQUENCE: Tag = Tag::new(0x4010, 0x1011);
pub const THREAT_CATEGORY: Tag = Tag::new(0x4010, 0x1012);
pub const THREAT_CATEGORY_DESCRIPTION: Tag = Tag::new(0x4010, 0x1013);
pub const ATD_ABILITY_ASSESSMENT: Tag = Tag::new(0x4010, 0x1014);
pub const ATD_ASSESSMENT_FLAG: Tag = Tag::new(0x4010, 0x1015);
pub const ATD_ASSESSMENT_PROBABILITY: Tag = Tag::new(0x4010, 0x1016);
pub const MASS: Tag = Tag::new(0x4010, 0x1017);
pub const DENSITY: Tag = Tag::new(0x4010, 0x1018);
pub const Z_EFFECTIVE: Tag = Tag::new(0x4010, 0x1019);
pub const BOARDING_PASS_ID: Tag = Tag::new(0x4010, 0x101A);
pub const CENTER_OF_MASS: Tag = Tag::new(0x4010, 0x101B);
pub const CENTER_OF_PTO: Tag = Tag::new(0x4010, 0x101C);
pub const BOUNDING_POLYGON: Tag = Tag::new(0x4010, 0x101D);
pub const ROUTE_SEGMENT_START_LOCATION_ID: Tag = Tag::new(0x4010, 0x101E);
pub const ROUTE_SEGMENT_END_LOCATION_ID: Tag = Tag::new(0x4010, 0x101F);
pub const ROUTE_SEGMENT_LOCATION_ID_TYPE: Tag = Tag::new(0x4010, 0x1020);
pub const ABORT_REASON: Tag = Tag::new(0x4010, 0x1021);
pub const VOLUME_OF_PTO: Tag = Tag::new(0x4010, 0x1023);
pub const ABORT_FLAG: Tag = Tag::new(0x4010, 0x1024);
pub const ROUTE_SEGMENT_START_TIME: Tag = Tag::new(0x4010, 0x1025);
pub const ROUTE_SEGMENT_END_TIME: Tag = Tag::new(0x4010, 0x1026);
pub const TDR_TYPE: Tag = Tag::new(0x4010, 0x1027);
pub const INTERNATIONAL_ROUTE_SEGMENT: Tag = Tag::new(0x4010, 0x1028);
pub const THREAT_DETECTION_ALGORITHM_AND_VERSION: Tag = Tag::new(0x4010, 0x1029);
pub const ASSIGNED_LOCATION: Tag = Tag::new(0x4010, 0x102A);
pub const ALARM_DECISION_TIME: Tag = Tag::new(0x4010, 0x102B);
pub const ALARM_DECISION: Tag = Tag::new(0x4010, 0x1031);
pub const NUMBER_OF_TOTAL_OBJECTS: Tag = Tag::new(0x4010, 0x1033);
pub const NUMBER_OF_ALARM_OBJECTS: Tag = Tag::new(0x4010, 0x1034);
pub const PTO_REPRESENTATION_SEQUENCE: Tag = Tag::new(0x4010, 0x1037);
pub const ATD_ASSESSMENT_SEQUENCE: Tag = Tag::new(0x4010, 0x1038);
pub const TIP_TYPE: Tag = Tag::new(0x4010, 0x1039);
pub const DICOS_VERSION: Tag = Tag::new(0x4010, 0x103A);
pub const OOI_OWNER_CREATION_TIME: Tag = Tag::new(0x4010, 0x1041);
pub const OOI_TYPE: Tag = Tag::new(0x4010, 0x1042);
pub const OOI_SIZE: Tag = Tag::new(0x4010, 0x1043);
pub const ACQUISITION_STATUS: Tag = Tag::new(0x4010, 0x1044);
pub const BASIS_MATERIALS_CODE_SEQUENCE: Tag = Tag::new(0x4010, 0x1045);
pub const PHANTOM_TYPE: Tag = Tag::new(0x4010, 0x1046);
pub const OOI_OWNER_SEQUENCE: Tag = Tag::new(0x4010, 0x1047);
pub const SCAN_TYPE: Tag = Tag::new(0x4010, 0x1048);
pub const ITINERARY_ID: Tag = Tag::new(0x4010, 0x1051);
pub const ITINERARY_ID_TYPE: Tag = Tag::new(0x4010, 0x1052);
pub const ITINERARY_ID_ASSIGNING_AUTHORITY: Tag = Tag::new(0x4010, 0x1053);
pub const ROUTE_ID: Tag = Tag::new(0x4010, 0x1054);
pub const ROUTE_ID_ASSIGNING_AUTHORITY: Tag = Tag::new(0x4010, 0x1055);
pub const INBOUND_ARRIVAL_TYPE: Tag = Tag::new(0x4010, 0x1056);
pub const CARRIER_ID: Tag = Tag::new(0x4010, 0x1058);
pub const CARRIER_ID_ASSIGNING_AUTHORITY: Tag = Tag::new(0x4010, 0x1059);
pub const SOURCE_ORIENTATION: Tag = Tag::new(0x4010, 0x1060);
pub const SOURCE_POSITION: Tag = Tag::new(0x4010, 0x1061);
pub const BELT_HEIGHT: Tag = Tag::new(0x4010, 0x1062);
pub const ALGORITHM_ROUTING_CODE_SEQUENCE: Tag = Tag::new(0x4010, 0x1064);
pub const TRANSPORT_CLASSIFICATION: Tag = Tag::new(0x4010, 0x1067);
pub const OOI_TYPE_DESCRIPTOR: Tag = Tag::new(0x4010, 0x1068);
pub const TOTAL_PROCESSING_TIME: Tag = Tag::new(0x4010, 0x1069);
pub const DETECTOR_CALIBRATION_DATA: Tag = Tag::new(0x4010, 0x106C);
pub const ADDITIONAL_SCREENING_PERFORMED: Tag = Tag::new(0x4010, 0x106D);
pub const ADDITIONAL_INSPECTION_SELECTION_CRITERIA: Tag = Tag::new(0x4010, 0x106E);
pub const ADDITIONAL_INSPECTION_METHOD_SEQUENCE: Tag = Tag::new(0x4010, 0x106F);
pub const AIT_DEVICE_TYPE: Tag = Tag::new(0x4010, 0x1070);
pub const QR_MEASUREMENTS_SEQUENCE: Tag = Tag::new(0x4010, 0x1071);
pub const TARGET_MATERIAL_SEQUENCE: Tag = Tag::new(0x4010, 0x1072);
pub const SNR_THRESHOLD: Tag = Tag::new(0x4010, 0x1073);
pub const IMAGE_SCALE_REPRESENTATION: Tag = Tag::new(0x4010, 0x1075);
pub const REFERENCED_PTO_SEQUENCE: Tag = Tag::new(0x4010, 0x1076);
pub const REFERENCED_TDR_INSTANCE_SEQUENCE: Tag = Tag::new(0x4010, 0x1077);
pub const PTO_LOCATION_DESCRIPTION: Tag = Tag::new(0x4010, 0x1078);
pub const ANOMALY_LOCATOR_INDICATOR_SEQUENCE: Tag = Tag::new(0x4010, 0x1079);
pub const ANOMALY_LOCATOR_INDICATOR: Tag = Tag::new(0x4010, 0x107A);
pub const PTO_REGION_SEQUENCE: Tag = Tag::new(0x4010, 0x107B);
pub const INSPECTION_SELECTION_CRITERIA: Tag = Tag::new(0x4010, 0x107C);
pub const SECONDARY_INSPECTION_METHOD_SEQUENCE: Tag = Tag::new(0x4010, 0x107D);
pub const PRCS_TO_RCS_ORIENTATION: Tag = Tag::new(0x4010, 0x107E);

pub const SHARED_FUNCTIONAL_GROUPS_SEQUENCE: Tag = Tag::new(0x5200, 0x9229);
pub const PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE: Tag = Tag::new(0x5200, 0x9230);

pub const OVERLAY_ROWS: Tag = Tag::new(0x6000, 0x0010);
pub const OVERLAY_COLUMNS: Tag = Tag::new(0x6000, 0x0011);
pub const NUMBER_OF_FRAMES_IN_OVERLAY: Tag = Tag::new(0x6000, 0x0015);
pub const OVERLAY_DESCRIPTION: Tag = Tag::new(0x6000, 0x0022);
pub const OVERLAY_TYPE: Tag = Tag::new(0x6000, 0x0040);
pub const OVERLAY_SUBTYPE: Tag = Tag::new(0x6000, 0x0045);
pub const OVERLAY_ORIGIN: Tag = Tag::new(0x6000, 0x0050);
pub const IMAGE_FRAME_ORIGIN: Tag = Tag::new(0x6000, 0x0051);
pub const OVERLAY_BITS_ALLOCATED: Tag = Tag::new(0x6000, 0x0100);
pub const OVERLAY_BIT_POSITION: Tag = Tag::new(0x6000, 0x0102);
pub const OVERLAY_ACTIVATION_LAYER: Tag = Tag::new(0x6000, 0x1001);
pub const ROI_AREA: Tag = Tag::new(0x6000, 0x1301);
pub const ROI_MEAN: Tag = Tag::new(0x6000, 0x1302);
pub const ROI_STANDARD_DEVIATION: Tag = Tag::new(0x6000, 0x1303);
pub const OVERLAY_LABEL: Tag = Tag::new(0x6000, 0x1500);
pub const OVERLAY_DATA: Tag = Tag::new(0x6000, 0x3000);

pub const EXTENDED_OFFSET_TABLE: Tag = Tag::new(0x7FE0, 0x0001);
pub const EXTENDED_OFFSET_TABLE_LENGTHS: Tag = Tag::new(0x7FE0, 0x0002);
pub const ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH: Tag = Tag::new(0x7FE0, 0x0003);
pub const FLOAT_PIXEL_DATA: Tag = Tag::new(0x7FE0, 0x0008);
pub const DOUBLE_FLOAT_PIXEL_DATA: Tag = Tag::new(0x7FE0, 0x0009);
pub const PIXEL_DATA: Tag = Tag::new(0x7FE0, 0x0010);

pub const ITEM: Tag = Tag::new(0xFFFE, 0xE000);
pub const ITEM_DELIMITATION_ITEM: Tag = Tag::new(0xFFFE, 0xE00D);
pub const SEQUENCE_DELIMITATION_ITEM: Tag = Tag::new(0xFFFE, 0xE0DD);

/// Historical spelling. The registered keyword is ExposureInuAs.
#[deprecated(note = "Use EXPOSURE_IN_UAS for this address or CT_EXPOSURE_IN_MAS for (0018,9332)")]
pub const EXPOSURE_IN_MAS: Tag = EXPOSURE_IN_UAS;
pub const FOCAL_SPOTS: Tag = FOCAL_SPOT_SIZE;
/// Historical spelling. The registered keyword is XRayTubeCurrentInuA.
#[deprecated(
    note = "Use XRAY_TUBE_CURRENT_IN_UA for this address or CT_XRAY_TUBE_CURRENT_IN_MA for (0018,9330)"
)]
pub const XRAY_TUBE_CURRENT_IN_MA: Tag = XRAY_TUBE_CURRENT_IN_UA;
/// Historical group 6100 field. No VR is inferred from PS3.6.
pub const SERIES_ENERGY: Tag = Tag::new(0x6100, 0x0030);
/// Historical group 6100 field. No VR is inferred from PS3.6.
pub const SERIES_ENERGY_DESCRIPTION: Tag = Tag::new(0x6100, 0x0031);

/// Historical identifiers used by earlier versions of this crate. These
/// addresses can overlap registered fields with unrelated meanings. Only
/// use them for files known to use the old application-specific layout.
pub mod legacy {
    use super::Tag;
    pub const OOI_TYPE: Tag = Tag::new(0x4010, 0x1012);
    pub const OOI_SIZE: Tag = Tag::new(0x4010, 0x1024);
    pub const PTO_REPRESENTATION_SEQUENCE: Tag = Tag::new(0x4010, 0x1011);
    pub const POTENTIAL_THREAT_OBJECT_ID: Tag = Tag::new(0x4010, 0x1006);
    pub const THREAT_CATEGORY_DESCRIPTION: Tag = Tag::new(0x4010, 0x1028);
    pub const ATD_ASSESSMENT_PROBABILITY: Tag = Tag::new(0x4010, 0x1017);
    pub const ATD_ASSESSMENT_SEQUENCE: Tag = Tag::new(0x4010, 0x1015);
    pub const ALARM_DECISION: Tag = Tag::new(0x4010, 0x100A);
    pub const NUMBER_OF_ALARM_OBJECTS: Tag = Tag::new(0x4010, 0x1014);
    pub const OOI_OWNER_TYPE: Tag = Tag::new(0x4010, 0x1018);
    pub const ROUTE_SEGMENT_SEQUENCE: Tag = Tag::new(0x4010, 0x1007);
    pub const THREAT_ROI_TYPE: Tag = Tag::new(0x4010, 0x1009);
    pub const PTO_SEQUENCE: Tag = Tag::new(0x4010, 0x1010);
    pub const BOUNDING_BOX_TOP_LEFT: Tag = Tag::new(0x4010, 0x1023);
    pub const BOUNDING_BOX_BOTTOM_RIGHT: Tag = Tag::new(0x4010, 0x1024);
    pub const ATD_ABILITY: Tag = Tag::new(0x4010, 0x1001);
    pub const THREAT_CONFIDENCE_SCORE: Tag = Tag::new(0x4010, 0x1016);
    pub const ITD_TYPE: Tag = Tag::new(0x4010, 0x1041);
    pub const ITD_SEQUENCE: Tag = Tag::new(0x4010, 0x1042);
    pub const THREAT_ROI_SEQUENCE: Tag = Tag::new(0x4010, 0x1020);
    pub const ASSESSMENT_REQUEST_SEQUENCE: Tag = Tag::new(0x4010, 0x1027);
    pub const OPERATOR_ASSESSMENT_SEQUENCE: Tag = Tag::new(0x4010, 0x1029);
    pub const SCANNING_CONFIGURATION: Tag = Tag::new(0x4010, 0x100B);
    pub const EXPOSURE_SEQUENCE: Tag = Tag::new(0x4010, 0x100C);
    pub const PROCESSED_BIN_NUMBER_SEQUENCE: Tag = Tag::new(0x4010, 0x100D);
    pub const TOTAL_PROCESSED_BIN_NUMBER: Tag = Tag::new(0x4010, 0x100E);
    pub const TRANSPORT_CLASSIFICATION_SEQUENCE: Tag = Tag::new(0x4010, 0x1026);
    pub const OOI_OWNER_ID: Tag = Tag::new(0x4010, 0x1030);
    pub const OOI_OWNER_NAME: Tag = Tag::new(0x4010, 0x1031);
    pub const OOI_OWNER_ID_TYPE: Tag = Tag::new(0x4010, 0x1032);
    pub const OOI_OWNER_CATEGORY: Tag = Tag::new(0x4010, 0x1033);
    pub const OOI_ID: Tag = Tag::new(0x4010, 0x1034);
    pub const OOI_TYPE_ATTR: Tag = Tag::new(0x4010, 0x1035);
    pub const OOI_SIZE_ATTR: Tag = Tag::new(0x4010, 0x1036);
    pub const OOI_LABEL: Tag = Tag::new(0x4010, 0x1037);
    pub const FLIGHT_NUMBER: Tag = Tag::new(0x4010, 0x1040);
    pub const DEPARTURE_AIRPORT: Tag = Tag::new(0x4010, 0x1043);
    pub const ARRIVAL_AIRPORT: Tag = Tag::new(0x4010, 0x1044);
    pub const CARRIER_NAME: Tag = Tag::new(0x4010, 0x1045);
    pub const CARRIER_CODE: Tag = Tag::new(0x4010, 0x1046);
    pub const LOW_ENERGY_DETECTOR: Tag = Tag::new(0x4010, 0x0001);
    pub const HIGH_ENERGY_DETECTOR: Tag = Tag::new(0x4010, 0x0002);
    pub const DETECTOR_BIN_NUMBER: Tag = Tag::new(0x4010, 0x0003);
    pub const LOWER_ENERGY: Tag = Tag::new(0x4010, 0x0005);
    pub const ENERGY_RESOLUTION: Tag = Tag::new(0x4010, 0x0006);
    pub const HIGHER_ENERGY: Tag = Tag::new(0x4010, 0x0007);
}
#[doc(hidden)]
pub use legacy::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_keys_are_ordered_and_reachable() {
        assert_eq!(registry::EXACT.len(), 5219);
        assert_eq!(registry::REPEATING.len(), 88);
        assert!(registry::EXACT.windows(2).all(|w| w[0].0 < w[1].0));
        for &(address, keyword, vr, vm) in registry::EXACT {
            let key = Tag::new((address >> 16) as u16, address as u16);
            assert_eq!(key.name(), keyword);
            for signed in [false, true] {
                assert_eq!(key.implicit_vr(signed), Some(vr.implicit(signed)));
                assert_eq!(key.value_multiplicity(vr.implicit(signed)), Some(vm));
            }
        }
        for &(mask, value, keyword, _, _) in registry::REPEATING {
            // Pick a nonzero wildcard digit to avoid fixed retired entries.
            let address = value | (0x0202_2222 & !mask);
            let key = Tag::new((address >> 16) as u16, address as u16);
            assert_eq!(key.name(), keyword, "{key}");
        }
    }

    #[test]
    fn tag_ordering() {
        assert!(Tag::new(0x0002, 0x0000) < Tag::new(0x0002, 0x0001));
        assert!(Tag::new(0x0002, 0xFFFF) < Tag::new(0x0008, 0x0000));
        assert!(Tag::new(0x0028, 0x0010) < Tag::new(0x7FE0, 0x0010));
    }

    #[test]
    fn tag_equality() {
        let a = Tag::new(0x0028, 0x0010);
        let b = ROWS;
        assert_eq!(a, b);
    }

    #[test]
    fn is_private() {
        assert!(!ROWS.is_private());
        assert!(!PIXEL_DATA.is_private());
        // Group 0x4011 would be private (odd)
        assert!(Tag::new(0x4011, 0x0001).is_private());
        // DICOS group 0x4010 is even, so NOT private
        assert!(!OOI_TYPE.is_private());
    }

    #[test]
    fn is_group_0002() {
        assert!(TRANSFER_SYNTAX_UID.is_group_0002());
        assert!(MEDIA_STORAGE_SOP_CLASS_UID.is_group_0002());
        assert!(!PATIENT_NAME.is_group_0002());
        assert!(!PIXEL_DATA.is_group_0002());
    }

    #[test]
    fn tag_name_lookup() {
        assert_eq!(PATIENT_NAME.name(), "PatientName");
        assert_eq!(ROWS.name(), "Rows");
        assert_eq!(COLUMNS.name(), "Columns");
        assert_eq!(PIXEL_DATA.name(), "PixelData");
        assert_eq!(TRANSFER_SYNTAX_UID.name(), "TransferSyntaxUID");
        assert_eq!(MODALITY.name(), "Modality");
        assert_eq!(NUMBER_OF_FRAMES.name(), "NumberOfFrames");
        assert_eq!(SOP_CLASS_UID.name(), "SOPClassUID");
    }

    #[test]
    fn unknown_tag_name_is_empty() {
        let unknown = Tag::new(0x9999, 0x9999);
        assert_eq!(unknown.name(), "");
    }

    #[test]
    fn tag_debug_format() {
        let s = format!("{:?}", PATIENT_NAME);
        assert!(s.contains("0010"));
        assert!(s.contains("PatientName"));
    }

    #[test]
    fn tag_display_format() {
        let s = format!("{}", ROWS);
        assert_eq!(s, "(0028,0010)");
    }

    #[test]
    fn sequence_delimiter_constants() {
        assert_eq!(ITEM.group, 0xFFFE);
        assert_eq!(ITEM.element, 0xE000);
        assert_eq!(ITEM_DELIMITATION_ITEM.element, 0xE00D);
        assert_eq!(SEQUENCE_DELIMITATION_ITEM.element, 0xE0DD);
    }

    #[test]
    fn dicos_tags_are_in_group_4010() {
        assert_eq!(OOI_TYPE.group, 0x4010);
        assert_eq!(ATD_ABILITY.group, 0x4010);
        assert_eq!(ALARM_DECISION.group, 0x4010);
        assert_eq!(FLIGHT_NUMBER.group, 0x4010);
    }

    #[test]
    fn tag_hash_consistency() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(ROWS);
        set.insert(COLUMNS);
        set.insert(ROWS); // duplicate
        assert_eq!(set.len(), 2);
    }
}
