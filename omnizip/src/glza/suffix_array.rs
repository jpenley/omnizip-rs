//! Suffix array construction.
//!
//! O(n log n) prefix-doubling suffix array with counting-sort (radix)
//! passes over a dense integer code per symbol. Not SA-IS — the doubling
//! sort is simple, correct, and avoids the pathological O(n^2 log n)
//! behaviour a naive suffix comparison sort hits on highly repetitive
//! input (e.g. all-same-byte arrays).
//!
//! The output is `Vec<u32>` of length `seq.len()`, where `sa[i]` is the
//! starting index of the `i`-th lexicographically smallest suffix.
//!
//! ## Determinism
//!
//! The sort is fully deterministic: counting sorts are stable, positions
//! are visited front to back, and ties between equal suffixes are broken
//! by that scan order. Same input always produces the same suffix array.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use crate::glza::grammar::Symbol;

/// Build the suffix array of `data`.
///
/// Returns a `Vec<u32>` with one entry per byte of `data`, holding the start
/// position of the i-th lexicographically smallest suffix.
#[must_use]
pub fn build_suffix_array(data: &[u8]) -> Vec<u32> {
    suffix_array_by(data, |b| u32::from(b))
}

/// Build the suffix array of a grammar symbol sequence (symbol order:
/// bytes `0..=255`, then rule references by rule id).
#[must_use]
pub fn build_suffix_array_symbols(seq: &[Symbol]) -> Vec<u32> {
    suffix_array_by(seq, Symbol::code)
}

/// Prefix-doubling suffix array over `seq`, ordered by `code`.
///
/// Each doubling round sorts the positions by `(rank[i], rank[i + k])`
/// with two stable counting passes, so a round is O(n + classes) and the
/// whole build is O(n log n).
fn suffix_array_by<T: Copy + Eq>(seq: &[T], code: impl Fn(T) -> u32) -> Vec<u32> {
    let n = seq.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0];
    }

    // Initial counting sort by symbol code.
    let mut max_code = 0u32;
    for &s in seq {
        max_code = max_code.max(code(s));
    }
    let alphabet = max_code as usize + 1;
    let mut cnt = vec![0u32; alphabet];
    for &s in seq {
        cnt[code(s) as usize] += 1;
    }
    let mut sum = 0u32;
    for c in &mut cnt {
        let v = *c;
        *c = sum;
        sum += v;
    }
    let mut sa = vec![0u32; n];
    for (i, &s) in seq.iter().enumerate() {
        let c = code(s) as usize;
        sa[cnt[c] as usize] = i as u32;
        cnt[c] += 1;
    }

    // Dense ranks in sorted order (0..classes).
    let mut rank = vec![0u32; n];
    let mut classes = 1u32;
    rank[sa[0] as usize] = 0;
    for i in 1..n {
        if seq[sa[i] as usize] != seq[sa[i - 1] as usize] {
            classes += 1;
        }
        rank[sa[i] as usize] = classes - 1;
    }
    if classes as usize == n {
        return sa;
    }

    let mut new_rank = vec![0u32; n];
    let mut sa2 = vec![0u32; n];
    let mut buckets: Vec<u32> = vec![0u32; classes as usize];
    let mut k = 1usize;
    while k < n && (classes as usize) < n {
        buckets.resize(classes as usize, 0);
        // Manber-Myers step: suffixes sorted by their second half come
        // from the tail positions (second half empty = smallest) plus
        // `sa[i] - k` for every suffix that has a second half.
        let mut p = 0usize;
        let k_u32 = k as u32;
        for x in (n - k)..n {
            sa2[p] = x as u32;
            p += 1;
        }
        for &x in &sa {
            if x >= k_u32 {
                sa2[p] = x - k_u32;
                p += 1;
            }
        }
        // Stable counting sort of sa2 by first-half rank.
        buckets[..classes as usize].fill(0);
        for &x in &sa2 {
            buckets[rank[x as usize] as usize] += 1;
        }
        let mut sum = 0u32;
        for b in &mut buckets[..classes as usize] {
            let v = *b;
            *b = sum;
            sum += v;
        }
        for &x in &sa2 {
            let c = rank[x as usize] as usize;
            sa[buckets[c] as usize] = x;
            buckets[c] += 1;
        }
        // Re-rank by (rank[i], rank[i + k]).
        let second = |i: usize| if i + k < n { rank[i + k] } else { u32::MAX };
        let mut new_classes = 1u32;
        new_rank[sa[0] as usize] = 0;
        for i in 1..n {
            let a = sa[i - 1] as usize;
            let b = sa[i] as usize;
            if rank[a] != rank[b] || second(a) != second(b) {
                new_classes += 1;
            }
            new_rank[b] = new_classes - 1;
        }
        std::mem::swap(&mut rank, &mut new_rank);
        classes = new_classes;
        k <<= 1;
    }
    sa
}

