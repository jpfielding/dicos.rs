//! Two-pass palette selection using the libjpeg 5:6:5 RGB histogram.
use crate::{img::RgbImage, CodecError};

struct Bin {
    center: [u16; 3],
    count: u16,
}

struct Cluster<'a> {
    bins: &'a mut [Bin],
    volume: u32,
    axis: usize,
    midpoint: u16,
}

impl<'a> Cluster<'a> {
    fn new(bins: &'a mut [Bin]) -> Self {
        let mut low = bins[0].center;
        let mut high = low;
        for bin in &bins[1..] {
            for c in 0..3 {
                low[c] = low[c].min(bin.center[c]);
                high[c] = high[c].max(bin.center[c]);
            }
        }
        let spans: [u32; 3] = std::array::from_fn(|c| u32::from(high[c] - low[c]) * [2, 3, 1][c]);
        // max_by_key takes the last tie, so green wins over red, then blue.
        let axis = [2, 0, 1].into_iter().max_by_key(|&c| spans[c]).unwrap();
        Self {
            bins,
            volume: spans.iter().map(|&s| s * s).sum(),
            axis,
            midpoint: (low[axis] + high[axis]) / 2,
        }
    }

    fn split(self) -> (Self, Self) {
        let upper = |b: &Bin| b.center[self.axis] > self.midpoint;
        self.bins.sort_unstable_by_key(upper);
        let mid = self.bins.partition_point(|b| !upper(b));
        let (left, right) = self.bins.split_at_mut(mid);
        (Self::new(left), Self::new(right))
    }

    fn mean(&self) -> [u16; 3] {
        let mut sum = [0u64; 3];
        let mut total = 0;
        for bin in self.bins.iter() {
            let count = u64::from(bin.count);
            total += count;
            for (s, v) in sum.iter_mut().zip(bin.center) {
                *s += count * u64::from(v);
            }
        }
        sum.map(|s| ((s + total / 2) / total) as u16)
    }
}

pub(super) fn select(
    image: &RgbImage,
    bits: u8,
    colors: usize,
) -> Result<Vec<[u16; 3]>, CodecError> {
    if !matches!(bits, 8 | 12) || !(8..=1usize << bits).contains(&colors) || image.data().is_empty()
    {
        return Err(CodecError::InvalidData(
            "invalid two-pass JPEG palette parameters".into(),
        ));
    }
    let shifts = [bits - 5, bits - 6, bits - 5];
    let mut counts = vec![0u16; 1 << 16];
    for &[r, g, b] in image.data() {
        if (r | g | b) >> bits != 0 {
            return Err(CodecError::InvalidData(
                "JPEG sample exceeds precision".into(),
            ));
        }
        let index = ((r >> shifts[0]) << 11) | ((g >> shifts[1]) << 5) | (b >> shifts[2]);
        let count = &mut counts[usize::from(index)];
        *count = count.saturating_add(1);
    }
    let mut bins: Vec<_> = counts
        .into_iter()
        .enumerate()
        .filter(|&(_, count)| count != 0)
        .map(|(i, count)| {
            let code = i as u16;
            let rgb = [code >> 11, (code >> 5) & 63, code & 31];
            let center = std::array::from_fn(|c| (2 * rgb[c] + 1) << (shifts[c] - 1));
            Bin { center, count }
        })
        .collect();
    let mut groups = vec![Cluster::new(&mut bins)];
    while groups.len() < colors {
        // First balance distinct occupied bins, then reduce weighted spread.
        let population = groups.len() * 2 <= colors;
        let Some((i, _)) = groups
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, g)| g.volume > 0)
            .max_by_key(|(_, g)| {
                if population {
                    g.bins.len()
                } else {
                    g.volume as usize
                }
            })
        else {
            break;
        };
        let (left, right) = groups.swap_remove(i).split();
        groups.push(left);
        let last = groups.len() - 1;
        groups.swap(i, last);
        groups.push(right);
    }
    Ok(groups.iter().map(Cluster::mean).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_and_precision() {
        for bits in [8, 12] {
            let max = (1 << bits) - 1;
            let image = RgbImage::from_data(3, 1, vec![[max; 3], [0; 3], [1; 3]]).unwrap();
            let half = [4, 2, 4].map(|v| v << (bits - 8));
            assert_eq!(
                select(&image, bits, 8).unwrap(),
                [half, half.map(|v| max + 1 - v)]
            );
            assert!(select(&image, bits, 7).is_err());
            assert!(select(&image, bits, (1 << bits) + 1).is_err());
        }
    }

    #[test]
    fn green_breaks_ties_and_counts_weight_the_mean() {
        let mut bins = [
            Bin {
                center: [4, 2, 4],
                count: 3,
            },
            Bin {
                center: [28, 18, 52],
                count: 1,
            },
        ];
        let group = Cluster::new(&mut bins);
        assert_eq!(group.axis, 1);
        assert_eq!(group.mean(), [10, 6, 16]);
    }
}
