//! Forward and inverse 5/3 and 9/7 wavelet transforms (ITU-T T.800 Annex F).

// ---------------------------------------------------------------------------
// 1-D transforms
// ---------------------------------------------------------------------------

use crate::geometry::Rect;

// Keep the common 16-bit sample pipeline at four bytes per coefficient.
// Wide samples need headroom for both the color transform and lifting.
pub(crate) trait Coefficient: Copy + Default + Into<i64> {
    const MAGNITUDE_BITS: u32;
    fn from_i64(v: i64) -> Self;
}

impl Coefficient for i32 {
    const MAGNITUDE_BITS: u32 = 31;
    fn from_i64(v: i64) -> Self {
        v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }
}

impl Coefficient for i64 {
    const MAGNITUDE_BITS: u32 = 37;
    fn from_i64(v: i64) -> Self {
        v
    }
}

pub fn forward_1d(signal: &mut [i32]) {
    transform_53_line(signal, 1, &mut vec![0; signal.len()], 0, false);
}
pub fn inverse_1d(signal: &mut [i32]) {
    transform_53_line(signal, 1, &mut vec![0; signal.len()], 0, true);
}

// Phase is the parity of the absolute coordinate at this resolution.
// Odd origins start on a high-pass sample. Extend boundaries symmetrically.
pub(crate) fn transform_53_line<T: Coefficient>(
    data: &mut [T],
    stride: usize,
    line: &mut [T],
    phase: usize,
    inverse: bool,
) {
    let n = line.len();
    if n < 2 {
        if n == 1 && phase == 1 {
            data[0] = if inverse {
                T::from_i64(data[0].into() / 2)
            } else {
                T::from_i64(data[0].into().saturating_mul(2))
            };
        }
        return;
    }
    let low = (n + 1 - phase) / 2;
    let packed = |i: usize| if i % 2 == phase { i / 2 } else { low + i / 2 };
    for (i, v) in line.iter_mut().enumerate() {
        *v = data[if inverse { packed(i) } else { i } * stride];
    }
    for high in [!inverse, inverse] {
        for i in (phase ^ usize::from(high)..n).step_by(2) {
            let left = if i == 0 { 1 } else { i - 1 };
            let right = if i + 1 == n { n - 2 } else { i + 1 };
            let sum = line[left].into().saturating_add(line[right].into());
            let delta = if high {
                -(sum >> 1)
            } else {
                sum.saturating_add(2) >> 2
            };
            line[i] =
                T::from_i64(
                    line[i]
                        .into()
                        .saturating_add(if inverse { -delta } else { delta }),
                );
        }
    }
    for (i, &v) in line.iter().enumerate() {
        data[if inverse { i } else { packed(i) } * stride] = v;
    }
}

// Legacy 1-D transforms (truncating division)
// ---------------------------------------------------------------------------
//
// The 1.0.0 raw-DWT pipeline (still wired through `encode`/`decode` via
// `forward_multi_level`/`inverse_multi_level`) used truncating integer
// division (`/2`, `/4`), which rounds toward zero rather than flooring. The
// checked-in legacy fixtures pin those exact bytes, so the legacy multi-level
// entry points MUST keep using these functions verbatim. Do not "fix" them.

/// Legacy forward 1-D 5/3 transform (truncating division). Frozen for byte
/// compatibility with 1.0.0 codestreams -- see `tests/legacy_fixtures.rs`.
#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
fn legacy_forward_1d(signal: &mut [i32]) {
    let n = signal.len();
    if n < 2 {
        return;
    }

    let half = n.div_ceil(2);
    let num_high = n - half;

    let mut low = vec![0i32; half];
    let mut high = vec![0i32; num_high];

    for i in 0..half {
        low[i] = signal[2 * i];
    }
    for i in 0..num_high {
        high[i] = signal[2 * i + 1];
    }

    for i in 0..num_high {
        let left = low[i];
        let right = if i + 1 < half { low[i + 1] } else { left };
        high[i] -= (left + right) / 2;
    }

    for i in 0..half {
        let left = if i > 0 {
            high[i - 1]
        } else if !high.is_empty() {
            high[0]
        } else {
            0
        };
        let right = if i < num_high { high[i] } else { left };
        low[i] += (left + right + 2) / 4;
    }

    signal[..half].copy_from_slice(&low);
    signal[half..].copy_from_slice(&high);
}

