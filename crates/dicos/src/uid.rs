//! Standard SOP Class UID constants.
//!
//! These are the registered DICOM/DICOS SOP Class UIDs used to identify the
//! information object a dataset conforms to (via `MediaStorageSOPClassUID`
//! (0002,0002) and `SOPClassUID` (0008,0016)). Transfer-syntax UIDs live in
//! [`crate::transfer`]; this module is for object/SOP-class identifiers.

use crate::{tag, transfer, Dataset, DicosError, Element, Tag, Value, Vr};

/// DICOS CT Image Storage SOP Class UID (NEMA IIC 1).
///
/// Identifies a dataset as a DICOS Computed Tomography image, as used in
/// security-screening CT scanners.
pub const DICOS_CT_IMAGE_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.501.1";

/// DICOS storage classes registered in DICOM PS3.6, Table A-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DicosStorage {
    Ct,
    DigitalXRayForPresentation,
    DigitalXRayForProcessing,
    ThreatDetectionReport,
    Ait2d,
    Ait3d,
    QuadrupoleResonance,
}

pub const DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION: &str =
    "1.2.840.10008.5.1.4.1.1.501.2.1";
pub const DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PROCESSING: &str =
    "1.2.840.10008.5.1.4.1.1.501.2.2";
pub const DICOS_THREAT_DETECTION_REPORT_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.501.3";
pub const DICOS_2D_AIT_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.501.4";
pub const DICOS_3D_AIT_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.501.5";
pub const DICOS_QUADRUPOLE_RESONANCE_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.501.6";

impl DicosStorage {
    pub const ALL: [Self; 7] = [
        Self::Ct,
        Self::DigitalXRayForPresentation,
        Self::DigitalXRayForProcessing,
        Self::ThreatDetectionReport,
        Self::Ait2d,
        Self::Ait3d,
        Self::QuadrupoleResonance,
    ];

    pub const fn uid(self) -> &'static str {
        match self {
            Self::Ct => DICOS_CT_IMAGE_STORAGE,
            Self::DigitalXRayForPresentation => DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION,
            Self::DigitalXRayForProcessing => DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PROCESSING,
            Self::ThreatDetectionReport => DICOS_THREAT_DETECTION_REPORT_STORAGE,
            Self::Ait2d => DICOS_2D_AIT_STORAGE,
            Self::Ait3d => DICOS_3D_AIT_STORAGE,
            Self::QuadrupoleResonance => DICOS_QUADRUPOLE_RESONANCE_STORAGE,
        }
    }
    pub fn from_uid(uid: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.uid() == uid)
    }
}

// PS3.5 §9.1. Validate the unpadded text, without interpreting the
// organization-specific suffix or imposing a machine integer width on it.
pub(crate) fn valid_uid(uid: &str) -> bool {
    uid.len() <= 64
        && uid.split('.').all(|part| {
            !part.is_empty()
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|b| b.is_ascii_digit())
        })
}

pub(crate) fn check_uid(key: Tag, uid: &str) -> Result<(), DicosError> {
    if !valid_uid(uid) {
        return Err(DicosError::Validation(format!("invalid UID at {key}")));
    }
    Ok(())
}

pub(crate) fn required_uid(ds: &Dataset, key: Tag) -> Result<&str, DicosError> {
    let Some(Element {
        vr: Vr::UI,
        value: Value::Str(uid),
        ..
    }) = ds.get(key)
    else {
        return Err(DicosError::Validation(format!(
            "expected one UI value at {key}"
        )));
    };
    check_uid(key, uid)?;
    Ok(uid)
}

fn distinct_uids(uids: [&str; 4]) -> Result<(), DicosError> {
    if uids.iter().enumerate().any(|(i, v)| uids[..i].contains(v)) {
        return Err(DicosError::Validation(
            "class, instance, implementation and transfer syntax UIDs must be distinct".into(),
        ));
    }
    Ok(())
}

