use dicos::{
    tag, transfer, Dataset, FrameGeometry,
    GeometrySpace::{Patient, Volume},
    Vr,
};

const PLANE: FrameGeometry = FrameGeometry {
    position: [10., 20., 30.],
    row_direction: [0., 1., 0.],
    column_direction: [0., 0., -1.],
    pixel_spacing: [0.75, 0.25],
};

#[test]
fn classic_pixel_centers_follow_the_direction_of_each_axis() {
    let mut ds = Dataset::new();
    assert_eq!(ds.frame_geometry(0, Patient).unwrap(), None);
    ds.set_image_plane(PLANE).unwrap();
    ds.put_string(tag::IMAGE_ORIENTATION_PATIENT, Vr::DS, r"0\1\0\0\0\-1");
    let g = ds.frame_geometry(0, Patient).unwrap().unwrap();
    assert_eq!(g, PLANE);
    assert_eq!(g.pixel_center(3., 2.), [10., 20.75, 28.5]);
    assert_eq!(g.pixel_center(0., 0.), g.position);
    assert_eq!(g.normal(), [-1., 0., 0.]);
    assert_eq!(ds.frame_geometry(0, Volume).unwrap(), None);
    assert!(ds.frame_geometry(1, Patient).is_err());
    let before = ds.clone();
    assert!(ds.set_frame_geometries(Volume, &[g]).is_err());
    assert!(ds == before);
    ds.remove(tag::IMAGE_POSITION_PATIENT);
    assert!(ds.frame_geometry(0, Patient).is_err());
}

#[test]
fn volume_and_patient_frames_survive_explicit_implicit_and_big_endian() {
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let mut planes = [PLANE; 2];
    planes[1].position[0] += 2.;
    ds.set_frame_geometries(Patient, &planes).unwrap();
    let mut volumes = [PLANE; 2];
    volumes[0].position[1] = std::f64::consts::PI;
    volumes[1].column_direction = [1., 0., 0.];
    ds.set_frame_geometries(Volume, &volumes).unwrap();
    let common = &ds
        .get_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()[0];
    assert!(common.contains(tag::PIXEL_MEASURES_SEQUENCE));
    assert!(common.contains(tag::PLANE_ORIENTATION_SEQUENCE));
    assert!(!common.contains(tag::PLANE_POSITION_SEQUENCE));
    assert!(!common.contains(tag::PLANE_ORIENTATION_VOLUME_SEQUENCE));
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = Vec::new();
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        for i in 0..2 {
            assert_eq!(parsed.frame_geometry(i, Patient).unwrap(), Some(planes[i]));
            assert_eq!(parsed.frame_geometry(i, Volume).unwrap(), Some(volumes[i]));
        }
    }
}

#[test]
fn moving_shared_measures_preserves_thickness_and_unrelated_items() {
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let mut shared = Dataset::new();
    let mut measures = Dataset::new();
    measures.put_string(tag::SLICE_THICKNESS, Vr::DS, "12");
    shared.put_sequence(tag::PIXEL_MEASURES_SEQUENCE, vec![measures]);
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    let mut local = Dataset::new();
    local.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, vec![local; 2]);
    let mut planes = [PLANE; 2];
    planes[1].pixel_spacing[0] = 1.;
    ds.set_frame_geometries(Patient, &planes).unwrap();
    for (i, plane) in planes.into_iter().enumerate() {
        assert_eq!(ds.frame_geometry(i, Patient).unwrap(), Some(plane));
        let item = &ds
            .functional_group(i, tag::PIXEL_MEASURES_SEQUENCE)
            .unwrap()
            .unwrap()[0];
        assert_eq!(item.get_f64(tag::SLICE_THICKNESS), Some(12.));
        assert!(ds
            .functional_group(i, tag::FRAME_CONTENT_SEQUENCE)
            .unwrap()
            .is_some());
    }
}

#[test]
fn invalid_late_plane_and_malformed_groups_leave_dataset_unchanged() {
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    ds.set_frame_geometries(Patient, &[PLANE; 2]).unwrap();
    let original = ds.clone();
    for invalid in [
        FrameGeometry {
            row_direction: PLANE.column_direction,
            ..PLANE
        },
        FrameGeometry {
            position: [f64::NAN; 3],
            ..PLANE
        },
        FrameGeometry {
            pixel_spacing: [0., 1.],
            ..PLANE
        },
        FrameGeometry {
            column_direction: [0., 0., 2.],
            ..PLANE
        },
    ] {
        assert!(ds.set_frame_geometries(Patient, &[PLANE, invalid]).is_err());
        assert!(ds == original);
    }
    assert!(ds.set_image_plane(PLANE).is_err());
    assert!(ds.set_frame_geometries(Volume, &[PLANE]).is_err());
    let mut item = Dataset::new();
    item.put_sequence(tag::PLANE_POSITION_SEQUENCE, vec![Dataset::new()]);
    ds.put_sequence(
        tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![Dataset::new(), item],
    );
    let before = ds.clone();
    assert!(ds.frame_geometry(1, Patient).is_err());
    assert!(ds.set_frame_geometries(Patient, &[PLANE; 2]).is_err());
    assert!(ds == before);
}

