//! LZMA max-ratio encode throughput bench (omnizip-rs #902).
//!
//! Measures the XZ/LZMA max-ratio create path — `LzmaCodec` at its
//! `default_max_ratio_level()` (9) — plus the LimniFS max-ratio option
//! set from #890 (optimal parser, `nice_match` 64, lc 4, pb 0,
//! `greedy_match_len` 64, `skip_insert_stride` 2, 32 MiB dictionary,
//! chain 32), and prints throughput, ratio, packed size and an FNV-1a
//! digest of the output (so encoder output changes are visible across
//! runs).
//!
//! Usage: `cargo run --release -p omnizip-bench --example lzma_maxratio_bench [file]`
//! With no file argument a deterministic 4 MiB synthetic text corpus
//! is used.

use std::time::Instant;

use omnizip::codecs::{Codec, CompressionLevel};
use omnizip::lzma::encoder::xz::xz_compress_with_options;
use omnizip::lzma::{LzmaCodec, LzmaOptions};

fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Deterministic synthetic text corpus (structurally similar to source
/// or log data: repeated keys, counters, mixed ASCII).
fn synthetic(n: usize) -> Vec<u8> {
    let words = [
        "compression",
        "stream",
        "encoder",
        "decoder",
        "dictionary",
        "match",
        "literal",
        "length",
        "distance",
        "probability",
        "table",
        "block",
        "header",
        "footer",
        "checksum",
        "buffer",
        "window",
        "position",
        "symbol",
        "range",
        "coder",
        "model",
        "context",
        "state",
    ];
    let mut out = Vec::with_capacity(n + 128);
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut i = 0u64;
    while out.len() < n {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let w1 = words[(x >> 33) as usize % words.len()];
        let w2 = words[(x >> 41) as usize % words.len()];
        let line = format!(
            "record {i:07} {w1} {w2} value={} flags={:#06x} delta={}\n",
            (x >> 17) % 1_000_000,
            (x >> 7) & 0xFFFF,
            i.wrapping_mul(31) % 1000
        );
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out.truncate(n);
    out
}

fn bench(label: &str, input: &[u8], rounds: usize, mut run: impl FnMut() -> Vec<u8>) {
    let mut best = f64::INFINITY;
    let mut out = Vec::new();
    for _ in 0..rounds {
        let t = Instant::now();
        out = run();
        let secs = t.elapsed().as_secs_f64();
        best = best.min(secs);
    }
    let mib_s = (input.len() as f64 / (1024.0 * 1024.0)) / best.max(1e-9);
    println!(
        "{label}: {:.3} MiB/s (best {:.3} s for {} bytes), packed {} ({:.4}), fnv {:#018x}",
        mib_s,
        best,
        input.len(),
        out.len(),
        out.len() as f64 / input.len().max(1) as f64,
        fnv1a(&out)
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let input = if let Some(path) = args.first() {
        std::fs::read(path).expect("read input")
    } else {
        synthetic(4 * 1024 * 1024)
    };
    let rounds: usize = std::env::var("ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    println!(
        "input: {} bytes ({} MiB), rounds {rounds}",
        input.len(),
        input.len() as f64 / (1024.0 * 1024.0)
    );

    let codec = LzmaCodec::new();
    let l9 = CompressionLevel::new(codec.default_max_ratio_level());
    bench("lzma-level9 (LzmaCodec max-ratio)", &input, rounds, || {
        codec.compress(&input, l9).expect("compress")
    });

    let limnifs = LzmaOptions {
        use_optimal_parser: true,
        nice_match: 64,
        lc: 4,
        pb: 0,
        greedy_match_len: 64,
        skip_insert_stride: 2,
        dict_size: 32 << 20,
        max_chain_length: 32,
        ..LzmaOptions::default()
    };
    bench(
        "limnifs-max-ratio (xz_compress_with_options)",
        &input,
        rounds,
        || xz_compress_with_options(&input, &limnifs).expect("compress"),
    );
}
