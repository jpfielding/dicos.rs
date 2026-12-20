//! T.81 Annex K Huffman construction and code length adjustment.
use super::HuffmanDefinition;
use std::{cmp::Reverse, collections::BinaryHeap};

pub(super) fn generate(counts: &[u64; 256]) -> HuffmanDefinition {
    // Use the larger symbol first on ties. The extra symbol 256 takes a
    // longest code, which we remove to reserve the all-ones bit pattern.
    let mut heap = BinaryHeap::new();
    heap.push((Reverse(1u128), 256usize, 256usize));
    let mut symbols = Vec::new();
    for (i, &n) in counts.iter().enumerate() {
        if n > 0 {
            heap.push((Reverse(u128::from(n)), i, i));
            symbols.push(i as u8);
        }
    }
    // An unused destination may still need a valid table definition.
    if symbols.is_empty() {
        heap.push((Reverse(1), 0, 0));
        symbols.push(0);
    }

    // Parents follow both children, so a single reverse pass gives depths.
    let mut children = Vec::with_capacity(symbols.len());
    while heap.len() > 1 {
        let (Reverse(a), representative, left) = heap.pop().unwrap();
        let (Reverse(b), _, right) = heap.pop().unwrap();
        heap.push((Reverse(a + b), representative, 257 + children.len()));
        children.push((left, right));
    }
    let mut depth = [0usize; 513];
    for (i, &(left, right)) in children.iter().enumerate().rev() {
        let length = depth[257 + i] + 1;
        depth[left] = length;
        depth[right] = length;
    }
    symbols.sort_unstable_by_key(|&s| (depth[usize::from(s)], s));

    let mut lengths = [0u16; 257];
    for &d in &depth[..257] {
        if d != 0 {
            lengths[d] += 1;
        }
    }
    // Replace two deepest siblings by their parent and split the closest
    // shorter leaf. This preserves both the leaf count and the Kraft sum.
    for d in (17..=256).rev() {
        while lengths[d] != 0 {
            let short = (1..d - 1).rev().find(|&i| lengths[i] != 0).unwrap();
            lengths[d] -= 2;
            lengths[d - 1] += 1;
            lengths[short] -= 1;
            lengths[short + 1] += 2;
        }
    }
    let last = lengths.iter().rposition(|&n| n != 0).unwrap();
    lengths[last] -= 1;
    HuffmanDefinition {
        counts: std::array::from_fn(|i| u8::try_from(lengths[i + 1]).unwrap()),
        symbols,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(hist: &[u64; 256]) -> HuffmanDefinition {
        let table = generate(hist);
        let mut free = 1u32;
        let mut total = 0;
        for &n in &table.counts {
            free = free * 2 - u32::from(n);
            assert!(free > 0);
            total += usize::from(n);
        }
        assert_eq!(table.symbols.len(), total);
        let mut sorted = table.symbols.clone();
        sorted.sort_unstable();
        assert!(sorted
            .into_iter()
            .eq((0..=255u8).filter(|&s| hist[usize::from(s)] != 0)));
        table
    }

    #[test]
    fn full_alphabet_and_singletons() {
        let full = check(&[u64::MAX; 256]);
        assert_eq!(&full.counts[7..9], &[255, 1]);
        let mut hist = [0; 256];
        hist[255] = 1;
        assert_eq!(check(&hist).counts[0], 1);
        assert_eq!(generate(&[0; 256]).symbols, [0]);
    }

    #[test]
    fn skewed_tree_is_limited_to_sixteen_bits() {
        let mut hist = [0; 256];
        for (i, count) in hist.iter_mut().take(64).enumerate() {
            *count = 1 << i;
        }
        let table = check(&hist);
        assert!(table.counts[15] > 0);
        assert_eq!(table.symbols[0], 63);
    }
}
