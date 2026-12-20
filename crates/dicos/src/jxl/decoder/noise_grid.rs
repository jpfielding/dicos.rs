//! JPEG XL synthetic noise, in layer coordinates after frame upsampling.
use super::{super::invalid, CodecError, LIMIT};

pub(super) fn generate(
    header: &jxl_oxide::FrameHeader,
    visible: usize,
    hidden: usize,
) -> Result<[Vec<f32>; 3], CodecError> {
    grids(
        header.width as usize,
        header.height as usize,
        header.group_dim() as usize,
        (visible as u64) << 32 | hidden as u32 as u64,
    )
}

fn grids(w: usize, h: usize, group: usize, frame: u64) -> Result<[Vec<f32>; 3], CodecError> {
    let len = w.checked_mul(h).ok_or_else(invalid)?;
    // One reusable scratch plane in addition to the three returned planes.
    if len == 0 || group == 0 || len > LIMIT / size_of::<[f32; 4]>() {
        return Err(invalid());
    }
    let mut planes = std::array::from_fn(|_| vec![0.; len]);
    for y in (0..h).step_by(group) {
        for x in (0..w).step_by(group) {
            let mut lanes = seeds(frame, (x as u64) << 32 | y as u64);
            // The stream continues between channels. Each row consumes
            // whole batches of 16, even at a partial right edge.
            for plane in &mut planes {
                for line in plane[y * w..].chunks_exact_mut(w).take(group) {
                    for chunk in line[x..w.min(x + group)].chunks_mut(16) {
                        for (i, state) in lanes.iter_mut().enumerate() {
                            let [a, b] = *state;
                            let t = a ^ (a << 23);
                            *state = [b, t ^ (t >> 18) ^ b ^ (b >> 5)];
                            let bits = a.wrapping_add(b);
                            for j in 0..2 {
                                if let Some(sample) = chunk.get_mut(2 * i + j) {
                                    let word = (bits >> (32 * j)) as u32;
                                    *sample = f32::from_bits(0x3f800000 | (word >> 9));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // Convolve across group boundaries. Reflect only at the layer edges.
    let mut scratch = vec![0.; len];
    for plane in &mut planes {
        for (y, row) in scratch.chunks_exact_mut(w).enumerate() {
            let lines = window(y, h).map(|i| &plane[i * w..][..w]);
            for (x, out) in row.iter_mut().enumerate() {
                let cols = window(x, w);
                let mut sum = 0.;
                for line in lines {
                    for col in cols {
                        sum += line[col] * 0.16;
                    }
                }
                *out = sum - lines[2][x] * 4.;
            }
        }
        std::mem::swap(plane, &mut scratch);
    }
    Ok(planes)
}

fn window(i: usize, n: usize) -> [usize; 5] {
    if n == 1 {
        return [0; 5];
    }
    std::array::from_fn(|k| match i + k {
        0 => 1,
        1 => 0,
        j if j >= n + 2 => 2 * n + 1 - j,
        j => j - 2,
    })
}

// SplitMix64 initializes the eight parallel xor-shift streams.
fn seeds(frame: u64, origin: u64) -> [[u64; 2]; 8] {
    let mut pair = [frame, origin].map(|v| v.wrapping_add(0x9e3779b97f4a7c15));
    std::array::from_fn(|_| {
        pair = pair.map(|v| {
            let v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            let v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
            v ^ (v >> 31)
        });
        pair
    })
}

#[test]
fn reflected_noise_edges_and_budget() {
    assert_eq!(window(0, 1), [0; 5]);
    assert_eq!(window(1, 2), [0, 0, 1, 1, 0]);
    assert_eq!(window(4, 5), [2, 3, 4, 4, 3]);
    assert!(grids(usize::MAX, 2, 128, 0).is_err());
    assert!(grids(LIMIT / 16 + 1, 1, 128, 0).is_err());
    for (w, h) in [(1, 1), (1, 129), (129, 1), (129, 129)] {
        let noise = grids(w, h, 128, 1 << 32).unwrap();
        for plane in noise {
            assert_eq!(plane.len(), w * h);
            // Reflected filtering has zero DC response.
            assert!(
                plane.iter().copied().map(f64::from).sum::<f64>().abs() < 2e-5 * (w * h) as f64
            );
        }
    }
}

#[test]
fn noise_batch_and_channel_order() {
    // jxl-render 0.12.4 RNG, frame counters (3, 2), two batches per row.
    let planes = grids(17, 3, 128, (3 << 32) | 2).unwrap();
    let expected = [
        [1.7362604, -0.11922264, -0.09107447],
        [0.75004625, 1.5198755, 1.55439],
        [0.42052746, 0.0036916733, 1.5320096],
    ];
    for (plane, values) in planes.iter().zip(expected) {
        for (x, value) in [0, 7, 16].into_iter().zip(values) {
            assert!((plane[17 + x] - value).abs() < 1e-5);
        }
    }
}
