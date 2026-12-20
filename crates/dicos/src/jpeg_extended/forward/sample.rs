//! Form a centered DCT block from one full-resolution component.
pub(super) fn block(
    plane: &[u16],
    (width, height): (usize, usize),
    (sx, sy): (usize, usize),
    (left, top): (usize, usize),
    smoothing: u8,
    center: i32,
) -> [i32; 64] {
    let at = |x: usize, y: usize| i32::from(plane[y.min(height - 1) * width + x.min(width - 1)]);
    let strength = i32::from(smoothing);
    let area = (sx * sy) as i32;
    std::array::from_fn(|i| {
        let col = left + i % 8;
        let row = top + i / 8;
        let x = col * sx;
        // With smoothing, cjpeg keeps filtering replicated source rows.
        // Otherwise it replicates the last completed output row.
        let y = if smoothing == 0 {
            row.min((height - 1) / sy) * sy
        } else {
            row * sy
        };
        let mut sum = 0;
        for dy in 0..sy {
            for dx in 0..sx {
                sum += at(x + dx, y + dy);
            }
        }
        let value = if smoothing != 0 && sx == sy && sx <= 2 {
            // The outer ring contributes once for each adjacent member
            // of the box. Corners always touch only one member.
            let (l, r) = (x.saturating_sub(1), x + sx);
            let (t, b) = (y.saturating_sub(1), y + sy);
            let mut ring = at(l, t) + at(r, t) + at(l, b) + at(r, b);
            for j in 0..sx {
                ring += sx as i32 * (at(l, y + j) + at(r, y + j) + at(x + j, t) + at(x + j, b));
            }
            let weight = if sx == 1 {
                1024 - 8 * strength
            } else {
                1024 - 5 * strength
            };
            (sum * weight + ring * strength + 512 * area) / (1024 * area)
        } else {
            // Alternate ties for 2:1 horizontal and 2:2 box filters.
            let bias = if sx == 2 && sy <= 2 {
                area / 2 - 1 + (col & 1) as i32
            } else {
                area / 2
            };
            (sum + bias) / area
        };
        value - center
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_edge_extension() {
        let line = [0, 1, 0, 1, 9];
        for sy in [1, 2] {
            let data = block(&line, (5, 1), (2, sy), (0, 0), 0, 0);
            assert!(data
                .chunks_exact(8)
                .all(|row| row == [0, 1, 9, 9, 9, 9, 9, 9]));
        }
        let data = block(&[0, 0, 8, 8], (2, 2), (2, 2), (0, 0), 0, 0);
        assert_eq!(data, [4; 64]);
    }

    #[test]
    fn smooth_impulse_and_constant() {
        let mut plane = [0; 36];
        plane[14] = 1024;
        let full = block(&plane, (6, 6), (1, 1), (0, 0), 100, 0);
        assert_eq!((full[18], full[19], full[27]), (224, 100, 100));
        let half = block(&plane, (6, 6), (2, 2), (0, 0), 100, 0);
        assert_eq!((half[9], half[1], half[0]), (131, 50, 25));
        for ratio in [(1, 1), (2, 2), (4, 2), (2, 4), (1, 4)] {
            assert_eq!(block(&[4095], (1, 1), ratio, (0, 0), 100, 2048), [2047; 64]);
        }
    }
}