/// Legacy inverse 1-D 5/3 transform (truncating division). Frozen for byte
/// compatibility with 1.0.0 codestreams -- see `tests/legacy_fixtures.rs`.
#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
fn legacy_inverse_1d(signal: &mut [i32]) {
    let n = signal.len();
    if n < 2 {
        return;
    }

    let half = n.div_ceil(2);
    let num_high = n - half;

    let mut low = vec![0i32; half];
    let mut high = vec![0i32; num_high];

    low.copy_from_slice(&signal[..half]);
    high.copy_from_slice(&signal[half..]);

    for i in 0..half {
        let left = if i > 0 {
            high[i - 1]
        } else if !high.is_empty() {
            high[0]
        } else {
            0
        };
        let right = if i < num_high { high[i] } else { left };
        low[i] -= (left + right + 2) / 4;
    }

    for i in 0..num_high {
        let left = low[i];
        let right = if i + 1 < half { low[i + 1] } else { left };
        high[i] += (left + right) / 2;
    }

    for i in 0..half {
        signal[2 * i] = low[i];
    }
    for i in 0..num_high {
        signal[2 * i + 1] = high[i];
    }
}

// ---------------------------------------------------------------------------
// 2-D transforms (single level)
// ---------------------------------------------------------------------------

/// Forward 2-D 5/3 DWT -- produces LL, HL, LH, HH subbands (in-place).
#[allow(dead_code)] // TODO(t800): single-level 2-D helper, retained for tests
pub fn forward_2d(data: &mut [i32], width: usize, height: usize) {
    if width < 2 || height < 2 {
        return;
    }

    // Transform rows.
    let mut row = vec![0i32; width];
    for y in 0..height {
        let off = y * width;
        row.copy_from_slice(&data[off..off + width]);
        forward_1d(&mut row);
        data[off..off + width].copy_from_slice(&row);
    }

    // Transform columns.
    let mut col = vec![0i32; height];
    for x in 0..width {
        for y in 0..height {
            col[y] = data[y * width + x];
        }
        forward_1d(&mut col);
        for y in 0..height {
            data[y * width + x] = col[y];
        }
    }
}

/// Inverse 2-D 5/3 DWT -- reconstructs from LL, HL, LH, HH subbands (in-place).
#[allow(dead_code)] // TODO(t800): single-level 2-D helper, retained for tests
pub fn inverse_2d(data: &mut [i32], width: usize, height: usize) {
    if width < 2 || height < 2 {
        return;
    }

    // Inverse columns first.
    let mut col = vec![0i32; height];
    for x in 0..width {
        for y in 0..height {
            col[y] = data[y * width + x];
        }
        inverse_1d(&mut col);
        for y in 0..height {
            data[y * width + x] = col[y];
        }
    }

    // Inverse rows.
    let mut row = vec![0i32; width];
    for y in 0..height {
        let off = y * width;
        row.copy_from_slice(&data[off..off + width]);
        inverse_1d(&mut row);
        data[off..off + width].copy_from_slice(&row);
    }
}

// ---------------------------------------------------------------------------
// Multi-level transforms (operates on LL region of previous level)
// ---------------------------------------------------------------------------

/// Forward multi-level 2-D DWT (LEGACY truncating pipeline).
///
/// Each level transforms the LL subband from the previous level.
/// Returns the (width, height) of the final LL subband.
///
/// This is the path wired through `encode`; it uses [`legacy_forward_1d`] and
/// stops early on degenerate sub-regions, matching 1.0.0 byte output. Do not
/// change its behaviour -- use the `*_conformant` entry points for new work.
#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
pub fn forward_multi_level(
    data: &mut [i32],
    width: usize,
    height: usize,
    levels: usize,
) -> (usize, usize) {
    let mut ll_w = width;
    let mut ll_h = height;

    for _ in 0..levels {
        if ll_w < 2 || ll_h < 2 {
            break;
        }
        forward_ll_region(data, width, ll_w, ll_h);
        ll_w = ll_w.div_ceil(2);
        ll_h = ll_h.div_ceil(2);
    }
    (ll_w, ll_h)
}

/// Inverse multi-level 2-D DWT.
///
/// Levels are processed in reverse order, from smallest to largest.
#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
pub fn inverse_multi_level(data: &mut [i32], width: usize, height: usize, levels: usize) {
    // Pre-calculate LL dimensions at each level.
    let mut dims = vec![(0usize, 0usize); levels + 1];
    dims[0] = (width, height);
    for i in 1..=levels {
        dims[i] = (dims[i - 1].0.div_ceil(2), dims[i - 1].1.div_ceil(2));
    }

    // Reconstruct from smallest to largest.
    for level in (0..levels).rev() {
        let (ll_w, ll_h) = dims[level];
        if ll_w < 2 || ll_h < 2 {
            continue;
        }
        inverse_ll_region(data, width, ll_w, ll_h);
    }
}