impl Dataset {
    /// Set matching dataset and media storage identifiers for a DICOS instance.
    /// The caller supplies a unique instance UID and the writer's implementation
    /// class UID. Preserves an existing transfer syntax, defaulting to explicit
    /// VR little endian. Changing the implementation clears the old
    /// version name. Validation errors leave the dataset unchanged.
    pub fn set_dicos_identity(
        &mut self,
        class: DicosStorage,
        instance_uid: &str,
        implementation_uid: &str,
    ) -> Result<(), DicosError> {
        check_uid(tag::SOP_INSTANCE_UID, instance_uid)?;
        check_uid(tag::IMPLEMENTATION_CLASS_UID, implementation_uid)?;
        let syntax = if self.contains(tag::TRANSFER_SYNTAX_UID) {
            required_uid(self, tag::TRANSFER_SYNTAX_UID)?
        } else {
            transfer::EXPLICIT_VR_LITTLE_ENDIAN
        };
        distinct_uids([class.uid(), instance_uid, implementation_uid, syntax])?;
        if !self.contains(tag::TRANSFER_SYNTAX_UID) {
            self.put_string(
                tag::TRANSFER_SYNTAX_UID,
                Vr::UI,
                transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            );
        }
        self.insert(Element::new(
            tag::FILE_META_INFORMATION_VERSION,
            Vr::OB,
            Value::Bytes(vec![0, 1]),
        ));
        for key in [tag::SOP_CLASS_UID, tag::MEDIA_STORAGE_SOP_CLASS_UID] {
            self.put_string(key, Vr::UI, class.uid());
        }
        for key in [tag::SOP_INSTANCE_UID, tag::MEDIA_STORAGE_SOP_INSTANCE_UID] {
            self.put_string(key, Vr::UI, instance_uid);
        }
        if self
            .get_string(tag::IMPLEMENTATION_CLASS_UID)
            .is_some_and(|uid| uid != implementation_uid)
        {
            self.remove(tag::IMPLEMENTATION_VERSION_NAME);
        }
        self.put_string(tag::IMPLEMENTATION_CLASS_UID, Vr::UI, implementation_uid);
        Ok(())
    }

    /// Check DICOS storage and instance UID agreement, implementation and
    /// transfer syntax UIDs, and version 1 file meta compatibility. This
    /// checks the in-memory identity only. IOD modules and wire lengths are outside its scope.
    pub fn validate_dicos_identity(&self) -> Result<DicosStorage, DicosError> {
        let compatible = self.get(tag::FILE_META_INFORMATION_VERSION)
            .filter(|e|e.vr==Vr::OB)
            .is_some_and(|e|matches!(&e.value, Value::Bytes(bytes) if bytes.len() == 2 && bytes[1] & 1 == 1));
        if !compatible {
            return Err(DicosError::Validation(
                "missing or incompatible file meta information version".into(),
            ));
        }
        let class = required_uid(self, tag::SOP_CLASS_UID)?;
        let instance = required_uid(self, tag::SOP_INSTANCE_UID)?;
        for (key, expected) in [
            (tag::MEDIA_STORAGE_SOP_CLASS_UID, class),
            (tag::MEDIA_STORAGE_SOP_INSTANCE_UID, instance),
        ] {
            if required_uid(self, key)? != expected {
                return Err(DicosError::Validation(format!(
                    "file meta UID at {key} disagrees with dataset"
                )));
            }
        }
        distinct_uids([
            class,
            instance,
            required_uid(self, tag::IMPLEMENTATION_CLASS_UID)?,
            required_uid(self, tag::TRANSFER_SYNTAX_UID)?,
        ])?;
        DicosStorage::from_uid(class)
            .ok_or_else(|| DicosError::Validation("unrecognized DICOS SOP class".into()))
    }

