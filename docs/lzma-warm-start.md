# LZMA / LZMA2 / XZ warm-start (preset dictionary) compression

Issue [#902](https://github.com/omnizip/omnizip-rs/issues/902): public seeded
match-finder API, wired into the LZMA2 / XZ level API, plus max-ratio encoder
throughput work with unchanged output bytes.

## API

| Layer | Encode | Decode |
|---|---|---|
| match finder | `HashChainMatchFinder::new_seeded(prefix, data, config)`, `Bt4MatchFinder::new_seeded(prefix, data, dict_size, nice_len, depth)` | — |
| LZMA2 stream | `encode_lzma2_stream_with_prefix(input, options, prefix)` | `decode_lzma2_stream_with_prefix(input, dict_size, prefix)` |
| XZ container | `xz_compress_with_options_and_prefix(input, options, prefix)` | `xz_decompress_with_prefix(input, prefix)` |
| level API | `LzmaCodec::compress_with_prefix(input, level, prefix)` | `LzmaCodec::decompress_with_prefix(input, expected_len, prefix)` |

`LzmaCodec::capabilities().has_static_dictionary` is now `true`.

The semantics follow liblzma's `lzma_options_lzma.preset_dict` /
`preset_dict_size`:

- Only the last `min(prefix.len(), dict_size)` bytes of the prefix take
  part in the match window (the reference tail rule). A longer prefix
  costs nothing beyond that tail.
- Stream positions — which select the `pb` position state and the `lp`
  literal context — count from the start of the kept prefix tail, so the
  decoder needs the same prefix the encoder used.
- It is `encode_initialized = true` behaviour: no forced init literal,
  the first new symbol may be a match or rep whose distance reaches into
  the prefix.
- The first emitted LZMA2 chunk is a **reset-level-2** chunk (new
  properties, no dictionary reset) — what liblzma's LZMA2 encoder emits
  when `need_dictionary_reset` is false. Cold streams stay reset-level-3.
  An empty prefix produces byte-identical output to the cold path.
- The decoder accepts the reference's first-chunk set when seeded:
  reset level 2/3, or uncompressed `0x01`/`0x02` (the `0x01` reset-level-3
  forms discard the preset dictionary, exactly like liblzma's
  `dict_reset`).

### The `.xz` container has no preset-dictionary field

The XZ format cannot signal a preset dictionary (liblzma's own header
says the same: container formats do not allow preset dictionaries when
decoding). A warmed `.xz` stream therefore decodes only with the same
prefix — `xz_decompress_with_prefix` or a raw LZMA2 decode of a block
payload with `preset_dict` set in liblzma. Reference `xz -d` continues to
decode every cold (empty-prefix) stream; that path is unchanged.

Every block of a multi-block `.xz` stream is warm-started with the same
prefix and its first chunk is reset-level-2, so blocks stay independent
and parallel encoding remains byte-identical to sequential encoding. For
filters (BCJ, delta) the prefix is the filter *input* history (post
pre-filter), which is the pre-filter output between blocks.

## Determinism and bounds

- **Determinism**: output is a pure function of `(input, options, prefix)`
  (and level for the level API). No hashing-order or time dependence;
  block-parallel encoding reassembles in input order and is byte-identical
  to sequential encoding — the same invariant as the cold path.
- **Prefix length cap**: `min(prefix.len(), dict_size)` bytes are used;
  the rest of the prefix is ignored and not copied.
- **Memory**: the kept prefix tail plus the input live in one combined
  buffer (the encoder copies the tail once, `O(prefix_tail + input)`); the
  match finder's tables are the same as for the cold path on an input of
  `prefix_tail + input` bytes.
- **Worst-case work**: priming the kept prefix tail into the match finder
  is store-only, one insert per prefix position — the same work the
  normal sequential path pays for those bytes — and the parse then runs
  the unchanged cold-path algorithm over the input. A pathological prefix
  (all zeros, periodic, megabytes long) therefore costs only its kept
  tail and cannot inflate the walk (`pathological_prefixes_are_bounded`
  in `tests/lzma_warm_start.rs`).

## Interop verification (liblzma 5.8.4, raw LZMA2 filter, `preset_dict`)

Both directions were checked against a small C harness built on the
system liblzma raw LZMA2 encoder/decoder with `lzma_options_lzma.preset_dict`
set:

- our encoder output (lazy and optimal paths; 144-byte and 94,477-byte
  inputs, the latter spanning multiple LZMA2 chunks) decodes byte-identically
  with liblzma's raw decoder given the same prefix;
- a liblzma raw-encoder stream with `preset_dict` (xz 5.8.4, raw LZMA2,
  preset level 6, dict_size 1 MiB, 45-byte prefix) decodes with
  `decode_lzma2_stream_with_prefix` — pinned as `REFERENCE_LZMA2_PRESET_DICT_STREAM`
  in `tests/lzma_warm_start.rs`;
- decoding a seeded stream without the prefix fails (first chunk is
  reset-level 2, which a cold decoder rejects).

## Max-ratio throughput

Measured on the Apple M1 Max (10 cores) benchmark host with
`omnizip-bench/examples/lzma_maxratio_bench.rs` on a 6,666,138-byte source
corpus (concatenated `.rs`/`.toml`/`.md` files of the workspace; best of
several runs; the shared host was under heavy background load, so treat
absolute MiB/s as indicative and the deltas as the signal). Two configs:

- `LzmaCodec` at level 9 (`default_max_ratio_level()`): optimal parser,
  dict 64 MiB, `nice_match` 64, depth 48, hash4 16 M slots.
- the LimniFS max-ratio option set from #890: optimal parser, `nice_match`
  64, lc 4, pb 0, `greedy_match_len` 64, `skip_insert_stride` 2, dict
  32 MiB.

| change | level 9 | LimniFS set |
|---|---|---|
| baseline | 3.757 s (1.69 MiB/s) | 3.847 s (1.65 MiB/s) |
| cyclic window sized to the buffer + walk hot-loop locals | 3.108–3.386 s (1.88–2.05 MiB/s) | 2.944–3.153 s (2.02–2.16 MiB/s) |
| tiny (4-byte) input, fixed cost | 64 ms → 8 ms | 36 ms → 8 ms |

Output digest (FNV-1a 64) is byte-identical before and after every change
(level 9 `0xab884cfe221918ae`, LimniFS `0x802619299482930c` on the 6.36 MiB
corpus; exact packed sizes 1,225,024 and 1,223,136 bytes).

### What changed (all output-preserving)

- `Bt4MatchFinder` sizes its cyclic window to `min(dict_pow2, buffer.next_power_of_two())`:
  a buffer shorter than the dictionary can never reference before its own
  start, so no two live positions share a ring slot and every tree link is
  identical — but level 9 no longer allocates and memsets 512 MiB of tree
  slots (plus the 64 MiB hash table) for a 4 MiB input.
- `find` / `tree_walk` / `skip_walk` hoist the backing bytes (the
  `MatchSource` enum lookup), `cyclic_mask`, `cyclic_size`, `pos32` and
  the `son` slice into locals so stores through `son` cannot force field
  reloads per tree step; `skip_walk` uses the same branchless
  lexicographic-direction update as `tree_walk`; `tree_walk` is a const
  generic over recording vs restructure-only so the per-improvement
  `Option` check is folded away; `mf_skip` avoids a per-position stride
  test in the common stride-1 case.

### The algorithmic bound

The remaining cost is the BT4 tree walk: about 54–60 % of encoder samples
(macOS `sample`) are in `Bt4MatchFinder::tree_walk`, ~10 % in its caller
`find`, ~22 % in the inlined optimal-parser helpers, the rest in range
coding. The #890 investigation measured ~7.13 tree-step visits per input
byte; at 64 MiB dictionary the tree's `son` array is 512 MiB (or 8× the
buffer with the window fix) and the walk is a dependent pointer chase
through it — a single chain, ~memory-latency bound.

This is already within ~10 % of C `xz` 5.8.4 in instructions (#890), and
the remaining levers that would move it further are closed to this crate:

- **prefetch / raw pointer access** — forbidden by `#![forbid(unsafe_code)]`;
- **reducing the number of tree steps or the parse search space**
  (`nice_match`, depth, greedy short-circuit, another match finder) —
  changes the produced bytes, which this issue rules out;
- **model-preserving block parallelism** — not possible in standard
  `.xz`: blocks reset the probability models, and a single block's range
  coder is serial. Only `block_size` splitting (already wired and
  deterministic) offers thread parallelism, at a ratio cost.

So the 2× target is not reachable under the byte-identical-output
constraint on this implementation; the measured wins above are
output-preserving (digest-checked) and the bound is recorded here.