#[test]
fn decimal_rounding_and_singleton_spacing() {
    let mut ds = Dataset::new();
    ds.put_u16(tag::ROWS, Vr::US, 1);
    ds.put_u16(tag::COLUMNS, Vr::US, 32);
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let plane = FrameGeometry {
        row_direction: [c, c, 0.],
        column_direction: [-c, c, 0.],
        pixel_spacing: [0., 1e-18],
        ..PLANE
    };
    ds.set_image_plane(plane).unwrap();
    let got = ds.frame_geometry(0, Patient).unwrap().unwrap();
    assert!((got.row_direction[0] - c).abs() < 1e-11);
    assert_eq!(got.pixel_spacing, plane.pixel_spacing);
    for bad in [
        r"1\0",
        r"1\2\3",
        r"1\NaN",
        r"1\1e999",
        r"-1\2",
        r"1\1.0E++2",
    ] {
        ds.put_string(tag::PIXEL_SPACING, Vr::DS, bad);
        assert!(ds.frame_geometry(0, Patient).is_err(), "{bad}");
    }
}

#[test]
fn historical_stack_plane_keeps_input_precision_without_inventing_frame_origins() {
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "256");
    ds.put_string(tag::IMAGE_ORIENTATION_PATIENT, Vr::DS, r"0\0\-1\0\1\0");
    ds.put_string(
        tag::IMAGE_POSITION_PATIENT,
        Vr::DS,
        r"-343.0000042915344\-222.99999952316284\-5",
    );
    ds.put_string(
        tag::PIXEL_SPACING,
        Vr::DS,
        r"1.782153146341443\1.7421874962747097",
    );
    let plane = ds.image_plane().unwrap().unwrap();
    assert_eq!(
        plane.position,
        [-343.0000042915344, -222.99999952316284, -5.]
    );
    assert_eq!(plane.pixel_spacing, [1.782153146341443, 1.7421874962747097]);
    assert_eq!(plane.normal(), [1., 0., 0.]);
    for frame in [0, 255] {
        assert_eq!(ds.frame_geometry(frame, Patient).unwrap(), None);
    }
    let mut classic = Dataset::new();
    classic.set_image_plane(plane).unwrap();
    for key in [tag::IMAGE_POSITION_PATIENT, tag::PIXEL_SPACING] {
        assert!(classic.get_strs(key).unwrap().iter().all(|s| s.len() <= 16));
    }
    let recovered = classic.image_plane().unwrap().unwrap();
    assert!((plane.position[0] - recovered.position[0]).abs() < 1e-8);
}

#[test]
fn calibrated_projection_spacing_preserves_three_independent_pairs() {
    use dicos::{PixelSpacing, SpacingCalibration::*};
    let mut ds = Dataset::new();
    ds.set_image_plane(PLANE).unwrap();
    for kind in [Geometry, Fiducial] {
        let spacing = PixelSpacing {
            pixel: Some([0.1, 0.2]),
            imager: Some([0.11, 0.22]),
            nominal_scanned: Some([0.12, 0.24]),
            calibration: Some(kind),
            description: Some("Échelle 10 mm"),
        };
        ds.set_pixel_spacing(spacing).unwrap();
        for uid in [
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
            transfer::EXPLICIT_VR_BIG_ENDIAN,
            transfer::DEFLATED_EXPLICIT_VR,
        ] {
            let mut bytes = vec![];
            dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
            let read = dicos::parse_dataset(&bytes[..], uid).unwrap();
            assert_eq!(read.pixel_spacing().unwrap(), spacing);
            assert_eq!(
                read.image_plane().unwrap().unwrap().pixel_spacing,
                [0.1, 0.2]
            );
        }
    }
    ds.set_pixel_spacing(PixelSpacing::default()).unwrap();
    assert_eq!(ds.pixel_spacing().unwrap(), PixelSpacing::default());
    assert!(ds.contains(tag::IMAGE_POSITION_PATIENT));
}