// ---------------------------------------------------------------------------
// Helpers -- forward/inverse on the LL sub-region
// ---------------------------------------------------------------------------

#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
fn forward_ll_region(data: &mut [i32], stride: usize, width: usize, height: usize) {
    if width < 2 || height < 2 {
        return;
    }

    // Transform rows in the region (legacy truncating 1-D).
    let mut row = vec![0i32; width];
    for y in 0..height {
        let off = y * stride;
        row.copy_from_slice(&data[off..off + width]);
        legacy_forward_1d(&mut row);
        data[off..off + width].copy_from_slice(&row);
    }

    // Transform columns in the region (legacy truncating 1-D).
    let mut col = vec![0i32; height];
    for x in 0..width {
        for y in 0..height {
            col[y] = data[y * stride + x];
        }
        legacy_forward_1d(&mut col);
        for y in 0..height {
            data[y * stride + x] = col[y];
        }
    }
}

#[allow(dead_code)] // frozen legacy (v1.0.0) DWT helper; live only via `legacy` decode
fn inverse_ll_region(data: &mut [i32], stride: usize, width: usize, height: usize) {
    if width < 2 || height < 2 {
        return;
    }

    // Inverse columns first (legacy truncating 1-D).
    let mut col = vec![0i32; height];
    for x in 0..width {
        for y in 0..height {
            col[y] = data[y * stride + x];
        }
        legacy_inverse_1d(&mut col);
        for y in 0..height {
            data[y * stride + x] = col[y];
        }
    }

    // Inverse rows (legacy truncating 1-D).
    let mut row = vec![0i32; width];
    for y in 0..height {
        let off = y * stride;
        row.copy_from_slice(&data[off..off + width]);
        legacy_inverse_1d(&mut row);
        data[off..off + width].copy_from_slice(&row);
    }
}

// ---------------------------------------------------------------------------
// Conformant multi-level transforms (T.800 F.4.8 -- floor lifting)
// ---------------------------------------------------------------------------
//
#[cfg(test)]
pub fn forward_multi_level_conformant(
    data: &mut [i32],
    width: usize,
    height: usize,
    levels: usize,
) -> (usize, usize) {
    let tile = Rect::origin(width as u32, height as u32);
    transform_53(data, tile, levels as u8, false);
    let ll = tile.reduced(levels as u32);
    (ll.width() as usize, ll.height() as usize)
}

#[cfg(test)]
pub fn inverse_multi_level_conformant(
    data: &mut [i32],
    width: usize,
    height: usize,
    levels: usize,
) {
    transform_53(
        data,
        Rect::origin(width as u32, height as u32),
        levels as u8,
        true,
    );
}

pub fn transform_53<T: Coefficient>(data: &mut [T], tile: Rect, levels: u8, inverse: bool) {
    transform_lines(data, tile, levels, inverse, |d, stride, scratch, phase| {
        transform_53_line(d, stride, scratch, phase, inverse)
    });
}

// Forward lifting processes columns then rows. Synthesis reverses both
// the order of levels and the order of axes.
pub(crate) fn transform_lines<T: Copy + Default>(
    data: &mut [T],
    tile: Rect,
    levels: u8,
    inverse: bool,
    mut line: impl FnMut(&mut [T], usize, &mut [T], usize),
) {
    let Ok(()) = try_transform_lines(
        data,
        tile,
        levels,
        inverse,
        |data, stride, scratch, phase| {
            line(data, stride, scratch, phase);
            Ok::<_, std::convert::Infallible>(())
        },
    );
}

