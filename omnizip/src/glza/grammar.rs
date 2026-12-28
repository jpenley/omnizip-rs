//! Grammar construction.
//!
//! Builds a context-free grammar over the input: repeatedly finds high-gain
//! repeated substrings (via a suffix array + LCP array over the working
//! symbol sequence), promotes them to non-terminal rules, and replaces every
//! non-overlapping occurrence with a reference to that rule.
//!
//! ## Algorithm (batched extraction — omnizip-rs #901)
//!
//! One pass:
//!
//! 1. Build the suffix array of the working sequence (`O(n log n)`
//!    Manber-Myers doubling over symbol codes) and its LCP array (Kasai,
//!    `O(n)`).
//! 2. A monotonic stack turns the LCP array into the per-index run bounds
//!    (`prev_less` / `next_less`), then the scan walks LCP positions left
//!    to right, taking the maximal run of entries `>= lcp[i]` at each
//!    visited position and skipping past it — the same candidate shape
//!    the original greedy extractor saw, now in `O(n)` instead of a
//!    quadratic run re-extension.
//! 3. Candidates are ordered by `(gain desc, symbol length desc, start
//!    asc)`, a total order.
//! 4. The batch takes the top candidate plus every further candidate whose
//!    gain is at least half of it (up to [`RULES_PER_PASS`]), evaluated in
//!    that order against a covered-position map: a candidate's live
//!    occurrences are its suffix-array occurrences that neither overlap
//!    each other (leftmost-first) nor positions already claimed by an
//!    earlier rule of the batch. A candidate joins the batch when its
//!    live gain `(len - 1) * (live occurrences - 1)` still clears the
//!    same half-of-best threshold.
//! 5. After the batch the working sequence is rebuilt in one pass. When
//!    the pass promoted nothing and the candidate list is tiny (<= 8),
//!    the best live candidate is taken anyway so self-overlapping repeats
//!    (all-zero blocks, periodic data) keep collapsing.
//!
//! The build stops when the best candidate's gain falls below
//! [`MIN_GAIN`]: rules below that no longer pay for their definition and
//! symbol-alphabet cost. Batching keeps the number of suffix-array
//! rebuilds at the number of batches rather than the number of rules.
//!
//! ## Correctness
//!
//! Rules are append-only: a new rule's id is always strictly greater than
//! every existing rule id, and its body references only symbols that
//! already exist. This guarantees the grammar is acyclic.
//!
//! ## Determinism
//!
//! The suffix array and LCP array are deterministic, the candidate order is
//! a total order, replacement chooses the leftmost non-overlapping
//! occurrences, and the working sequence is rebuilt in one deterministic
//! scan, so identical inputs produce identical grammars.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

use crate::glza::suffix_array::{build_lcp_array_symbols, build_suffix_array_symbols};

/// One symbol in a grammar production: either a literal byte (0x00–0xFF)
/// or a reference to rule `N` (rule index `N`, 0-based).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Symbol {
    /// A raw byte from the input.
    Byte(u8),
    /// A reference to rule at index `n` in `Grammar::rules`.
    Rule(u16),
}

impl Symbol {
    /// Dense ordering code: bytes `0..=255`, then rule references by id.
    /// Injective, so code equality is symbol equality.
    #[inline]
    #[must_use]
    pub(crate) const fn code(self) -> u32 {
        match self {
            Symbol::Byte(b) => b as u32,
            Symbol::Rule(n) => 256 + n as u32,
        }
    }
}

/// A context-free grammar produced by [`Grammar::build`].
///
/// The grammar has one implicit "start rule" (`start_rule`) plus `rules.len()`
/// explicit non-terminals. To decode, expand `start_rule` by replacing each
/// `Symbol::Rule(n)` with `rules[n]`, recursively.
#[derive(Clone, Debug)]
pub struct Grammar {
    /// The start symbol sequence (the top-level production).
    pub start_rule: Vec<Symbol>,
    /// Rule definitions, indexed by their `Rule(n)` id.
    pub rules: Vec<Vec<Symbol>>,
}

/// Minimum substring length worth extracting to a rule. Below this, the
/// rule-definition overhead exceeds the savings.
const MIN_RULE_LEN: usize = 4;

