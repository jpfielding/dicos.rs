#![no_main]

//! Fuzz target: the DICOS parser must never panic on arbitrary input.
//!
//! Exercises the checked and compatibility readers with a 1 MiB per-element
//! allocation cap so a crafted length field cannot exhaust memory. Any
//! `Err` is an acceptable, well-typed rejection; only a panic (unwrap, index
//! out of bounds, unbounded allocation) is a finding.

use libfuzzer_sys::fuzz_target;
use std::io::Cursor;

fuzz_target!(|data: &[u8]| {
    let _ = dicos::parse_dicos_with_limit(data, 1 << 20);
    if let Ok(ds) = dicos::parse_with_limit(Cursor::new(data), 1 << 20) {
        let _ = ds.enhanced_palettes();
        let _ = ds.blending_weights();
        let _ = ds.frame_assignments();
        if let Some(items) =
            ds.get_sequence(dicos::tag::PRESENTATION_STATE_CLASSIFICATION_COMPONENT_SEQUENCE)
        {
            for item in items.iter().take(2) {
                let _ = item.palette_transform();
            }
        }
        for frame in [0, ds.number_of_frames().saturating_sub(1) as usize] {
            let _ = ds.frame_data_type(frame);
            if let Ok(dimensions) = ds.frame_dimensions(frame) {
                for dim in dimensions.iter().take(4) {
                    if let Some(group) = dim.functional_group {
                        let _ = ds.functional_group(frame, group);
                    }
                }
            }
        }
    }
});