#[test]
fn spacing_validation_is_atomic_and_axis_specific() {
    use dicos::{PixelSpacing, SpacingCalibration};
    let mut ds = Dataset::new();
    ds.put_u16(tag::ROWS, Vr::US, 1);
    ds.put_u16(tag::COLUMNS, Vr::US, 3);
    let base = PixelSpacing {
        imager: Some([0., 0.25]),
        ..Default::default()
    };
    ds.set_pixel_spacing(base).unwrap();
    let before = ds.clone();
    let calibrated = PixelSpacing {
        pixel: Some([0., 0.2]),
        calibration: Some(SpacingCalibration::Geometry),
        description: Some("corrected"),
        ..base
    };
    for invalid in [
        PixelSpacing {
            pixel: None,
            ..calibrated
        },
        PixelSpacing {
            description: None,
            ..calibrated
        },
        PixelSpacing {
            description: Some("  "),
            ..calibrated
        },
        PixelSpacing {
            description: Some("a\\b"),
            ..calibrated
        },
        PixelSpacing {
            description: Some(&"x".repeat(65)),
            ..calibrated
        },
        PixelSpacing {
            nominal_scanned: Some([0.25, 0.]),
            ..calibrated
        },
        PixelSpacing {
            imager: Some([-0.1, 0.25]),
            ..calibrated
        },
        PixelSpacing {
            pixel: Some([0.1, f64::NAN]),
            ..calibrated
        },
    ] {
        assert!(ds.set_pixel_spacing(invalid).is_err());
        assert_eq!(ds, before);
    }
    for (key, vr, text) in [
        (tag::NOMINAL_SCANNED_PIXEL_SPACING, Vr::DS, "0.1"),
        (tag::IMAGER_PIXEL_SPACING, Vr::DS, "1\\2\\3"),
        (tag::PIXEL_SPACING_CALIBRATION_TYPE, Vr::CS, "OTHER"),
        (
            tag::PIXEL_SPACING_CALIBRATION_DESCRIPTION,
            Vr::SH,
            "wrong VR",
        ),
    ] {
        ds.set_pixel_spacing(calibrated).unwrap();
        ds.put_string(key, vr, text);
        assert!(ds.pixel_spacing().is_err());
    }
}

#[test]
fn relative_aspect_ratio_preserves_scale_and_rejects_zero_even_on_singleton_axes() {
    let mut ds = Dataset::new();
    ds.put_u16(tag::ROWS, Vr::US, 1);
    ds.put_u16(tag::COLUMNS, Vr::US, 1);
    assert_eq!(ds.pixel_aspect_ratio().unwrap(), None);
    ds.put_string(tag::PIXEL_ASPECT_RATIO, Vr::IS, " +06\\05 ");
    assert_eq!(ds.pixel_aspect_ratio().unwrap(), Some([6, 5]));
    ds.set_pixel_aspect_ratio(Some([60, 50])).unwrap();
    for invalid in [[0, 1], [1, 0], [1, 2147483648]] {
        assert!(ds.set_pixel_aspect_ratio(Some(invalid)).is_err());
        assert_eq!(ds.pixel_aspect_ratio().unwrap(), Some([60, 50]));
    }
    let uid = transfer::IMPLICIT_VR_LITTLE_ENDIAN;
    let mut bytes = Vec::new();
    dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
    let parsed = dicos::parse_dataset(&bytes[..], uid).unwrap();
    assert_eq!(parsed.pixel_aspect_ratio().unwrap(), Some([60, 50]));
    for value in [
        "0\\1",
        "1\\-1",
        "1",
        "3\\4\\5",
        "1.5\\2",
        "1\\2147483648",
        "0000000000001\\2",
    ] {
        ds.put_string(tag::PIXEL_ASPECT_RATIO, Vr::IS, value);
        assert!(ds.pixel_aspect_ratio().is_err());
    }
    ds.put_string(tag::PIXEL_ASPECT_RATIO, Vr::DS, "3\\2");
    assert!(ds.pixel_aspect_ratio().is_err());
    ds.set_pixel_aspect_ratio(None).unwrap();
    assert!(!ds.contains(tag::PIXEL_ASPECT_RATIO));
}

