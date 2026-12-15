use dicos::{tag::*, transfer, CtExposure, Dataset, Element, Value, Vr, XRayExposure};

fn ct() -> CtExposure {
    CtExposure {
        time_ms: Some(500.25),
        current_ma: Some(301.25),
        exposure_mas: Some(150.625),
        source_indices: vec![1, 3],
        modulation: vec!["ANGULAR".into(), "LONGITUDINAL".into()],
        ctdi_vol_mgy: None,
    }
}

fn item(value: &CtExposure) -> Dataset {
    let mut ds = Dataset::new();
    ds.set_ct_exposure(value).unwrap();
    ds
}

fn source(index: u16) -> Dataset {
    let mut row = Dataset::new();
    row.put_u16(XRAY_SOURCE_INDEX, Vr::US, index);
    row.put_string(XRAY_SOURCE_ID, Vr::UC, "A");
    row.put_string(MULTIENERGY_SOURCE_TECHNIQUE, Vr::CS, "SWITCHING_SOURCE");
    row.put_u16(SWITCHING_PHASE_NUMBER, Vr::US, index);
    row.put_string(SOURCE_START_DATE_TIME, Vr::DT, "20250101120000");
    row.put_string(SOURCE_END_DATE_TIME, Vr::DT, "20250101120100");
    row
}

fn detector(index: u16, kind: &str) -> Dataset {
    let mut row = Dataset::new();
    row.put_u16(XRAY_DETECTOR_INDEX, Vr::US, index);
    row.put_string(XRAY_DETECTOR_ID, Vr::UC, "B");
    row.put_string(MULTIENERGY_DETECTOR_TYPE, Vr::CS, kind);
    row
}

fn path(index: u16, source: u16, detector: u16) -> Dataset {
    let mut row = Dataset::new();
    row.put_u16(MULTIENERGY_CT_PATH_INDEX, Vr::US, index);
    row.put_u16(REFERENCED_XRAY_SOURCE_INDEX, Vr::US, source);
    row.put_u16(REFERENCED_XRAY_DETECTOR_INDEX, Vr::US, detector);
    row
}

fn enhanced(items: Vec<Dataset>, shared: bool) -> Dataset {
    let mut ds = Dataset::new();
    ds.put_string(NUMBER_OF_FRAMES, Vr::IS, "2");
    ds.put_string(IMAGE_TYPE, Vr::CS, "ORIGINAL\\PRIMARY");
    ds.put_string(MULTIENERGY_CT_ACQUISITION, Vr::CS, "YES");
    ds.put_sequence(
        MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
        (1..=3).map(source).collect(),
    );
    ds.put_sequence(
        MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE,
        vec![detector(1, "INTEGRATING")],
    );
    ds.put_sequence(
        MULTIENERGY_CT_PATH_SEQUENCE,
        (1..=3).map(|i| path(i, i, 1)).collect(),
    );
    let mut group = Dataset::new();
    group.put_sequence(CT_EXPOSURE_SEQUENCE, items);
    if shared {
        ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![group]);
    } else {
        ds.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![Dataset::new()]);
        ds.put_sequence(
            PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new(), group],
        );
    }
    ds
}

#[test]
#[allow(deprecated)]
fn measurement_addresses_and_units_are_distinct() {
    assert_eq!(XRAY_TUBE_CURRENT_IN_MA, XRAY_TUBE_CURRENT_IN_UA);
    assert_eq!(EXPOSURE_IN_MAS, EXPOSURE_IN_UAS);
    for (key, number, vr) in [
        (EXPOSURE_TIME_IN_US, 0x8150, Vr::DS),
        (XRAY_TUBE_CURRENT_IN_UA, 0x8151, Vr::DS),
        (EXPOSURE_IN_UAS, 0x1153, Vr::IS),
        (EXPOSURE_TIME_IN_MS, 0x9328, Vr::FD),
        (CT_XRAY_TUBE_CURRENT_IN_MA, 0x9330, Vr::FD),
        (CT_EXPOSURE_IN_MAS, 0x9332, Vr::FD),
    ] {
        assert_eq!(key, Tag::new(0x18, number));
        assert_eq!(key.implicit_vr(false), Some(vr));
    }
}

