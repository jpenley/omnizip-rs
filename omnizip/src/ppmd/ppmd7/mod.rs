//! PPMd7 (PPMdH) — the 7-Zip-compatible PPMd7 codec.
//!
//! The codec stream is the 7-Zip `Ppmd7z` format (the 7z `PPMd` method):
//! [`ppmdh`] is a port of 7-Zip's public-domain `C/Ppmd7.c`,
//! `C/Ppmd7Enc.c` and `C/Ppmd7Dec.c` (Igor Pavlov, based on PPMd var. H
//! (2001) by Dmitry Shkarin, public domain), so for the same order and
//! arena size the encoder emits the same bytes as 7-Zip and 7-Zip's
//! decoder reads our streams directly. [`codec`] wraps it in the
//! `PPMD\0` container and exposes the `Codec` trait.
//!
//! The earlier standalone PPM model (context tree with an adaptive escape
//! weight, [`model`] / [`context_tree`] and [`PpmModel`]) is kept as a
//! public API for direct users; the codec no longer uses it.

#![allow(clippy::doc_markdown)]

pub mod codec;
pub mod context_tree;
pub mod model;
pub mod ppmdh;

/// Container magic for PPMd7 streams: `b"PPMD\0"`.
///
/// (PPMd8 uses `b"PPD8\0"` — different magic to keep the two
/// formats distinguishable on the wire.)
pub const PPMD7_MAGIC: &[u8; 5] = b"PPMD\0";

/// Codec id for PPMd7.
pub const PPMD7_CODEC_ID: crate::codecs::CodecId = crate::codecs::CodecId::PPMD7;

/// Errors specific to the PPMd7 codec.
#[derive(Debug)]
pub enum Ppmd7Error {
    /// `max_order` is outside `[2, 16]`.
    InvalidOrder(u8),
    /// The compressed stream's magic prefix is wrong.
    BadMagic,
    /// The compressed stream is truncated or malformed.
    Corrupt(String),
    /// The input is too large to store in the container (u32 limit).
    TooLarge(usize),
}

impl std::fmt::Display for Ppmd7Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOrder(o) => write!(f, "invalid max_order {o} (must be 1..=16)"),
            Self::BadMagic => write!(f, "bad magic (expected b\"PPMD\\0\")"),
            Self::Corrupt(r) => write!(f, "corrupt: {r}"),
            Self::TooLarge(n) => write!(f, "input too large: {n} bytes (max u32)"),
        }
    }
}

impl std::error::Error for Ppmd7Error {}

pub use codec::{
    compress, compress_default, compress_with_budget, decompress, decompress_with_budget,
    Ppmd7Codec, PpmdCompressor, DEFAULT_MAX_ORDER, DEFAULT_MEMORY_BUDGET_BYTES, MAX_ORDER,
    MIN_ORDER,
};
pub use model::PpmModel;
pub use ppmdh::{
    Ppmd7, Ppmd7zRangeDec, Ppmd7zRangeEnc, PPMD7_MAX_MEM_SIZE, PPMD7_MAX_ORDER, PPMD7_MIN_MEM_SIZE,
    PPMD7_MIN_ORDER,
};
// Re-export the shared binary arithmetic coder so callers that
// build their own PpmModel pipelines don't need to reach into
// omnizip::codecs::arith directly.
pub use crate::codecs::arith::{ArithDecoder, ArithEncoder};
