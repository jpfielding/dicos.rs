use jpegrle::{
    decode_region_into,
    SegmentOrder::{LsbFirst, MsbFirst},
};

// Two rows of three identical samples per segment.
fn frame(count: u32) -> Vec<u8> {
    let mut bytes = vec![0; 64];
    bytes[..4].copy_from_slice(&count.to_le_bytes());
    for i in 0..count {
        let pos = (4 * i + 4) as usize;
        bytes[pos..pos + 4].copy_from_slice(&(64 + 4 * i).to_le_bytes());
        bytes.extend([254, 0, 254, 1]);
    }
    bytes
}

#[test]
fn late_binary_padding_outside_crop() {
    let mut bytes = frame(1);
    bytes[67] = 2;
    let mut out = [77; 3];
    assert!(MsbFirst
        .decode_gray_region_into(&bytes, (3, 2), 0..2, 0..1, 1, 3, &mut out)
        .is_err());
    assert_eq!(out, [77; 3]);
}

#[test]
fn raw_planes_preserved_on_bad_final_offset() {
    let mut bytes = frame(3);
    bytes[12..16].copy_from_slice(&80u32.to_le_bytes());
    let mut planes = [[77; 3]; 3];
    let mut refs = planes.each_mut().map(|p| &mut p[..]);
    assert!(decode_region_into(&bytes, 3, 2, 0..2, 0..1, 3, &mut refs).is_err());
    assert_eq!(planes, [[77; 3]; 3]);
}

#[test]
fn typed_outputs_preserved_on_last_row_overflow() {
    for order in [MsbFirst, LsbFirst] {
        let broken = |count| {
            let mut bytes = frame(count);
            let last = bytes.len() - 2;
            bytes[last] = 253; // repeat four samples in a three-sample row
            bytes
        };
        let mut gray = [77; 3];
        let mut rgb = [[77; 3]; 3];
        let mut wide = [77; 3];
        let mut color = [[77; 3]; 3];
        assert!(order
            .decode_gray_region_into(&broken(2), (3, 2), 0..2, 0..1, 16, 3, &mut gray)
            .is_err());
        assert!(order
            .decode_rgb_region_into(&broken(6), (3, 2), 0..2, 0..1, 16, 3, &mut rgb)
            .is_err());
        assert!(order
            .decode_gray32_region_into(&broken(4), (3, 2), 0..2, 0..1, 3, &mut wide)
            .is_err());
        assert!(order
            .decode_rgb32_region_into(&broken(12), (3, 2), 0..2, 0..1, 3, &mut color)
            .is_err());
        assert_eq!(
            (gray, rgb, wide, color),
            ([77; 3], [[77; 3]; 3], [77; 3], [[77; 3]; 3])
        );
    }
}