#[test]
fn classic_and_multi_energy_round_trip_without_conversion() {
    let classic = XRayExposure {
        time_ms: Some(500),
        current_ma: Some(301),
        exposure_mas: Some(151),
        time_us: Some(500250.5),
        current_ua: Some(301250.75),
        exposure_uas: Some(150625),
    };
    let second = CtExposure {
        source_indices: vec![2],
        modulation: vec!["NONE".into()],
        ctdi_vol_mgy: Some(12.25),
        ..ct()
    };
    for shared in [true, false] {
        let mut ds = enhanced(vec![item(&ct()), item(&second)], shared);
        ds.set_xray_exposure(classic).unwrap();
        for syntax in [
            transfer::EXPLICIT_VR_LITTLE_ENDIAN,
            transfer::IMPLICIT_VR_LITTLE_ENDIAN,
            transfer::EXPLICIT_VR_BIG_ENDIAN,
        ] {
            let mut bytes = vec![];
            dicos::write_dataset(&mut bytes, &ds, syntax).unwrap();
            let parsed = dicos::parse_dataset(bytes.as_slice(), syntax).unwrap();
            parsed.validate_standard_attributes().unwrap();
            parsed.validate_functional_groups().unwrap();
            let tables = parsed.multi_energy_ct().unwrap().unwrap();
            assert_eq!(tables.paths().len(), 3);
            assert!(tables.path(0).is_none() && tables.path(4).is_none());
            let third = tables.path(3).unwrap();
            assert_eq!(third.source.get_u16(SWITCHING_PHASE_NUMBER), Some(3));
            assert!(std::ptr::eq(third.source, tables.source(3).unwrap()));
            assert!(std::ptr::eq(third.detector, tables.detector(1).unwrap()));
            assert_eq!(parsed.xray_exposure().unwrap(), classic);
            assert_eq!(
                parsed.frame_ct_exposures(1).unwrap(),
                [ct(), second.clone()]
            );
            assert_eq!(
                parsed.frame_ct_exposures(0).unwrap().len(),
                if shared { 2 } else { 0 }
            );
            assert!(parsed.frame_ct_exposures(2).is_err());
        }
    }
}

#[test]
fn invalid_updates_do_not_clear_existing_measurements() {
    let mut ds = item(&ct());
    ds.put_string(EXPOSURE_TIME, Vr::IS, "10");
    ds.insert(Element::new(ESTIMATED_DOSE_SAVING, Vr::FD, Value::F64(40.)));
    let saved = ds.clone();
    for bad in [
        XRayExposure {
            current_ma: Some(u32::MAX),
            ..Default::default()
        },
        XRayExposure {
            time_us: Some(-1.),
            ..Default::default()
        },
        XRayExposure {
            current_ua: Some(f64::NAN),
            ..Default::default()
        },
    ] {
        assert!(ds.set_xray_exposure(bad).is_err());
        assert_eq!(ds, saved);
    }
    for bad in [
        CtExposure {
            source_indices: vec![1, 0],
            ..ct()
        },
        CtExposure {
            exposure_mas: Some(f64::INFINITY),
            ..ct()
        },
        CtExposure {
            modulation: vec!["NONE".into(), "ANGULAR".into()],
            ..ct()
        },
        CtExposure {
            modulation: vec!["A\\B".into()],
            ..ct()
        },
    ] {
        assert!(ds.set_ct_exposure(&bad).is_err());
        assert_eq!(ds, saved);
    }
    ds.set_ct_exposure(&CtExposure::default()).unwrap();
    assert_eq!(ds.xray_exposure().unwrap().time_ms, Some(10));
    assert_eq!(
        ds.get(ESTIMATED_DOSE_SAVING),
        saved.get(ESTIMATED_DOSE_SAVING)
    );
    assert_eq!(ds.ct_exposure().unwrap(), CtExposure::default());
    ds.put_string(EXPOSURE_TIME, Vr::IS, "1\\2");
    assert!(ds.xray_exposure().is_err());
}

#[test]
fn shared_exposure_checks_later_original_frames() {
    let mut exposure = ct();
    exposure.time_ms = None;
    let mut ds = enhanced(vec![item(&exposure)], true);
    ds.put_string(IMAGE_TYPE, Vr::CS, "DERIVED\\PRIMARY");
    let mut kind = Dataset::new();
    kind.put_string(FRAME_TYPE, Vr::CS, "ORIGINAL\\PRIMARY\\VOLUME\\NONE");
    let mut frame = Dataset::new();
    frame.put_sequence(CT_IMAGE_FRAME_TYPE_SEQUENCE, vec![kind]);
    ds.put_sequence(
        PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![Dataset::new(), frame],
    );
    assert_eq!(ds.frame_ct_exposures(0).unwrap(), [exposure]);
    assert!(ds.frame_ct_exposures(1).is_err());
    assert!(matches!(
        ds.validate_functional_groups(),
        Err(dicos::DicosError::InvalidValue {
            group: 0x0018,
            element: 0x9328,
            ..
        })
    ));
}