pub(crate) fn try_transform_lines<T, U: Copy + Default, E>(
    data: &mut [T],
    tile: Rect,
    levels: u8,
    inverse: bool,
    mut line: impl FnMut(&mut [T], usize, &mut [U], usize) -> Result<(), E>,
) -> Result<(), E> {
    let stride = tile.width() as usize;
    let mut scratch = vec![U::default(); stride.max(tile.height() as usize)];
    for i in 0..levels {
        let region = tile.reduced(if inverse { levels - i - 1 } else { i }.into());
        if region.is_empty() {
            continue;
        }
        let (w, h) = (region.width() as usize, region.height() as usize);
        for rows in [inverse, !inverse] {
            if rows {
                for y in 0..h {
                    line(
                        &mut data[y * stride..],
                        1,
                        &mut scratch[..w],
                        region.x0 as usize % 2,
                    )?;
                }
            } else {
                for x in 0..w {
                    line(
                        &mut data[x..],
                        stride,
                        &mut scratch[..h],
                        region.y0 as usize % 2,
                    )?;
                }
            }
        }
    }
    Ok(())
}

// The same four lifting steps run in reverse order with negated weights
// for analysis. Both directions use the normalized high-pass convention.
const SYNTHESIS_97: [(usize, f32); 4] = [
    (0, -0.443_506_87),
    (1, -0.882_911_1),
    (0, 0.052_980_117),
    (1, 1.586_134_3),
];
const LOW_97: f32 = 1.230_174_1;
const HIGH_97: f32 = 1.625_732_4;

fn lift_97(line: &mut [f32], parity: usize, weight: f32) {
    let n = line.len();
    for i in (parity..n).step_by(2) {
        let left = if i == 0 { 1 } else { i - 1 };
        let right = if i + 1 == n { n - 2 } else { i + 1 };
        line[i] = (line[left] + line[right]).mul_add(weight, line[i]);
    }
}

/// Back-propagate selected output samples through the inverse lifting
/// steps. A selected update needs both its neighbours, including reflected
/// edges. Pack the result just like the coefficient plane at each level.
pub fn forward_mask(data: &mut [bool], tile: Rect, levels: u8, irreversible: bool) {
    transform_lines(data, tile, levels, false, |data, stride, line, phase| {
        let n = line.len();
        if n < 2 {
            return;
        }
        for (i, flag) in line.iter_mut().enumerate() {
            *flag = data[i * stride];
        }
        for parity in [1, 0]
            .into_iter()
            .cycle()
            .take(if irreversible { 4 } else { 2 })
        {
            for i in (parity ^ phase..n).step_by(2) {
                if line[i] {
                    if i > 0 {
                        line[i - 1] = true;
                    }
                    if i + 1 < n {
                        line[i + 1] = true;
                    }
                }
            }
        }
        let low = (n + 1 - phase) / 2;
        for (i, &selected) in line.iter().enumerate() {
            let index = if i % 2 == phase { i / 2 } else { low + i / 2 };
            data[index * stride] = selected;
        }
    });
}

#[cfg(any(feature = "encode", test))]
pub fn forward_97(data: &mut [f32], tile: Rect, levels: u8) {
    transform_lines(data, tile, levels, false, forward_97_line);
}

#[cfg(any(feature = "encode", test))]
pub(crate) fn forward_97_line(data: &mut [f32], stride: usize, line: &mut [f32], phase: usize) {
    if line.len() < 2 {
        return;
    }
    for (i, sample) in line.iter_mut().enumerate() {
        *sample = data[i * stride];
    }
    for (parity, weight) in SYNTHESIS_97.into_iter().rev() {
        lift_97(line, parity ^ phase, -weight);
    }
    let low = (line.len() + 1 - phase) / 2;
    for (i, &sample) in line.iter().enumerate() {
        if i % 2 == phase {
            data[i / 2 * stride] = sample / LOW_97;
        } else {
            data[(low + i / 2) * stride] = sample / HIGH_97;
        }
    }
}

pub fn inverse_97(data: &mut [f32], tile: Rect, levels: u8) {
    transform_lines(data, tile, levels, true, inverse_97_line);
}

