#![cfg(feature = "lzma")]
//! Warm-start (preset dictionary) LZMA / LZMA2 / XZ regression tests
//! (omnizip-rs #902).
//!
//! Covers the seeded match finder wiring end to end:
//!
//! - seeded LZMA2 round trips on both the lazy and optimal parser paths,
//!   including chunk splitting with a prefix;
//! - the first seeded chunk is a reset-level-2 chunk (new properties,
//!   dictionary carried) exactly like liblzma's LZMA2 encoder emits
//!   with `preset_dict`; cold streams stay reset-level-3;
//! - decoding with the same preset dictionary reproduces the input, and
//!   a seeded stream cannot be decoded without the prefix;
//! - cold-vs-warm determinism (same bytes on every run) and the
//!   byte-for-byte identity of the empty-prefix path with the cold path;
//! - pathological prefixes (huge, all-zero, periodic) stay bounded —
//!   only the last `dict_size` bytes are used;
//! - reference interop: a raw LZMA2 stream produced by liblzma's raw
//!   encoder with `preset_dict` (pinned hex, generated with the xz
//!   5.8.4 library) decodes with our `decode_lzma2_stream_with_prefix`.
//!
//! The `.xz` container has no on-wire field for a preset dictionary, so
//! warmed `.xz` streams are decoded with the same prefix through
//! `xz_decompress_with_prefix` — verified against `xz -d` only for the
//! cold (empty-prefix) streams, where the container is standard.
#![forbid(unsafe_code)]

use omnizip::codecs::{Codec, CompressionLevel};
use omnizip::lzma::encoder::lzma2::{
    encode_lzma2_stream_with_options, encode_lzma2_stream_with_prefix,
    encode_lzma2_stream_with_prefix_fast,
};
use omnizip::lzma::encoder::xz::{
    xz_compress_with_options_and_prefix, xz_compress_with_options_and_prefix_fast,
};
use omnizip::lzma::lzma2::{decode_lzma2_stream_with_dict, decode_lzma2_stream_with_prefix};
use omnizip::lzma::{xz_compress_with_options, xz_decompress_with_prefix, LzmaCodec, LzmaOptions};

fn sample_text(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n);
    let mut i = 0u64;
    while out.len() < n {
        let line = format!(
            "record {i:05}: the quick brown fox jumps over the lazy dog; \
             payload={} region={}\n",
            i.wrapping_mul(2654435761) % 100_000,
            (i * 7 + 3) % 97
        );
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out.truncate(n);
    out
}

fn optimal_opts(nice_match: u32) -> LzmaOptions {
    LzmaOptions {
        use_optimal_parser: true,
        nice_match,
        dict_size: 1 << 22,
        ..LzmaOptions::default()
    }
}

fn lazy_opts() -> LzmaOptions {
    LzmaOptions {
        dict_size: 1 << 22,
        ..LzmaOptions::default()
    }
}

#[test]
fn seeded_lzma2_round_trips_both_parsers() {
    let prefix = sample_text(24_000);
    let mut data = prefix[12_000..24_000].to_vec(); // near-duplicate of the prefix tail
    data.extend_from_slice(b"\nDIVERGENT TAIL: new material that is not in the prefix.\n");
    data.extend_from_slice(&sample_text(5_000));

    for (name, opts) in [
        ("lazy", lazy_opts()),
        ("optimal", optimal_opts(64)),
        ("optimal-deep", optimal_opts(273)),
    ] {
        let stream = encode_lzma2_stream_with_prefix(&data, &opts, &prefix)
            .unwrap_or_else(|e| panic!("{name}: encode: {e}"));
        // First chunk: reset level 2 (new props, dict carried) for a
        // seeded stream.
        assert_eq!(
            (stream[0] >> 5) & 3,
            2,
            "{name}: seeded first chunk must be reset-level 2 (control {:#04X})",
            stream[0]
        );
        let (out, consumed) = decode_lzma2_stream_with_prefix(&stream, opts.dict_size, &prefix)
            .unwrap_or_else(|e| panic!("{name}: decode: {e}"));
        assert_eq!(out, data, "{name}: round trip");
        assert_eq!(consumed, stream.len(), "{name}: consumed");

        // Deterministic: identical bytes on a second encode.
        assert_eq!(
            stream,
            encode_lzma2_stream_with_prefix(&data, &opts, &prefix).expect("encode again"),
            "{name}: seeded encode is not deterministic"
        );

        // Cold-vs-warm: the cold stream must be a different (and
        // here, larger) stream, and still decodes cold.
        let cold = encode_lzma2_stream_with_options(&data, &opts).expect("cold encode");
        assert_eq!(
            (cold[0] >> 5) & 3,
            3,
            "{name}: cold first chunk is reset-level 3"
        );
        let (cold_out, _) =
            decode_lzma2_stream_with_dict(&cold, opts.dict_size).expect("cold decode");
        assert_eq!(cold_out, data, "{name}: cold round trip");
        assert!(
            stream.len() < cold.len(),
            "{name}: warm stream {} should beat cold {} on near-duplicate data",
            stream.len(),
            cold.len()
        );

        // A seeded stream needs the prefix: decoding without it must
        // fail (the first chunk is reset level 2, not a dict reset).
        assert!(
            decode_lzma2_stream_with_dict(&stream, opts.dict_size).is_err(),
            "{name}: seeded stream decoded without its prefix"
        );
    }
}

