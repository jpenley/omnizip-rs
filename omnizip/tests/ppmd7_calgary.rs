#![cfg(feature = "ppmd")]
//! PPMd7 Calgary + pathological-input regression (omnizip-rs #897).
//!
//! The codec is the 7-Zip Ppmd7z stream (see [`omnizip::ppmd::ppmd7::ppmdh`]):
//! for the same order and arena size its output is byte-identical to 7-Zip's
//! Ppmd7 encoder, so the ratio is pinned by the exact packed sizes below.
//! Reference sizes on the concatenated 14-file Calgary corpus (3,141,622
//! bytes) were verified against `7zz a -t7z -m0=PPMd:o={4,6} -mx=9` (which
//! reports the same packed sizes: 808507 and 768940).
//!
//! The corpus itself is gitignored: install it with
//! `tests/fixtures/corpora/setup.sh calgary`; when it is absent the test
//! prints a skip note and passes.
#![forbid(unsafe_code)]

use std::time::Instant;

use omnizip::ppmd::ppmd7::{compress, decompress};

const MAGIC: &[u8; 5] = b"PPMD\0";
const HEADER_LEN: usize = 14;

fn calgary_concat() -> Option<Vec<u8>> {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/corpora/calgary");
    let names = std::fs::read_dir(&dir).ok()?;
    let mut files: Vec<std::path::PathBuf> = names
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    if files.len() < 14 {
        return None;
    }
    files.sort();
    let mut out = Vec::new();
    for f in files {
        out.extend_from_slice(&std::fs::read(f).ok()?);
    }
    Some(out)
}

#[test]
fn calgary_ratio_matches_7zip_and_decode_budget_holds() {
    let Some(data) = calgary_concat() else {
        eprintln!(
            "skipping: Calgary corpus not installed (tests/fixtures/corpora/setup.sh calgary)"
        );
        return;
    };
    // The 18-file benchmark corpus adds paper3..paper6; the pinned sizes
    // below are for the 14-file corpus that setup.sh downloads.
    let pinned: [(u8, usize); 2] = [(4, 808_507), (6, 768_940)];
    for (order, stream_len) in pinned {
        let compressed = compress(&data, order).expect("compress");
        assert_eq!(&compressed[..5], MAGIC);
        assert_eq!(compressed[5], order);
        assert_eq!(
            compressed.len(),
            HEADER_LEN + stream_len,
            "order {order}: packed size must match 7-Zip's Ppmd7 ({} bytes stream)",
            compressed.len() - HEADER_LEN
        );

        let t = Instant::now();
        let back = decompress(&compressed, data.len()).expect("decompress");
        let secs = t.elapsed().as_secs_f64();
        assert_eq!(back, data, "order {order}: round trip");
        let mib_s = (data.len() as f64 / (1024.0 * 1024.0)) / secs.max(1e-9);
        eprintln!(
            "ppmd7 calgary order {order}: {} bytes ({:.4}), decode {mib_s:.2} MiB/s",
            compressed.len(),
            compressed.len() as f64 / data.len() as f64
        );
        // Decode throughput budget: the release build must stay at or
        // above 2 MiB/s on Calgary (debug builds are ~20x slower and only
        // report the number).
        if !cfg!(debug_assertions) {
            assert!(
                mib_s >= 2.0,
                "order {order}: decode {mib_s:.2} MiB/s is below the 2 MiB/s budget"
            );
        }
    }
}

#[test]
fn pathological_inputs_round_trip_under_a_tiny_arena() {
    // Tiny arenas force RestartModel resets repeatedly.
    let mut random = Vec::with_capacity(64 * 1024);
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..64 * 1024 {
        s = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        random.push((s >> 33) as u8);
    }
    let cases: [(&str, Vec<u8>); 4] = [
        ("zeros", vec![0u8; 64 * 1024]),
        (
            "periodic",
            b"abcabcabd"
                .iter()
                .cycle()
                .take(64 * 1024)
                .copied()
                .collect(),
        ),
        ("random", random),
        (
            "text",
            b"the quick brown fox jumps over the lazy dog. "
                .iter()
                .cycle()
                .take(64 * 1024)
                .copied()
                .collect(),
        ),
    ];
    for (name, data) in &cases {
        for order in [2u8, 4, 6] {
            let compressed = compress(data, order).unwrap_or_else(|e| panic!("{name}: {e}"));
            let back =
                decompress(&compressed, data.len()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(&back, data, "{name} order {order}");
            assert_eq!(
                compress(data, order).expect("compress"),
                compressed,
                "{name} order {order}: deterministic"
            );
        }
    }
    // Very small arena (16 KiB): the model must still round-trip exactly
    // while restarting many times.
    let data = &cases[3].1;
    for order in [4u8, 6] {
        let compressed =
            omnizip::ppmd::ppmd7::compress_with_budget(data, order, 16 * 1024).expect("compress");
        let back = decompress(&compressed, data.len()).expect("decompress");
        assert_eq!(&back, data, "16 KiB arena order {order}");
    }
}