pub(crate) fn inverse_97_line(data: &mut [f32], stride: usize, line: &mut [f32], phase: usize) {
    let n = line.len();
    if n < 2 {
        return;
    }
    // Match OpenJPEG's synthesis normalization: the high-pass gain of
    // two is applied here, so the dequantizer uses component precision alone.
    let low = (n + 1 - phase) / 2;
    for (i, v) in line.iter_mut().enumerate() {
        *v = if i % 2 == phase {
            data[(i / 2) * stride] * LOW_97
        } else {
            data[(low + i / 2) * stride] * HIGH_97
        };
    }
    for (parity, weight) in SYNTHESIS_97 {
        lift_97(line, parity ^ phase, weight);
    }
    for (i, &sample) in line.iter().enumerate() {
        data[i * stride] = sample;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_inverse_1d_roundtrip() {
        let original = vec![10, 20, 30, 40, 50, 60, 70, 80];
        let mut data = original.clone();
        forward_1d(&mut data);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_1d_odd_length() {
        let original = vec![5, 15, 25, 35, 45];
        let mut data = original.clone();
        forward_1d(&mut data);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_1d_length_2() {
        let original = vec![100, 200];
        let mut data = original.clone();
        forward_1d(&mut data);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_1d_length_3() {
        let original = vec![7, 13, 42];
        let mut data = original.clone();
        forward_1d(&mut data);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_1d_length_1_noop() {
        let original = vec![42];
        let mut data = original.clone();
        forward_1d(&mut data);
        assert_eq!(data, original);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_2d_roundtrip() {
        let original: Vec<i32> = (0..64).collect();
        let mut data = original.clone();
        forward_2d(&mut data, 8, 8);
        inverse_2d(&mut data, 8, 8);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_2d_non_square() {
        let w = 6;
        let h = 4;
        let original: Vec<i32> = (0..(w * h) as i32).collect();
        let mut data = original.clone();
        forward_2d(&mut data, w, h);
        inverse_2d(&mut data, w, h);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_multi_level_roundtrip() {
        let w = 16;
        let h = 16;
        let original: Vec<i32> = (0..(w * h) as i32).collect();
        let mut data = original.clone();
        let (ll_w, ll_h) = forward_multi_level(&mut data, w, h, 3);
        assert!(ll_w > 0 && ll_h > 0);
        inverse_multi_level(&mut data, w, h, 3);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_multi_level_5_levels() {
        let w = 64;
        let h = 64;
        let original: Vec<i32> = (0..(w * h) as i32).map(|x| x % 256).collect();
        let mut data = original.clone();
        forward_multi_level(&mut data, w, h, 5);
        inverse_multi_level(&mut data, w, h, 5);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_multi_level_odd_dims() {
        let w = 13;
        let h = 11;
        let original: Vec<i32> = (0..(w * h) as i32).collect();
        let mut data = original.clone();
        forward_multi_level(&mut data, w, h, 3);
        inverse_multi_level(&mut data, w, h, 3);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_inverse_multi_level_large_values() {
        let w = 32;
        let h = 32;
        let original: Vec<i32> = (0..(w * h) as i32).map(|x| x * 100 + 5000).collect();
        let mut data = original.clone();
        forward_multi_level(&mut data, w, h, 4);
        inverse_multi_level(&mut data, w, h, 4);
        assert_eq!(data, original);
    }

    #[test]
    fn forward_1d_all_zeros() {
        let mut data = vec![0i32; 8];
        forward_1d(&mut data);
        assert!(data.iter().all(|&x| x == 0));
    }

    #[test]
    fn forward_1d_constant() {
        let mut data = vec![42i32; 8];
        let original = data.clone();
        forward_1d(&mut data);
        inverse_1d(&mut data);
        assert_eq!(data, original);
    }

    // -- Brute-force T.800 F.4.8.2.1 reference --------------------------------

    /// Whole-sample symmetric extension: reflect `i` into `[0, n)`.
    fn mirror(n: isize, i: isize) -> usize {
        if n == 1 {
            return 0;
        }
        let period = 2 * (n - 1);
        let mut k = i.rem_euclid(period);
        if k >= n {
            k = period - k;
        }
        k as usize
    }

    /// Direct (non-lifting-factored) reference of the reversible 5/3 forward
    /// transform, using floor division via `div_euclid`, in the same
    /// deinterleaved `[lows.., highs..]` layout as `forward_1d`.
    fn ref_forward_1d(x: &[i32]) -> Vec<i32> {
        let n = x.len();
        if n < 2 {
            return x.to_vec();
        }
        let half = n.div_ceil(2);
        let num_high = n - half;
        let ni = n as isize;

        // Interleaved output Y.
        let mut y = vec![0i32; n];

        // High-pass: Y[2i+1] = X[2i+1] - floor((X[2i] + X[2i+2]) / 2).
        for i in 0..num_high {
            let idx = 2 * i + 1;
            let a = x[mirror(ni, idx as isize - 1)];
            let b = x[mirror(ni, idx as isize + 1)];
            y[idx] = x[idx] - (a + b).div_euclid(2);
        }

        // Low-pass: Y[2i] = X[2i] + floor((Y[2i-1] + Y[2i+1] + 2) / 4).
        for i in 0..half {
            let idx = 2 * i;
            let a = y[mirror(ni, idx as isize - 1)];
            let b = y[mirror(ni, idx as isize + 1)];
            y[idx] = x[idx] + (a + b + 2).div_euclid(4);
        }

        // Deinterleave into lows then highs.
        let mut out = Vec::with_capacity(n);
        for i in 0..half {
            out.push(y[2 * i]);
        }
        for i in 0..num_high {
            out.push(y[2 * i + 1]);
        }
        out
    }

    fn signed_ramp(n: usize) -> Vec<i32> {
        // Includes negatives and asymmetry so floor != truncation shows up.
        (0..n as i32)
            .map(|i| (i * 7 - 3 * n as i32) * ((i % 3) - 1))
            .collect()
    }

    #[test]
    fn forward_1d_matches_reference_with_negatives() {
        for n in 1..=17usize {
            let x = signed_ramp(n);
            let mut got = x.clone();
            forward_1d(&mut got);
            assert_eq!(got, ref_forward_1d(&x), "forward mismatch at n={n}");
        }
    }

    #[test]
    fn inverse_1d_inverts_reference_with_negatives() {
        for n in 1..=17usize {
            let x = signed_ramp(n);
            // inverse_1d must invert both forward_1d and the reference forward.
            let mut a = x.clone();
            forward_1d(&mut a);
            inverse_1d(&mut a);
            assert_eq!(a, x, "inverse(forward) mismatch at n={n}");

            let mut b = ref_forward_1d(&x);
            inverse_1d(&mut b);
            assert_eq!(b, x, "inverse(ref_forward) mismatch at n={n}");
        }
    }

    #[test]
    fn forward_1d_uses_floor_not_truncation() {
        // Adjacent even (low) samples -1 and -2 sum to -3 (negative, odd), so
        // the predict step's floor `>>1` (= -2) differs from truncation (= -1).
        let x = vec![-1i32, 5, -2];
        let mut floored = x.clone();
        forward_1d(&mut floored);
        assert_eq!(floored, ref_forward_1d(&x));
        // Legacy (truncating) path must differ on this input.
        let mut trunc = x.clone();
        legacy_forward_1d(&mut trunc);
        assert_ne!(
            floored, trunc,
            "floor and truncation must differ on negative-odd sums"
        );
    }

    // -- Conformant multi-level paths ----------------------------------------

    fn conformant_roundtrip(w: usize, h: usize, levels: usize, seed: i32) {
        let original: Vec<i32> = (0..(w * h) as i32)
            .map(|i| (i.wrapping_mul(seed) % 4096) - 2048)
            .collect();
        let mut data = original.clone();
        forward_multi_level_conformant(&mut data, w, h, levels);
        inverse_multi_level_conformant(&mut data, w, h, levels);
        assert_eq!(data, original, "roundtrip failed for {w}x{h} @ {levels}L");
    }

    #[test]
    fn conformant_roundtrip_degenerate_13x7_5_levels() {
        conformant_roundtrip(13, 7, 5, 31);
    }

    #[test]
    fn conformant_roundtrip_1x16() {
        conformant_roundtrip(1, 16, 4, 17);
    }

    #[test]
    fn conformant_roundtrip_16x1() {
        conformant_roundtrip(16, 1, 4, 23);
    }

    #[test]
    fn conformant_roundtrip_1x1_noop() {
        let original = vec![42i32];
        let mut data = original.clone();
        forward_multi_level_conformant(&mut data, 1, 1, 3);
        assert_eq!(data, original, "1x1 forward must be a no-op");
        inverse_multi_level_conformant(&mut data, 1, 1, 3);
        assert_eq!(data, original);
    }

    #[test]
    fn conformant_roundtrip_square_and_odd() {
        conformant_roundtrip(64, 64, 5, 3);
        conformant_roundtrip(17, 13, 3, 5);
        conformant_roundtrip(2, 2, 1, 9);
    }

    #[test]
    fn conformant_transforms_degenerate_region() {
        // A 1x4 column region has a length-4 column that MUST be transformed
        // (the legacy path would stop early and leave it untouched).
        let original = vec![10i32, 20, 30, 40];
        let mut data = original.clone();
        forward_multi_level_conformant(&mut data, 1, 4, 1);
        assert_ne!(data, original, "1x4 column must be transformed");
        inverse_multi_level_conformant(&mut data, 1, 4, 1);
        assert_eq!(data, original);
    }
}