#[test]
fn macro_checks_originals_sources_and_optional_code_items() {
    for key in [
        REFERENCED_XRAY_SOURCE_INDEX,
        CT_XRAY_TUBE_CURRENT_IN_MA,
        EXPOSURE_TIME_IN_MS,
        CT_EXPOSURE_IN_MAS,
        EXPOSURE_MODULATION_TYPE,
        CTDI_VOL,
    ] {
        let mut bad = item(&ct());
        bad.remove(key);
        let ds = enhanced(vec![item(&ct()), bad], true);
        assert!(ds.frame_ct_exposures(0).is_err(), "{key:?}");
        assert!(ds.validate_functional_groups().is_err());
    }
    let mut single = enhanced(vec![item(&ct()), item(&ct())], false);
    single.remove(MULTIENERGY_CT_ACQUISITION);
    single.remove(MULTIENERGY_CT_PATH_SEQUENCE);
    single.remove(MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE);
    single.remove(MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE);
    assert!(single.validate_functional_groups().is_err());
    let mut extra = item(&ct());
    extra.insert(Element::new(
        WATER_EQUIVALENT_DIAMETER,
        Vr::FD,
        Value::F64(100.),
    ));
    assert!(enhanced(vec![extra.clone()], true)
        .validate_functional_groups()
        .is_err());
    let mut code = Dataset::new();
    code.put_string(CODE_VALUE, Vr::SH, "EXAMPLE");
    code.put_string(CODING_SCHEME_DESIGNATOR, Vr::SH, "99TEST");
    code.put_string(CODE_MEANING, Vr::LO, "Example");
    extra.put_sequence(
        WATER_EQUIVALENT_DIAMETER_CALCULATION_METHOD_CODE_SEQUENCE,
        vec![code.clone()],
    );
    enhanced(vec![extra.clone()], true)
        .validate_functional_groups()
        .unwrap();
    extra.put_sequence(CTDI_PHANTOM_TYPE_CODE_SEQUENCE, vec![code.clone(), code]);
    assert!(enhanced(vec![extra], true)
        .validate_functional_groups()
        .is_err());
}

fn details(indices: &[u16]) -> Dataset {
    let mut d = Dataset::new();
    d.insert(Element::new(
        REFERENCED_PATH_INDEX,
        Vr::US,
        Value::U16s(indices.to_vec()),
    ));
    d
}

#[test]
fn classic_single_source_multilayer_paths() {
    // PS3.17 JJJJ.5.1.2 topology. Use PS3.3 C.8.2.2.3 reference tags.
    let mut owner = Dataset::new();
    let mut tube = source(1);
    tube.put_string(MULTIENERGY_SOURCE_TECHNIQUE, Vr::CS, "CONSTANT_SOURCE");
    tube.remove(SWITCHING_PHASE_NUMBER);
    owner.put_sequence(MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE, vec![tube]);
    owner.put_sequence(
        MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE,
        vec![detector(1, "MULTILAYER"), detector(2, "MULTILAYER")],
    );
    owner.put_sequence(
        MULTIENERGY_CT_PATH_SEQUENCE,
        vec![path(1, 1, 1), path(2, 1, 2)],
    );
    owner.put_sequence(
        CT_EXPOSURE_SEQUENCE,
        vec![item(&CtExposure {
            source_indices: vec![1],
            ..ct()
        })],
    );
    for key in [
        CT_GEOMETRY_SEQUENCE,
        CT_ACQUISITION_DETAILS_SEQUENCE,
        CT_XRAY_DETAILS_SEQUENCE,
    ] {
        owner.put_sequence(key, vec![details(&[1, 2])]);
    }
    let mut ds = Dataset::new();
    ds.put_string(MULTIENERGY_CT_ACQUISITION, Vr::CS, "YES");
    ds.put_sequence(MULTIENERGY_CT_ACQUISITION_SEQUENCE, vec![owner.clone()]);
    ds.validate_functional_groups().unwrap();
    let tables = ds.multi_energy_ct().unwrap().unwrap();
    assert!(std::ptr::eq(
        tables.path(1).unwrap().source,
        tables.path(2).unwrap().source
    ));
    assert_eq!(
        tables
            .path(2)
            .unwrap()
            .detector
            .get_u16(XRAY_DETECTOR_INDEX),
        Some(2)
    );
    for key in [
        CT_GEOMETRY_SEQUENCE,
        CT_ACQUISITION_DETAILS_SEQUENCE,
        CT_XRAY_DETAILS_SEQUENCE,
        CT_EXPOSURE_SEQUENCE,
    ] {
        let mut bad = owner.clone();
        bad.remove(key);
        ds.put_sequence(MULTIENERGY_CT_ACQUISITION_SEQUENCE, vec![bad]);
        assert!(ds.validate_functional_groups().is_err());
    }
    ds.put_sequence(
        MULTIENERGY_CT_ACQUISITION_SEQUENCE,
        vec![owner.clone(), owner],
    );
    assert!(ds.multi_energy_ct().is_err());
}

