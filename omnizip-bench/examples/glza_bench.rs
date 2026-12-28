//! GLZA encoder throughput benchmark (omnizip-rs #901).
//!
//! Reports grammar rule count, grammar-build time, wire-encode time, end
//! to end compress/decompress throughput and ratio on a 32 KiB and a 1 MiB
//! corpus. Usage:
//!
//! ```text
//! cargo run --release -p omnizip-bench --example glza_bench
//! cargo run --release -p omnizip-bench --example glza_bench -- text
//! ```
//!
//! Corpus kinds: `text` (word-salad), `dna`, `random` (incompressible
//! LCG bytes), `repetitive` (repeated HTML), `zeros`.

use std::time::Instant;

use omnizip::glza::{compress, decompress, Grammar};

fn lcg(seed: u64, len: usize) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        s = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        out.push((s >> 33) as u8);
    }
    out
}

fn text_corpus(len: usize) -> Vec<u8> {
    const WORDS: [&[u8]; 24] = [
        b"the ",
        b"quick ",
        b"brown ",
        b"fox ",
        b"jumps ",
        b"over ",
        b"lazy ",
        b"dog ",
        b"archive ",
        b"stream ",
        b"block ",
        b"window ",
        b"entropy ",
        b"grammar ",
        b"rule ",
        b"symbol ",
        b"dictionary ",
        b"context ",
        b"match ",
        b"offset ",
        b"length ",
        b"literal ",
        b"sequence ",
        b"codec ",
    ];
    let mut out = Vec::with_capacity(len);
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    while out.len() < len {
        s = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let pick = ((s >> 33) as usize) % WORDS.len();
        out.extend_from_slice(WORDS[pick]);
        if (s >> 60) == 0 {
            out.extend_from_slice(format!("{} ", (s >> 20) as u32 % 1000).as_bytes());
        }
    }
    out.truncate(len);
    out
}

fn dna_corpus(len: usize) -> Vec<u8> {
    const BASES: [u8; 4] = [b'A', b'C', b'G', b'T'];
    let mut s = 0x1234_5678_9ABC_DEF0u64;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        out.push(BASES[((s >> 33) as usize) & 3]);
    }
    out
}

fn corpus(kind: &str, len: usize) -> Vec<u8> {
    match kind {
        "dna" => dna_corpus(len),
        "random" => lcg(7, len),
        "repetitive" => {
            let pat: &[u8] = b"<html><body>Hello, World!</body></html>";
            let mut out = pat.repeat(len / pat.len() + 1);
            out.truncate(len);
            out
        }
        "zeros" => vec![0u8; len],
        _ => text_corpus(len),
    }
}

fn mib_per_sec(bytes: usize, secs: f64) -> f64 {
    (bytes as f64 / (1024.0 * 1024.0)) / secs.max(f64::EPSILON)
}

fn run(kind: &str, len: usize) {
    let data = corpus(kind, len);

    let t = Instant::now();
    let grammar = Grammar::build(&data);
    let grammar_secs = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let compressed = compress(&data).expect("glza compress");
    let compress_secs = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let back = decompress(&compressed).expect("glza decompress");
    let decompress_secs = t.elapsed().as_secs_f64();
    assert_eq!(back, data, "round-trip mismatch");

    println!(
        "{kind:>10} {:>8} B: rules={:<5} grammar={:>8.3} ms ({:>7.2} MiB/s) \
         compress={:>8.3} ms ({:>7.3} MiB/s) decompress={:>8.3} ms ({:>8.2} MiB/s) \
         size={:<7} ratio={:.4}",
        data.len(),
        grammar.rules.len(),
        grammar_secs * 1e3,
        mib_per_sec(data.len(), grammar_secs),
        compress_secs * 1e3,
        mib_per_sec(data.len(), compress_secs),
        decompress_secs * 1e3,
        mib_per_sec(data.len(), decompress_secs),
        compressed.len(),
        compressed.len() as f64 / data.len().max(1) as f64,
    );
}

fn main() {
    let filter = std::env::args().nth(1);
    for len in [32 * 1024usize, 1024 * 1024] {
        for kind in ["text", "dna", "random", "repetitive", "zeros"] {
            if let Some(f) = &filter {
                if f != kind {
                    continue;
                }
            }
            run(kind, len);
        }
    }
}