/// Minimum number of occurrences for a substring to be worth extracting.
const MIN_OCCURRENCES: u32 = 2;

/// Maximum number of rules promoted in one pass (one suffix-array build).
const RULES_PER_PASS: usize = 256;

/// A candidate joins the batch only when its live gain is at least
/// `best_gain / GAIN_DIVISOR`.
const GAIN_DIVISOR: u64 = 2;

/// Stop extracting once the best candidate's gain is below this: its
/// rule definition and extra alphabet symbol cost more than it saves.
const MIN_GAIN: u64 = 16;

/// Candidate cap for the best-live fallback scan in a pass.
const FALLBACK_SCAN: usize = 256;

/// A pass whose candidate list has at most this many entries may fall
/// back to its best live candidate when nothing clears the threshold.
const FALLBACK_CANDIDATES: usize = 8;

/// Hard cap on rule count — the wire format uses u16 rule ids.
const MAX_RULES: usize = u16::MAX as usize;

/// One extraction candidate found in a pass.
struct Candidate {
    /// Estimated bytes saved: `(len - 1) * (occurrences - 1)`.
    gain: u64,
    /// Pattern length in symbols.
    len: usize,
    /// Pattern start in the working sequence at the time of the scan.
    start: usize,
    /// Occurrence suffixes are `sa[occ_lo..occ_hi]`.
    occ_lo: u32,
    occ_hi: u32,
}

impl Grammar {
    /// Build a grammar from `data` by repeatedly extracting the
    /// highest-gain repeated substrings.
    ///
    /// The grammar is guaranteed acyclic and deterministic.
    #[must_use]
    pub fn build(data: &[u8]) -> Self {
        // Working sequence starts as all-byte symbols.
        let mut working: Vec<Symbol> = data.iter().map(|&b| Symbol::Byte(b)).collect();
        let mut rules: Vec<Vec<Symbol>> = Vec::new();

        while rules.len() < MAX_RULES {
            let (candidates, sa) = find_candidates(&working);
            let Some(top) = candidates.first() else {
                break;
            };
            let top_gain = top.gain;
            if top_gain < MIN_GAIN {
                break;
            }
            let threshold = (top_gain / GAIN_DIVISOR).max(1);
            let snapshot = std::mem::take(&mut working);
            let n = snapshot.len();
            // Per-position replacement map: `repl_rule[p] = rid + 1` marks
            // the start of an accepted occurrence of rule `rid` spanning
            // `repl_len[p]` symbols; `covered` marks every claimed symbol.
            let mut covered = vec![0u8; n];
            let mut repl_rule = vec![0u16; n];
            let mut repl_len = vec![0u16; n];
            let mut pos_buf: Vec<u32> = Vec::new();
            let mut live: Vec<u32> = Vec::new();
            let mut added = 0usize;
            let mut best_live: Option<(u64, usize)> = None;
            let mut best_live_pos: Vec<u32> = Vec::new();

            for (ci, cand) in candidates.iter().enumerate() {
                if rules.len() >= MAX_RULES || added >= RULES_PER_PASS {
                    break;
                }
                if added > 0 && cand.gain < threshold {
                    break;
                }
                if added == 0 && ci >= FALLBACK_SCAN && best_live.is_some() {
                    break;
                }
                pos_buf.clear();
                pos_buf.extend_from_slice(&sa[cand.occ_lo as usize..cand.occ_hi as usize]);
                pos_buf.sort_unstable();
                pos_buf.dedup();
                live.clear();
                let mut end = 0usize;
                for &p in &pos_buf {
                    let p = p as usize;
                    // Leftmost non-overlapping, and clear of earlier rules.
                    if p < end || p + cand.len > n {
                        continue;
                    }
                    if covered[p..p + cand.len].iter().any(|&c| c != 0) {
                        continue;
                    }
                    live.push(p as u32);
                    end = p + cand.len;
                }
                if live.len() < MIN_OCCURRENCES as usize {
                    continue;
                }
                let live_gain = (cand.len as u64 - 1) * (live.len() as u64 - 1);
                if live_gain >= threshold {
                    let rid = rules.len() as u16;
                    for &p in &live {
                        let p = p as usize;
                        repl_rule[p] = rid + 1;
                        repl_len[p] = cand.len as u16;
                        for c in &mut covered[p..p + cand.len] {
                            *c = 1;
                        }
                    }
                    rules.push(snapshot[cand.start..cand.start + cand.len].to_vec());
                    added += 1;
                } else if best_live.map_or(true, |(g, _)| live_gain > g) {
                    best_live = Some((live_gain, ci));
                    best_live_pos.clear();
                    best_live_pos.extend_from_slice(&live);
                }
            }
            if added == 0 && candidates.len() <= FALLBACK_CANDIDATES {
                // Self-overlapping repeats (all-zero blocks, periodic data)
                // can leave the whole candidate list below the snapshot
                // threshold; the list is tiny then and the best live
                // candidate is still worth a rule.
                if let Some((_, ci)) = best_live {
                    let cand = &candidates[ci];
                    let rid = rules.len() as u16;
                    for &p in &best_live_pos {
                        let p = p as usize;
                        repl_rule[p] = rid + 1;
                        repl_len[p] = cand.len as u16;
                    }
                    rules.push(snapshot[cand.start..cand.start + cand.len].to_vec());
                    added = 1;
                }
            }
            if added == 0 {
                working = snapshot;
                break;
            }
            let mut new_seq: Vec<Symbol> = Vec::with_capacity(n);
            let mut i = 0usize;
            while i < n {
                let r = repl_rule[i];
                if r != 0 {
                    new_seq.push(Symbol::Rule(r - 1));
                    i += repl_len[i] as usize;
                } else {
                    new_seq.push(snapshot[i]);
                    i += 1;
                }
            }
            working = new_seq;
        }

        Self {
            start_rule: working,
            rules,
        }
    }