#[test]
fn invalid_indices_and_missing_source_tables_are_rejected() {
    let mut single = Dataset::new();
    single.put_string(NUMBER_OF_FRAMES, Vr::IS, "1");
    let mut group = Dataset::new();
    group.put_sequence(CT_GEOMETRY_SEQUENCE, vec![details(&[1])]);
    single.put_sequence(SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![group]);
    assert!(single.validate_functional_groups().is_err());
    let valid = enhanced(vec![item(&ct())], true);
    for key in [
        MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
        MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE,
        MULTIENERGY_CT_PATH_SEQUENCE,
    ] {
        let mut ds = valid.clone();
        ds.remove(key);
        assert!(ds.frame_ct_exposures(0).is_err());
        assert!(ds.validate_functional_groups().is_err());
    }
    for paths in [
        vec![path(1, 1, 1)],
        vec![path(1, 1, 1), path(1, 2, 1)],
        vec![path(1, 1, 1), path(2, 4, 1)],
        vec![path(1, 0, 1), path(2, 2, 1)],
        vec![path(1, 1, 2), path(2, 2, 1)],
    ] {
        let mut ds = valid.clone();
        ds.put_sequence(MULTIENERGY_CT_PATH_SEQUENCE, paths);
        assert!(ds.multi_energy_ct().is_err());
    }
    for indices in [vec![1, 4], vec![0, 2]] {
        let mut bad = item(&ct());
        bad.insert(Element::new(
            REFERENCED_XRAY_SOURCE_INDEX,
            Vr::US,
            Value::U16s(indices),
        ));
        let ds = enhanced(vec![bad], false);
        assert!(ds.frame_ct_exposures(1).is_err());
        assert!(ds.validate_functional_groups().is_err());
    }
    for key in [
        CT_GEOMETRY_SEQUENCE,
        CT_ACQUISITION_DETAILS_SEQUENCE,
        CT_XRAY_DETAILS_SEQUENCE,
    ] {
        let mut ds = valid.clone();
        let mut bad = Dataset::new();
        bad.put_sequence(key, vec![details(&[3, 1]), details(&[1, 4])]);
        ds.put_sequence(
            PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new(), bad],
        );
        assert!(ds.validate_functional_groups().is_err());
    }
}

#[test]
fn switching_phases_and_photon_counting_bins() {
    let mut ds = enhanced(vec![item(&ct())], true);
    for key in [
        XRAY_SOURCE_ID,
        SOURCE_START_DATE_TIME,
        SOURCE_END_DATE_TIME,
        SWITCHING_PHASE_NUMBER,
        MULTIENERGY_SOURCE_TECHNIQUE,
    ] {
        let mut last = source(3);
        last.remove(key);
        ds.put_sequence(
            MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
            vec![source(1), source(2), last],
        );
        assert!(ds.multi_energy_ct().is_err(), "{key:?}");
    }
    let mut second = source(2);
    second.put_u16(SWITCHING_PHASE_NUMBER, Vr::US, 1);
    ds.put_sequence(
        MULTIENERGY_CT_XRAY_SOURCE_SEQUENCE,
        vec![source(1), second, source(3)],
    );
    assert!(ds.multi_energy_ct().is_err());
    let mut ds = enhanced(vec![item(&ct())], true);
    let mut bin = detector(1, "PHOTON_COUNTING");
    bin.put_string(NOMINAL_MIN_ENERGY, Vr::DS, "10");
    ds.put_sequence(MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE, vec![bin.clone()]);
    assert!(ds.multi_energy_ct().is_err());
    bin.put_string(NOMINAL_MAX_ENERGY, Vr::DS, "50");
    ds.put_sequence(MULTIENERGY_CT_XRAY_DETECTOR_SEQUENCE, vec![bin]);
    ds.validate_functional_groups().unwrap();
}
