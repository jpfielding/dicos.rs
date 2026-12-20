//! JPEG XL centripetal Catmull–Rom paths and unit-distance sampling.
use super::super::invalid;
use crate::CodecError;

#[derive(Clone, Copy)]
struct Point(f32, f32);

impl Point {
    fn at(self, end: Self, t: f32) -> Self {
        Self(self.0 + (end.0 - self.0) * t, self.1 + (end.1 - self.1) * t)
    }

    fn distance(self, other: Self) -> f32 {
        let x = other.0 - self.0;
        let y = other.1 - self.1;
        (x * x + y * y).sqrt()
    }
}

// Sample each span at sixteenths, then carry the unused fraction of
// a pixel between spans. No intermediate tessellated path is allocated.
pub(super) fn samples(
    points: &[(i64, i64)],
    budget: &mut usize,
) -> Result<Vec<(f32, f32, f32)>, CodecError> {
    let limit = (*budget).min(super::LIMIT / size_of::<(f32, f32, f32)>());
    if points.is_empty() || points.len() > limit {
        return Err(invalid());
    }
    let point = |i: usize| Point(points[i].0 as f32, points[i].1 as f32);
    let mut last = point(0);
    let mut output = vec![(last.0, last.1, 1.)];
    let mut residual = 0.;
    for i in 0..points.len() - 1 {
        let (a, b) = (point(i), point(i + 1));
        let left = if i == 0 { a.at(b, -1.) } else { point(i - 1) };
        let right = if i + 2 == points.len() {
            b.at(a, -1.)
        } else {
            point(i + 2)
        };
        let l = left.distance(a).sqrt();
        let m = a.distance(b).sqrt();
        let r = b.distance(right).sqrt();
        if l == 0. || m == 0. || r == 0. {
            return Err(invalid());
        }
        for step in 1..=16 {
            let next = if step == 16 {
                b
            } else {
                let t = l + m * (step as f32 / 16.);
                let u = (t - l) / m;
                let center = a.at(b, u);
                let first = left.at(a, t / l).at(center, t / (l + m));
                let end = center.at(b.at(right, (t - (l + m)) / r), (t - l) / (m + r));
                first.at(end, u)
            };
            let len = last.distance(next);
            let total = residual + len;
            // Reject nonfinite or oversized spans before allocating or iterating.
            if !total.is_finite() || output.len() == limit {
                return Err(invalid());
            }
            if total >= 1. {
                let dx = (next.0 - last.0) / len;
                let dy = (next.1 - last.1) / len;
                let after_first = (residual - 1.) + len;
                let count = 1usize.saturating_add(after_first as usize);
                if count >= limit - output.len() {
                    return Err(invalid());
                }
                output.try_reserve(count + 1).map_err(|_| invalid())?;
                let mut cursor = last;
                for j in 0..count {
                    let distance = if j == 0 { 1. - residual } else { 1. };
                    cursor.0 += dx * distance;
                    cursor.1 += dy * distance;
                    output.push((cursor.0, cursor.1, 1.));
                }
                residual = (after_first - (count - 1) as f32).max(0.);
            } else {
                residual = total;
            }
            last = next;
        }
    }
    if points.len() > 1 {
        output.push((last.0, last.1, residual));
    }
    *budget -= output.len();
    Ok(output)
}

#[test]
fn endpoint_weights_and_shared_limit() {
    let mut budget = 7;
    assert_eq!(samples(&[(1, 2)], &mut budget).unwrap(), [(1., 2., 1.)]);
    let line = samples(&[(0, 0), (4, 0)], &mut budget).unwrap();
    assert_eq!(line.len(), 6);
    assert_eq!(line[3], (3., 0., 1.));
    assert_eq!(line[5], (4., 0., 0.));
    assert_eq!(budget, 0);
    assert!(samples(&[(1, 1)], &mut budget).is_err());
}

#[test]
fn curved_path_and_invalid_points() {
    let path = samples(&[(0, 0), (3, 3), (6, 0)], &mut 16).unwrap();
    assert!(path[2].1 > path[2].0);
    let &(x, y, weight) = path.last().unwrap();
    assert_eq!((x, y), (6., 0.));
    assert!((0.0..1.).contains(&weight));
    for points in [
        &[][..],
        &[(1, 1), (1, 1)],
        &[(i64::MIN, 0), (i64::MAX, 0)],
        &[(0, 0), (20, 0)],
    ] {
        let mut budget = 16;
        assert!(samples(points, &mut budget).is_err());
        assert_eq!(budget, 16);
    }
}