/// Compute the LCP (longest common prefix) array from a suffix array.
///
/// `lcp[i]` is the length of the longest common prefix between the suffixes
/// at `sa[i-1]` and `sa[i]`. `lcp[0]` is defined as 0.
///
/// Uses Kasai's algorithm: O(n).
#[must_use]
pub fn build_lcp_array(data: &[u8], sa: &[u32]) -> Vec<u32> {
    lcp_by(data, sa)
}

/// [`build_lcp_array`] over a grammar symbol sequence.
#[must_use]
pub fn build_lcp_array_symbols(seq: &[Symbol], sa: &[u32]) -> Vec<u32> {
    lcp_by(seq, sa)
}

fn lcp_by<T: Eq>(seq: &[T], sa: &[u32]) -> Vec<u32> {
    let n = seq.len();
    if n == 0 {
        return Vec::new();
    }
    let n_u32 = n as u32;

    // Inverse suffix array: inv[sa[i]] = i.
    let mut inv = vec![0u32; n];
    for (i, &s) in sa.iter().enumerate() {
        inv[s as usize] = i as u32;
    }

    let mut lcp = vec![0u32; n];
    let mut h: u32 = 0;
    for i in 0..n_u32 {
        if inv[i as usize] > 0 {
            let j_idx = sa[(inv[i as usize] - 1) as usize];
            let iu = i as usize;
            let ju = j_idx as usize;
            while iu + (h as usize) < n
                && ju + (h as usize) < n
                && seq[iu + (h as usize)] == seq[ju + (h as usize)]
            {
                h += 1;
            }
            lcp[inv[i as usize] as usize] = h;
            h = h.saturating_sub(1);
        } else {
            h = 0;
        }
    }
    lcp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_suffix_array(data: &[u8]) -> Vec<u32> {
        let mut sa: Vec<u32> = (0..data.len() as u32).collect();
        sa.sort_by(|&a, &b| data[a as usize..].cmp(&data[b as usize..]).then(a.cmp(&b)));
        sa
    }

    #[test]
    fn empty_input() {
        let sa = build_suffix_array(b"");
        assert!(sa.is_empty());
    }

    #[test]
    fn single_byte() {
        let sa = build_suffix_array(b"a");
        assert_eq!(sa, vec![0]);
    }

    #[test]
    fn sorts_banana() {
        // Suffixes of "banana":
        //   0: banana
        //   1: anana
        //   2: nana
        //   3: ana
        //   4: na
        //   5: a
        // Sorted: a(5), ana(3), anana(1), banana(0), na(4), nana(2)
        let sa = build_suffix_array(b"banana");
        assert_eq!(sa, vec![5, 3, 1, 0, 4, 2]);
    }

    #[test]
    fn all_same_byte() {
        let data = vec![0x41u8; 1000];
        let sa = build_suffix_array(&data);
        // All suffixes are equal, so any permutation is valid. We just need
        // every index to appear exactly once.
        let mut sorted = sa.clone();
        sorted.sort_unstable();
        let expected: Vec<u32> = (0..1000).collect();
        assert_eq!(sorted, expected);
    }

    #[test]
    fn lcp_banana() {
        // Sorted:  a(5) ana(3) anana(1) banana(0) na(4) nana(2)
        // LCP[0]=0 (first by convention)
        // LCP[1]=1 (a vs ana)
        // LCP[2]=3 (ana vs anana)
        // LCP[3]=0 (anana vs banana)
        // LCP[4]=0 (banana vs na)
        // LCP[5]=2 (na vs nana)
        let data = b"banana";
        let sa = build_suffix_array(data);
        let lcp = build_lcp_array(data, &sa);
        assert_eq!(lcp, vec![0, 1, 3, 0, 0, 2]);
    }

    #[test]
    fn deterministic_across_calls() {
        let data: Vec<u8> = (0..500).map(|i| (i % 7) as u8).collect();
        let a = build_suffix_array(&data);
        let b = build_suffix_array(&data);
        assert_eq!(a, b);
    }

    #[test]
    fn suffix_array_is_valid() {
        // Property test: the suffix array is a permutation that sorts the
        // suffixes lexicographically.
        let data: Vec<u8> = b"mississippi".to_vec();
        let sa = build_suffix_array(&data);
        assert_eq!(sa.len(), data.len());
        for w in sa.windows(2) {
            let a = &data[w[0] as usize..];
            let b = &data[w[1] as usize..];
            assert!(
                a <= b,
                "suffix array not sorted at pair {:?} {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn matches_naive_sort_on_varied_inputs() {
        let mut inputs: Vec<Vec<u8>> = vec![
            b"abracadabra".to_vec(),
            b"aaaaaaaab".to_vec(),
            b"baaaaaaaa".to_vec(),
            vec![0u8; 300],
            (0..=255u8).cycle().take(600).collect(),
            b"banana".repeat(50),
        ];
        let mut s = 0x1234_5678_9ABC_DEF0u64;
        let mut noise = Vec::with_capacity(400);
        for _ in 0..400 {
            s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            noise.push(((s >> 33) % 5) as u8); // tiny alphabet: many ties
        }
        inputs.push(noise);
        for data in &inputs {
            assert_eq!(build_suffix_array(data), naive_suffix_array(data));
        }
    }

    #[test]
    fn symbol_suffix_array_orders_rules_after_bytes() {
        use crate::glza::grammar::Symbol;
        let seq = vec![
            Symbol::Byte(b'a'),
            Symbol::Rule(0),
            Symbol::Byte(b'a'),
            Symbol::Rule(0),
            Symbol::Rule(1),
            Symbol::Byte(b'a'),
        ];
        let sa = build_suffix_array_symbols(&seq);
        let lcp = build_lcp_array_symbols(&seq, &sa);
        assert_eq!(sa.len(), seq.len());
        // Comparison against a naive sort using the same code order.
        let mut naive: Vec<u32> = (0..seq.len() as u32).collect();
        let tail = |i: usize| seq[i..].iter().map(|s| s.code()).collect::<Vec<u32>>();
        naive.sort_by(|&a, &b| tail(a as usize).cmp(&tail(b as usize)).then(a.cmp(&b)));
        assert_eq!(sa, naive);
        // [Rule(0), Rule(1), Byte('a')] at 3 and [Rule(1), Byte('a')] at 4
        // share only the first symbol; the tail "a, Rule(0), Rule(0), a" etc.
        // Every lcp entry must agree with a direct comparison.
        for i in 1..sa.len() {
            let a = &seq[sa[i - 1] as usize..];
            let b = &seq[sa[i] as usize..];
            let want = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count() as u32;
            assert_eq!(lcp[i], want, "lcp[{i}]");
        }
    }
}
