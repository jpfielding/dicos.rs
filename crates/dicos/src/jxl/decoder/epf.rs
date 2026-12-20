//! JPEG XL Modular edge-preserving filter on the unoriented color planes.
use super::*;
use jxl_frame::filter::EpfParams;

// Horizontal and vertical displacement from the current sample. Pass zero
// additionally considers the outer ring of the radius-two diamond.
const NEIGHBORS: [(i32, i32); 12] = [
    (0, -1),
    (0, 1),
    (-1, 0),
    (1, 0),
    (0, -2),
    (0, 2),
    (-2, 0),
    (2, 0),
    (-1, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
];

fn neighborhood(pos: usize, size: usize) -> [usize; 7] {
    std::array::from_fn(|i| {
        let phase = (pos as i32 + i as i32 - 3).rem_euclid(2 * size as i32) as usize;
        phase.min(2 * size - 1 - phase)
    })
}

pub(super) fn apply(planes: &mut [Image<f32>], params: &EpfParams) -> Result<(), CodecError> {
    let invalid = super::super::invalid;
    let [first, _, _] = planes else {
        return Err(invalid());
    };
    let (w, h) = (first.width() as usize, first.height() as usize);
    let sigma = params.sigma_for_modular;
    if w == 0
        || h == 0
        || w > LIMIT / size_of::<[f32; 3]>() / h
        || planes
            .iter()
            .any(|p| (p.width() as usize, p.height() as usize) != (w, h))
        || !(1..=3).contains(&params.iters)
        || !sigma.is_finite()
        || sigma <= 0.
    {
        return Err(invalid());
    }
    if sigma < 0.3 {
        return Ok(());
    }
    // Each pass needs at most the next three input rows. Delay writing
    // results until no subsequent neighborhood can read the original row.
    let rows = h.min(if params.iters == 3 { 4 } else { 3 });
    let mut scratch = vec![[0.; 3]; w * rows];
    for pass in 0..=2 {
        if (pass == 0 && params.iters < 3) || (pass == 2 && params.iters == 1) {
            continue;
        }
        let scale = match pass {
            0 => params.sigma.pass0_sigma_scale,
            1 => 1.,
            _ => params.sigma.pass2_sigma_scale,
        };
        let inverse = -1.171_572_9 / sigma;
        let normal = 1.65 * scale;
        let border = normal * params.sigma.border_sad_mul;
        let neighbors = &NEIGHBORS[..if pass == 0 { 12 } else { 4 }];
        let cross = &NEIGHBORS[..if pass == 2 { 0 } else { 4 }];
        let radius = 3 - pass;
        for y in 0..h + radius {
            if y < h {
                let ys = neighborhood(y, h).map(|row| row * w);
                for x in 0..w {
                    let xs = neighborhood(x, w);
                    let at = |dx: i32, dy: i32| ys[(3 + dy) as usize] + xs[(3 + dx) as usize];
                    let slope = inverse
                        * if matches!(x % 8, 0 | 7) || matches!(y % 8, 0 | 7) {
                            border
                        } else {
                            normal
                        };
                    let mut sum: [f32; 3] = std::array::from_fn(|c| planes[c].data()[y * w + x]);
                    let mut total = 1.;
                    for &(dx, dy) in neighbors {
                        let other = at(dx, dy);
                        let mut distance = 0.;
                        for (plane, scale) in planes.iter().zip(params.channel_scale) {
                            let data = plane.data();
                            let mut sad = (data[other] - data[y * w + x]).abs();
                            for &(u, v) in cross {
                                sad += (data[at(dx + u, dy + v)] - data[at(u, v)]).abs();
                            }
                            distance = sad.mul_add(scale, distance);
                        }
                        let weight = distance.mul_add(slope, 1.).max(0.);
                        total += weight;
                        for (value, plane) in sum.iter_mut().zip(planes.iter()) {
                            *value = plane.data()[other].mul_add(weight, *value);
                        }
                    }
                    scratch[y % rows * w + x] = sum.map(|v| v * total.recip());
                }
            }
            if let Some(row) = y.checked_sub(radius) {
                let offset = row % rows * w;
                for (c, plane) in planes.iter_mut().enumerate() {
                    for (dst, src) in plane.data_mut()[row * w..][..w]
                        .iter_mut()
                        .zip(&scratch[offset..])
                    {
                        *dst = src[c];
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_axis_mirrors_the_boundary() {
        let params = EpfParams {
            iters: 1,
            channel_scale: [0.; 3],
            ..Default::default()
        };
        for (w, h) in [(1, 5), (5, 1)] {
            let mut planes = vec![Image::from_data(w, h, vec![1., 0., 0., 0., 1.]).unwrap(); 3];
            apply(&mut planes, &params).unwrap();
            for p in planes {
                assert_eq!(p.data(), [0.8, 0.2, 0., 0.2, 0.8]);
            }
        }
    }

    #[test]
    fn small_sigma_bypasses_all_passes() {
        let mut planes = vec![Image::from_data(2, 1, vec![0., 0.001]).unwrap(); 3];
        let params = EpfParams {
            iters: 3,
            sigma_for_modular: 0.25,
            ..Default::default()
        };
        apply(&mut planes, &params).unwrap();
        assert_eq!(planes[0].data(), [0., 0.001]);
    }
}
