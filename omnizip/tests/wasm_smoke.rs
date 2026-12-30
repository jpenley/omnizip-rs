//! `wasm32-unknown-unknown` smoke test for #944: the codec paths must not
//! call `Instant::now()` on bare wasm, so Brotli q5/q11 round-trips and
//! `ProgressTracker` construct/update under Node without panicking.
#![cfg(target_arch = "wasm32")]

use omnizip::brotli::BrotliCodec;
use omnizip::codecs::progress::ProgressTracker;
use omnizip::codecs::{Codec, CompressionLevel};
use wasm_bindgen_test::*;

#[wasm_bindgen_test]
fn brotli_q5_q11_round_trip_and_progress_tracker() {
    let codec = BrotliCodec::new();
    let input = b"the quick brown fox jumps over the lazy dog. ".repeat(200);
    for quality in [5u8, 11u8] {
        let compressed = codec
            .compress(&input, CompressionLevel::new(quality))
            .expect("brotli compress");
        let decoded = codec
            .decompress(&compressed, input.len() as u32)
            .expect("brotli decompress");
        assert_eq!(decoded, input, "quality {quality}");
    }

    let mut tracker = ProgressTracker::new(input.len() as u64);
    tracker.update(1024);
    let (done, total, rate, eta) = tracker.snapshot();
    assert_eq!((done, total), (1024, input.len() as u64));
    assert!(rate.is_none() || rate.is_some_and(|r| r >= 0.0));
    assert!(eta.is_none() || eta.is_some_and(|e| e >= 0.0));
    let _ = tracker.elapsed();
}
