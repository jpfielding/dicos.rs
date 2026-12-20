#![no_main]

//! Fuzz target: the JPEG 2000 decoder must never panic on arbitrary input.
//!
//! The first 4 bytes are consumed as two little-endian `u16` dimensions, each
//! clamped to `1..=512`, and the remainder is fed to both grayscale and RGB decoders at those
//! dimensions. Any `Err` is an acceptable, well-typed rejection; only a panic
//! (unwrap, index-out-of-bounds, unbounded allocation) is a finding.

use libfuzzer_sys::fuzz_target;

fn clamp_dim(bytes: [u8; 2]) -> u32 {
    u32::from(u16::from_le_bytes(bytes)).clamp(1, 512)
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let width = clamp_dim([data[0], data[1]]);
    let height = clamp_dim([data[2], data[3]]);
    let mut opts = jpeg2k::DecodeOptions::default();
    opts.max_samples = Some(3 * 512 * 512);
    opts.max_layers = std::num::NonZeroU16::new(u16::from(data[0] % 5));
    if let Ok(index) = jpeg2k::read_jp2_index(&data[4..]) {
        let _ = index.verify_packets(opts);
        let component = usize::from(data[0]);
        let tile = usize::from(data[1]);
        let ordinal = usize::from(u16::from_le_bytes([data[2], data[3]]));
        let _ = index.tile_part_header(tile, ordinal);
        let _ = index.packet(component, tile, ordinal);
        let _ = index.packet_header(component, tile, ordinal);
    }
    if let Ok(image) = jpeg2k::decode_planar(&data[4..], opts) {
        let mut total = 0;
        for plane in image.components {
            assert_eq!(
                plane.samples.len(),
                plane.width as usize * plane.height as usize
            );
            total += plane.samples.len();
        }
        assert!(total <= 3 * 512 * 512);
    }
    if let Ok(image) = jpeg2k::decode_planar32(&data[4..], opts) {
        let total: usize = image.components.iter().map(|c| c.samples.len()).sum();
        assert!(total <= 3 * 512 * 512);
    }
    if let Ok(image) = jpeg2k::decode_planar64(&data[4..], opts) {
        let total: usize = image.components.iter().map(|c| c.samples.len()).sum();
        assert!(total <= 3 * 512 * 512);
    }
    let _ = jpeg2k::decode(&data[4..], width, height);
    let _ = jpeg2k::decode_rgb(&data[4..], width, height, Default::default());
});