    /// Total symbol count across all productions (used by encode).
    #[must_use]
    pub fn symbol_count(&self) -> usize {
        self.start_rule.len() + self.rules.iter().map(Vec::len).sum::<usize>()
    }
}

/// Find the highest-gain repeated substrings of `seq`, ordered by
/// `(gain desc, len desc, start asc)`.
///
/// For every LCP position `i` with `L = lcp[i] >= MIN_RULE_LEN`, a monotonic
/// stack gives `prev_less[i]` (nearest LCP entry left of `i` strictly below
/// `L`, or 0) and `next_less[i]` (nearest right of `i`, or `n`). The
/// suffixes sharing that prefix are `sa[prev_less[i]] ..= sa[next_less[i]-1]`
/// — `next_less[i] - prev_less[i]` of them — and the pattern starts at
/// `sa[prev_less[i]]`.
fn find_candidates(seq: &[Symbol]) -> (Vec<Candidate>, Vec<u32>) {
    if seq.len() < MIN_RULE_LEN * 2 {
        return (Vec::new(), Vec::new());
    }

    let sa = build_suffix_array_symbols(seq);
    let lcp = build_lcp_array_symbols(seq, &sa);
    let n = sa.len();

    // prev_less[i]: nearest LCP index left of i with a strictly smaller
    // value (or 0); next_less[i]: nearest right one (or n).
    let mut prev_less = vec![0usize; n];
    let mut next_less = vec![n; n];
    let mut stack: Vec<usize> = Vec::new();
    for i in 1..n {
        while let Some(&top) = stack.last() {
            if lcp[top] >= lcp[i] {
                stack.pop();
                next_less[top] = i;
            } else {
                break;
            }
        }
        prev_less[i] = stack.last().copied().unwrap_or(0);
        stack.push(i);
    }

    // Visit LCP positions left to right: take the maximal run of entries
    // >= lcp[i] at each visited position, then skip past the run. The
    // suffixes sharing that prefix are `sa[prev_less[i]..next_less[i]]`
    // and the pattern starts at `sa[prev_less[i]]`.
    let mut out: Vec<Candidate> = Vec::new();
    let mut i = 1usize;
    while i < n {
        let len = lcp[i] as usize;
        if len < MIN_RULE_LEN {
            i += 1;
            continue;
        }
        let count = next_less[i] - prev_less[i];
        let start = sa[prev_less[i]] as usize;
        if count >= MIN_OCCURRENCES as usize {
            let gain = (len - 1) as u64 * (count - 1) as u64;
            if gain > 0 {
                out.push(Candidate {
                    gain,
                    len,
                    start,
                    occ_lo: prev_less[i] as u32,
                    occ_hi: next_less[i] as u32,
                });
            }
        }
        i = next_less[i];
    }

    out.sort_unstable_by(|a, b| {
        b.gain
            .cmp(&a.gain)
            .then(b.len.cmp(&a.len))
            .then(a.start.cmp(&b.start))
    });
    (out, sa)
}