#[test]
fn empty_prefix_is_identical_to_the_cold_path() {
    let data = sample_text(30_000);
    for opts in [lazy_opts(), optimal_opts(64)] {
        let cold = encode_lzma2_stream_with_options(&data, &opts).expect("cold");
        let prefixed = encode_lzma2_stream_with_prefix(&data, &opts, &[]).expect("empty prefix");
        assert_eq!(cold, prefixed);
    }
    // Empty input with a prefix is the bare end marker.
    let empty = encode_lzma2_stream_with_prefix(&[], &lazy_opts(), b"some prefix").expect("empty");
    assert_eq!(empty, vec![0x00]);
    let (out, _) = decode_lzma2_stream_with_prefix(&empty, 1 << 20, b"some prefix").expect("dec");
    assert!(out.is_empty());
}

#[test]
fn seeded_lzma2_chunk_boundaries_carry_the_prefix_dictionary() {
    // > 2 MiB of zeros plus a seeded head: several LZMA2 chunks, all
    // referencing the prefix and earlier chunks (dictionary carry).
    let prefix = sample_text(8_000);
    let mut data = prefix[4_000..8_000].to_vec();
    data.resize(2_200_000, b'z');
    data.extend_from_slice(&prefix[..2_000]);
    let opts = lazy_opts();
    let stream = encode_lzma2_stream_with_prefix(&data, &opts, &prefix).expect("encode");
    // Count chunk headers: more than one compressed chunk.
    let mut cursor = 0usize;
    let mut chunks = 0usize;
    while stream[cursor] != 0 {
        let control = stream[cursor];
        if control <= 2 {
            let size =
                usize::from(u16::from_be_bytes([stream[cursor + 1], stream[cursor + 2]])) + 1;
            cursor += 3 + size;
        } else {
            let reset = (control >> 5) & 3;
            let csize =
                usize::from(u16::from_be_bytes([stream[cursor + 3], stream[cursor + 4]])) + 1;
            cursor += if reset >= 2 { 6 } else { 5 } + csize;
        }
        chunks += 1;
    }
    assert!(chunks > 1, "expected multiple chunks, got {chunks}");
    let (out, _) = decode_lzma2_stream_with_prefix(&stream, opts.dict_size, &prefix).expect("dec");
    assert_eq!(out, data);
}