    /// Identify the storage class, falling back to File Meta Information
    /// when the dataset has no SOP Class UID. This does not validate the IOD.
    pub fn dicos_storage(&self) -> Option<DicosStorage> {
        self.get_string(tag::SOP_CLASS_UID)
            .or_else(|| self.get_string(tag::MEDIA_STORAGE_SOP_CLASS_UID))
            .and_then(DicosStorage::from_uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse, write};

    #[test]
    fn all_classes_round_trip_with_matching_file_meta() {
        for class in DicosStorage::ALL {
            for syntax in [
                transfer::EXPLICIT_VR_LITTLE_ENDIAN,
                transfer::DEFLATED_EXPLICIT_VR,
            ] {
                let mut ds = Dataset::new();
                if syntax == transfer::DEFLATED_EXPLICIT_VR {
                    ds.put_string(tag::TRANSFER_SYNTAX_UID, Vr::UI, syntax);
                }
                ds.set_dicos_identity(class, "2.25.123", "2.25.42").unwrap();
                assert_eq!(ds.validate_dicos_identity().unwrap(), class);
                ds.put_string(tag::SOURCE_APPLICATION_ENTITY_TITLE, Vr::AE, "SOURCE");
                ds.put_string(
                    tag::SENDING_PRESENTATION_ADDRESS,
                    Vr::UR,
                    "dicom://example.org",
                );
                let mut bytes = Vec::new();
                write(&mut bytes, &ds).unwrap();
                let parsed = parse(bytes.as_slice()).unwrap();
                assert_eq!(parsed.validate_dicos_identity().unwrap(), class);
                assert_eq!(parsed.transfer_syntax().uid(), syntax);
                assert_eq!(
                    parsed.get_string(tag::SOURCE_APPLICATION_ENTITY_TITLE),
                    Some("SOURCE")
                );
                assert_eq!(
                    parsed.get_string(tag::SENDING_PRESENTATION_ADDRESS),
                    Some("dicom://example.org")
                );
                assert_eq!(parsed.get_string(tag::SOP_INSTANCE_UID), Some("2.25.123"));
                assert_eq!(
                    parsed.get_string(tag::IMPLEMENTATION_CLASS_UID),
                    Some("2.25.42")
                );
            }
        }
    }

    #[test]
    fn invalid_uid_is_atomic_and_version_follows_implementation() {
        let mut ds = Dataset::new();
        let uid = format!("2.25.{}", "1".repeat(59));
        assert_eq!(uid.len(), 64);
        ds.set_dicos_identity(DicosStorage::Ct, &uid, "2.25.42")
            .unwrap();
        ds.put_string(tag::IMPLEMENTATION_VERSION_NAME, Vr::SH, "ONE");
        let before = ds.clone();
        for bad in [
            "",
            "2..4",
            "1.02",
            "2.3.",
            ".2",
            r"1.2\3",
            "1. 4",
            "1.ñ",
            "1.2\0",
            "2.25.42",
            DicosStorage::Ct.uid(),
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            &format!("{uid}1"),
        ] {
            assert!(
                ds.set_dicos_identity(DicosStorage::Ct, bad, "2.25.42")
                    .is_err(),
                "{bad:?}"
            );
            assert_eq!(ds, before);
        }
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.222", "2.25.42")
            .unwrap();
        assert_eq!(ds.get_string(tag::IMPLEMENTATION_VERSION_NAME), Some("ONE"));
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.222", "2.25.43")
            .unwrap();
        assert!(!ds.contains(tag::IMPLEMENTATION_VERSION_NAME));
    }

    #[test]
    fn validation_detects_missing_or_inconsistent_identity() {
        let mut ds = Dataset::new();
        ds.set_dicos_identity(DicosStorage::Ct, "2.25.123", "2.25.42")
            .unwrap();
        for key in ds.tags() {
            let mut bad = ds.clone();
            bad.remove(key);
            assert!(bad.validate_dicos_identity().is_err(), "{key}");
        }
        for key in [
            tag::MEDIA_STORAGE_SOP_CLASS_UID,
            tag::MEDIA_STORAGE_SOP_INSTANCE_UID,
        ] {
            let mut bad = ds.clone();
            bad.put_string(key, Vr::UI, "2.25.111");
            assert!(bad.validate_dicos_identity().is_err());
            assert_eq!(bad.dicos_storage(), Some(DicosStorage::Ct));
        }
        for (version, valid) in [(vec![1], false), (vec![0, 2], false), (vec![255, 3], true)] {
            ds.insert(Element::new(
                tag::FILE_META_INFORMATION_VERSION,
                Vr::OB,
                Value::Bytes(version),
            ));
            assert_eq!(ds.validate_dicos_identity().is_ok(), valid);
        }
        ds.insert(Element::new(
            tag::SOP_INSTANCE_UID,
            Vr::UI,
            Value::Strings(vec!["2.25.123".into(), "2.25.456".into()]),
        ));
        assert!(ds.validate_dicos_identity().is_err());
    }

    #[test]
    fn registered_storage_classes() {
        let mut ds = Dataset::new();
        assert_eq!(ds.dicos_storage(), None);
        ds.put_string(
            tag::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::UI,
            DICOS_CT_IMAGE_STORAGE,
        );
        assert_eq!(ds.dicos_storage(), Some(DicosStorage::Ct));
        for class in DicosStorage::ALL {
            ds.put_string(tag::SOP_CLASS_UID, Vr::UI, class.uid());
            assert_eq!(ds.dicos_storage(), Some(class));
        }
        ds.put_string(tag::SOP_CLASS_UID, Vr::UI, "1.2.3");
        assert_eq!(ds.dicos_storage(), None);
    }
}