#[cfg(test)]
#[allow(clippy::len_zero)]
mod tests {
    use super::*;

    #[test]
    fn no_rules_for_unique_data() {
        // Every byte distinct — no repeated substring of length >= 4.
        let data: Vec<u8> = (0..200u8).collect();
        let g = Grammar::build(&data);
        assert_eq!(g.rules.len(), 0, "no rules expected for unique data");
        // Start rule is just the bytes.
        assert_eq!(g.start_rule.len(), data.len());
    }

    #[test]
    fn extracts_rule_for_repeated_pattern() {
        // "abcd" repeated 5 times should yield at least one rule.
        let mut data = Vec::new();
        for _ in 0..5 {
            data.extend_from_slice(b"abcd");
        }
        let g = Grammar::build(&data);
        assert!(g.rules.len() >= 1, "expected at least one rule");
    }

    #[test]
    fn very_repetitive_input() {
        let data = vec![0x41u8; 10_000];
        let g = Grammar::build(&data);
        // Should extract rules and collapse the start rule dramatically.
        assert!(g.start_rule.len() < data.len(), "start rule should shrink");
    }

    #[test]
    fn grammar_is_acyclic() {
        // A grammar that references itself (directly or transitively) would
        // cause infinite expansion. Verify this never happens.
        let data = b"abcdabcdabcdabcd efgh efgh efgh efgh".to_vec();
        let g = Grammar::build(&data);
        assert_acyclic(&g);
    }

    fn assert_acyclic(g: &Grammar) {
        // For each rule, do a DFS over its references. A rule may only
        // reference rules with strictly smaller ids (this is the
        // append-only invariant the builder maintains).
        for (id, body) in g.rules.iter().enumerate() {
            for s in body {
                if let Symbol::Rule(ref_id) = s {
                    assert!(
                        (*ref_id as usize) < id,
                        "rule {id} references rule {ref_id} which is not strictly smaller — cycle risk"
                    );
                }
            }
        }
        // The start rule may reference any rule.
    }

    #[test]
    fn determinism() {
        let data = b"the quick brown fox the quick brown fox the quick brown fox".to_vec();
        let a = Grammar::build(&data);
        let b = Grammar::build(&data);
        assert_eq!(a.start_rule, b.start_rule);
        assert_eq!(a.rules, b.rules);
    }

    #[test]
    fn periodic_and_random_inputs_stay_acyclic() {
        let periodic: Vec<u8> = b"abcabcabd".iter().cycle().take(4_000).copied().collect();
        let mut random = Vec::with_capacity(4_000);
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..4_000 {
            s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            random.push((s >> 33) as u8);
        }
        for data in [periodic, random] {
            let g = Grammar::build(&data);
            let h = Grammar::build(&data);
            assert_acyclic(&g);
            assert_eq!(g.start_rule, h.start_rule);
            assert_eq!(g.rules, h.rules);
        }
    }

    #[test]
    fn pathological_zero_block_is_bounded() {
        // 32 KiB of one byte: the previous per-entry run extension was
        // quadratic here. A batched pass must collapse it in a handful of
        // passes (tiny grammar, few rules).
        let data = vec![0u8; 32 * 1024];
        let g = Grammar::build(&data);
        assert!(g.rules.len() < 64, "rules: {}", g.rules.len());
        assert!(g.start_rule.len() < 256, "start: {}", g.start_rule.len());
        assert_acyclic(&g);
    }
}