#[test]
fn seeded_xz_round_trip_and_level_api() {
    let prefix = sample_text(40_000);
    let mut data = prefix[20_000..40_000].to_vec();
    data.extend_from_slice(&sample_text(9_000));

    // Raw options API, single block and forced multi-block.
    for block_size in [0u32, 8192] {
        let opts = LzmaOptions {
            use_optimal_parser: true,
            nice_match: 32,
            dict_size: 1 << 20,
            block_size,
            ..LzmaOptions::default()
        };
        let stream = xz_compress_with_options_and_prefix(&data, &opts, &prefix).expect("xz");
        let back = xz_decompress_with_prefix(&stream, &prefix).expect("xz decode");
        assert_eq!(back, data, "block_size {block_size}");
        // Deterministic.
        assert_eq!(
            stream,
            xz_compress_with_options_and_prefix(&data, &opts, &prefix).expect("xz again")
        );
        // Cold decode of a warmed stream cannot know the prefix.
        assert!(omnizip::lzma::xz_decompress(&stream).is_err());
    }

    // Empty prefix xz output is a standard stream (decodes cold).
    let opts = LzmaOptions {
        use_optimal_parser: true,
        nice_match: 32,
        dict_size: 1 << 20,
        ..LzmaOptions::default()
    };
    let warm_empty = xz_compress_with_options_and_prefix(&data, &opts, &[]).expect("xz");
    let cold = xz_compress_with_options(&data, &opts).expect("cold xz");
    assert_eq!(warm_empty, cold);
    assert_eq!(
        omnizip::lzma::xz_decompress(&cold).expect("cold xz decode"),
        data
    );

    // Level API: `LzmaCodec::compress_with_prefix` / `decompress_with_prefix`.
    let codec = LzmaCodec::new();
    for level in [1u8, 3, 6, 9] {
        let lv = CompressionLevel::new(level);
        let stream = codec
            .compress_with_prefix(&data, lv, &prefix)
            .unwrap_or_else(|e| panic!("level {level}: {e}"));
        let back = codec
            .decompress_with_prefix(&stream, data.len() as u32, &prefix)
            .unwrap_or_else(|e| panic!("level {level}: decode: {e}"));
        assert_eq!(back, data, "level {level}");
        assert_eq!(
            stream,
            codec
                .compress_with_prefix(&data, lv, &prefix)
                .expect("again"),
            "level {level}: deterministic"
        );
        // Wrong expected length is reported.
        let err = codec
            .decompress_with_prefix(&stream, data.len() as u32 + 1, &prefix)
            .expect_err("length mismatch");
        assert!(
            matches!(err, omnizip::codecs::OmnizipError::LengthMismatch { .. }),
            "level {level}: unexpected error {err:?}"
        );
        // Cold capability still works and is a different output.
        let cold = codec.compress(&data, lv).expect("cold");
        let cold_back = codec
            .decompress(&cold, data.len() as u32)
            .expect("cold decode");
        assert_eq!(cold_back, data);
    }
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[test]
fn exact_prefix_mode_output_is_byte_identical_to_legacy() {
    // Pinned against the pre-#946 implementation for both stride 1
    // and stride 2: the exact API must not change output bytes.
    let prefix = sample_text(40_000);
    let mut data = prefix[20_000..40_000].to_vec();
    data.extend_from_slice(b"\nDIVERGENT TAIL for the fast warm-start path.\n");
    data.extend_from_slice(&sample_text(6_000));
    for (stride, expected_len, expected_hash) in [
        (1u32, 164usize, 0x3841_5ff1_425e_145fu64),
        (2u32, 164usize, 0x7fbe_10d4_713a_71f9u64),
    ] {
        let opts = LzmaOptions {
            use_optimal_parser: true,
            nice_match: 64,
            lc: 4,
            pb: 0,
            greedy_match_len: 64,
            skip_insert_stride: stride,
            max_chain_length: 32,
            dict_size: 1 << 22,
            ..LzmaOptions::default()
        };
        let out = xz_compress_with_options_and_prefix(&data, &opts, &prefix).expect("exact xz");
        assert_eq!(out.len(), expected_len, "stride {stride}: size changed");
        assert_eq!(
            fnv1a(&out),
            expected_hash,
            "stride {stride}: warm output bytes changed"
        );
    }
}

#[test]
fn fast_prefix_mode_round_trips_and_is_deterministic() {
    // Opt-in fast warm-start: sparse prefix priming changes the bytes
    // but must stay deterministic and decodable with the same prefix.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let prefix: Vec<u8> = (0..40_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    // Repeat three prefix windows anchored at unsampled offsets: the
    // exact mode finds them from position 0, the sparse fast mode can
    // only enter them at a stride-aligned offset inside each window.
    let mut data = prefix[13..613].to_vec();
    data.extend_from_slice(&prefix[5_000..5_500]);
    data.extend_from_slice(&prefix[20_000..20_300]);
    let opts = LzmaOptions {
        use_optimal_parser: true,
        nice_match: 64,
        lc: 4,
        pb: 0,
        greedy_match_len: 64,
        skip_insert_stride: 2,
        max_chain_length: 32,
        dict_size: 1 << 22,
        ..LzmaOptions::default()
    };

    // Raw LZMA2 fast path.
    let raw = encode_lzma2_stream_with_prefix_fast(&data, &opts, &prefix).expect("raw fast");
    let (back, consumed) =
        decode_lzma2_stream_with_prefix(&raw, opts.dict_size, &prefix).expect("raw fast decode");
    assert_eq!(back, data);
    assert_eq!(consumed, raw.len());
    assert_eq!(
        raw,
        encode_lzma2_stream_with_prefix_fast(&data, &opts, &prefix).expect("raw fast again")
    );

    // XZ fast path is deterministic, differs from the exact API on
    // this stride-2 option set, and round-trips through the prefix
    // decoder.
    let exact = xz_compress_with_options_and_prefix(&data, &opts, &prefix).expect("xz exact");
    let fast = xz_compress_with_options_and_prefix_fast(&data, &opts, &prefix).expect("xz fast");
    assert_eq!(
        fast,
        xz_compress_with_options_and_prefix_fast(&data, &opts, &prefix).expect("xz fast again")
    );
    assert_ne!(fast, exact, "fast prefix mode should change the stream");
    assert_eq!(
        xz_decompress_with_prefix(&fast, &prefix).expect("xz fast decode"),
        data
    );

    // Empty prefix is the cold path byte-for-byte.
    let cold = xz_compress_with_options(&data, &opts).expect("cold");
    assert_eq!(
        xz_compress_with_options_and_prefix_fast(&data, &opts, &[]).expect("fast empty"),
        cold
    );

    // Level API fast wrapper.
    let codec = LzmaCodec::new();
    let lv = CompressionLevel::new(9);
    let stream = codec
        .compress_with_prefix_fast(&data, lv, &prefix)
        .expect("level fast");
    assert_eq!(
        codec
            .decompress_with_prefix(&stream, data.len() as u32, &prefix)
            .expect("level fast decode"),
        data
    );
    assert_eq!(
        stream,
        codec
            .compress_with_prefix_fast(&data, lv, &prefix)
            .expect("level fast again")
    );
}

#[test]
fn pathological_prefixes_are_bounded() {
    // Huge all-zero and periodic prefixes with a small dictionary: only
    // the tail is used, so the encode cost does not scale with the
    // prefix and the round trip holds.
    let mut zero_prefix = vec![0u8; 3 * 1024 * 1024];
    zero_prefix.extend_from_slice(b"TAIL-ANCHOR-0123456789");
    let periodic_prefix: Vec<u8> = b"abracadabra "
        .iter()
        .copied()
        .cycle()
        .take(1 << 20)
        .collect();
    let mut data = Vec::new();
    data.extend_from_slice(b"TAIL-ANCHOR-0123456789 and abracadabra repeated ");
    data.extend(std::iter::repeat(b"abracadabra ").take(4000).flatten());

    for (name, prefix) in [("zeros", &zero_prefix), ("periodic", &periodic_prefix)] {
        for opts in [
            LzmaOptions {
                dict_size: 4096,
                ..LzmaOptions::default()
            },
            LzmaOptions {
                use_optimal_parser: true,
                nice_match: 64,
                dict_size: 4096,
                ..LzmaOptions::default()
            },
        ] {
            let stream = encode_lzma2_stream_with_prefix(&data, &opts, prefix)
                .unwrap_or_else(|e| panic!("{name}: encode: {e}"));
            let (out, _) = decode_lzma2_stream_with_prefix(&stream, opts.dict_size, prefix)
                .unwrap_or_else(|e| panic!("{name}: decode: {e}"));
            assert_eq!(out, data, "{name}");
        }
    }
}

#[test]
fn decodes_reference_liblzma_preset_dict_lzma2_stream() {
    // Pinned oracle: liblzma 5.8.4 raw LZMA2 encoder with
    // `lzma_options_lzma.preset_dict` set (lc=3 lp=0 pb=2, dict_size =
    // 1 << 20, preset = b"the quick brown fox jumps over the lazy dog; ").
    // Input: b"the quick brown fox jumps over the lazy dog; again: the
    // quick brown fox jumps over the lazy dog; "
    // Stream generated with a raw LZMA2 filter chain (see
    // docs/ for the harness recipe); it references the preset dictionary
    // in its first match, so decoding requires the prefix.
    let prefix = b"the quick brown fox jumps over the lazy dog; ";
    let data = b"the quick brown fox jumps over the lazy dog; again: \
                 the quick brown fox jumps over the lazy dog; ";
    // Pinned reference stream (regenerated by the harness when the
    // prefix/input change).
    let reference = REFERENCE_LZMA2_PRESET_DICT_STREAM;
    let (out, consumed) =
        decode_lzma2_stream_with_prefix(reference, 1 << 20, prefix).expect("decode reference");
    assert_eq!(out, data, "reference stream decoded to wrong bytes");
    assert_eq!(consumed, reference.len());
}

/// Raw LZMA2 stream from liblzma's raw encoder with `preset_dict`
/// (xz 5.8.4, raw LZMA2 filter, preset level 6, dict_size = 1 MiB,
/// preset = the 45-byte prefix above; 24 bytes: reset-level-2 chunk
/// header, properties, range-coded payload, end marker).
const REFERENCE_LZMA2_PRESET_DICT_STREAM: &[u8] = &[
    0xc0, 0x00, 0x60, 0x00, 0x10, 0x5d, 0x00, 0xb1, 0xb2, 0x88, 0xc2, 0x67, 0x31, 0x22, 0x8b, 0x1e,
    0x69, 0x6b, 0xea, 0x47, 0x1a, 0xa0, 0x00, 0x00,
];