#[test]
fn named_stack_positions_preserve_order_and_per_frame_content() {
    use dicos::{DimensionIndex, StackPosition};
    let mut ds = Dataset::new();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    let same = StackPosition {
        id: "CT",
        position: 42,
    };
    ds.set_frame_stack_positions(&[same, same]).unwrap();
    assert!(!ds
        .get_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
        .unwrap()[0]
        .contains(tag::FRAME_CONTENT_SEQUENCE));
    assert_eq!(
        ds.get_sequence(tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
            .unwrap()
            .len(),
        2
    );
    ds.set_frame_dimensions(&[DimensionIndex::new(
        "2.25.51",
        tag::IN_STACK_POSITION_NUMBER,
        Some(tag::FRAME_CONTENT_SEQUENCE),
        &[2, 1],
    )])
    .unwrap();
    let positions = [
        same,
        StackPosition {
            id: "CT",
            position: 12,
        },
    ];
    ds.set_frame_stack_positions(&positions).unwrap();
    for uid in [
        transfer::EXPLICIT_VR_LITTLE_ENDIAN,
        transfer::IMPLICIT_VR_LITTLE_ENDIAN,
        transfer::EXPLICIT_VR_BIG_ENDIAN,
    ] {
        let mut bytes = vec![];
        dicos::write_dataset(&mut bytes, &ds, uid).unwrap();
        let parsed = dicos::parse_dataset(bytes.as_slice(), uid).unwrap();
        parsed.validate_functional_groups().unwrap();
        for (i, position) in positions.iter().enumerate() {
            assert_eq!(parsed.frame_stack_position(i).unwrap(), Some(*position));
            assert_eq!(parsed.frame_dimensions(i).unwrap()[0].index, [2, 1][i]);
        }
        assert!(parsed.frame_stack_position(2).is_err());
    }
    let before = ds.clone();
    for bad in [
        StackPosition { id: " ", ..same },
        StackPosition { id: r"A\B", ..same },
        StackPosition {
            id: "12345678901234567",
            ..same
        },
        StackPosition {
            position: 0,
            ..same
        },
    ] {
        assert!(ds.set_frame_stack_positions(&[same, bad]).is_err());
    }
    assert!(ds.set_frame_stack_positions(&[same]).is_err());
    assert_eq!(ds, before);
}

#[test]
fn repeated_stack_positions_require_equal_patient_geometry() {
    use dicos::StackPosition;
    let same = StackPosition {
        id: "A",
        position: 1,
    };
    for other in [
        FrameGeometry {
            position: [10., 20., 31.],
            ..PLANE
        },
        FrameGeometry {
            row_direction: [1., 0., 0.],
            ..PLANE
        },
        FrameGeometry {
            pixel_spacing: [1., 0.25],
            ..PLANE
        },
        FrameGeometry {
            pixel_spacing: [0.75, 0.3],
            ..PLANE
        },
    ] {
        let mut ds = Dataset::new();
        ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
        let mut named = ds.clone();
        named.set_frame_stack_positions(&[same, same]).unwrap();
        named
            .set_frame_geometries(Patient, &[PLANE, PLANE])
            .unwrap();
        let prior = named.clone();
        assert!(named
            .set_frame_geometries(Patient, &[PLANE, other])
            .is_err());
        assert_eq!(named, prior);
        if other.pixel_spacing != PLANE.pixel_spacing {
            assert!(named.set_frame_geometries(Volume, &[PLANE, other]).is_err());
            assert_eq!(named, prior);
        }
        ds.set_frame_geometries(Patient, &[PLANE, other]).unwrap();
        let before = ds.clone();
        assert!(ds.set_frame_stack_positions(&[same, same]).is_err());
        assert_eq!(ds, before);
        ds.set_frame_stack_positions(&[same, StackPosition { id: "B", ..same }])
            .unwrap();
        ds.validate_functional_groups().unwrap();
    }
}

#[test]
fn checked_stacks_compare_thickness_numerically_and_require_position() {
    let mut ds = Dataset::new();
    ds.set_dicos_identity(dicos::DicosStorage::Ct, "2.25.21", "2.25.22")
        .unwrap();
    ds.put_string(tag::NUMBER_OF_FRAMES, Vr::IS, "2");
    ds.put_sequence(tag::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
    let frame = |thickness: &str, position: Option<u32>| {
        let mut item = Dataset::new();
        item.put_string(tag::STACK_ID, Vr::SH, "A");
        if let Some(n) = position {
            item.put_u32(tag::IN_STACK_POSITION_NUMBER, Vr::UL, n);
        }
        let mut measures = Dataset::new();
        measures.put_string(tag::SLICE_THICKNESS, Vr::DS, thickness);
        let mut fg = Dataset::new();
        fg.put_sequence(tag::FRAME_CONTENT_SEQUENCE, vec![item]);
        fg.put_sequence(tag::PIXEL_MEASURES_SEQUENCE, vec![measures]);
        fg
    };
    for (thickness, position, ok) in [
        ("1.0", Some(1), true),
        ("2", Some(1), false),
        ("2", Some(2), true),
        ("1", None, false),
        ("1", Some(0), false),
    ] {
        ds.put_sequence(
            tag::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![frame("1", Some(1)), frame(thickness, position)],
        );
        let mut bytes = vec![];
        assert_eq!(dicos::write_dicos(&mut bytes, &ds).is_ok(), ok);
        if !ok {
            assert!(bytes.is_empty());
            dicos::write(&mut bytes, &ds).unwrap();
        }
        assert_eq!(dicos::parse_dicos(bytes.as_slice()).is_ok(), ok);
    }
}
