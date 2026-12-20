//! T.870 D.2. A packed symbol is its rank among previously seen errors,
//! followed by the unseen errors in their original order. A Fenwick tree
//! avoids shifting up to 65,536 entries whenever an error is first seen.
use crate::CodecError;
use std::collections::BTreeSet;

// The extra RANGE symbol is never needed for an even alphabet with
// Golomb completion, except when RItype=1 is subtracted after packing.
pub(crate) fn max_symbol(range: i32, complete: bool) -> i32 {
    range - i32::from(complete && range % 2 == 0)
}

pub(crate) struct Packing {
    values: BTreeSet<i32>,
    seen: Vec<bool>,
    counts: Vec<usize>,
    used: usize,
}

impl Packing {
    pub fn new(range: i32) -> Self {
        let mut state = Self {
            values: BTreeSet::new(),
            seen: vec![false; range as usize + 1],
            counts: vec![0; range as usize + 2],
            used: 0,
        };
        state.record(0, 0);
        state
    }

    pub fn correct(&self, median: i32, prediction: i32) -> i32 {
        if prediction < median {
            self.values
                .range(prediction..)
                .next()
                .copied()
                .unwrap_or(median)
        } else {
            // Zero is present from initialization.
            *self.values.range(..=prediction).next_back().unwrap()
        }
    }

    pub fn record(&mut self, sample: i32, symbol: u32) {
        self.values.insert(sample);
        if !std::mem::replace(&mut self.seen[symbol as usize], true) {
            self.used += 1;
            let mut i = symbol as usize + 1;
            while i < self.counts.len() {
                self.counts[i] += 1;
                i += i & i.wrapping_neg();
            }
        }
    }

    fn below(&self, mut i: usize) -> usize {
        if i == self.seen.len() {
            return self.used;
        }
        let mut before = 0;
        while i != 0 {
            before += self.counts[i];
            i &= i - 1;
        }
        before
    }

    // When NEARRUN differs from NEAR the same set of observed symbols
    // is ranked within the current alphabet (T.870 D.1.2).
    #[cfg(feature = "encode")]
    pub fn pack(&self, symbol: u32, range: i32) -> u32 {
        let before = self.below(symbol as usize);
        if self.seen[symbol as usize] {
            before as u32
        } else {
            (self.below(range as usize + 1) + symbol as usize - before) as u32
        }
    }

    pub fn unpack(&self, packed: u32, range: i32) -> Result<u32, CodecError> {
        let mut rank = packed as usize;
        if rank > range as usize {
            return Err(CodecError::InvalidData("invalid packed symbol".into()));
        }
        let used = self.below(range as usize + 1);
        let unseen = rank >= used;
        if unseen {
            rank -= used;
        }
        let mut i = 0;
        let mut step = self.seen.len().next_power_of_two();
        while step != 0 {
            if let Some(&count) = self.counts.get(i + step) {
                let n = if unseen { step - count } else { count };
                if n <= rank {
                    rank -= n;
                    i += step;
                }
            }
            step >>= 1;
        }
        Ok(i as u32)
    }
}
