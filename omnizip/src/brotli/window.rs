//! Active Brotli window parameters for the current encode call.
//!
//! The from-spec encoder is built around a fixed 16 MiB (WBITS=24)
//! window. Large-window streams (WBITS 25..=30, RFC 7932 large-window
//! extension) reuse the same encoder code paths with a larger
//! backward-distance limit. The active window is stored per thread
//! and scoped by [`WindowGuard`]: every encoder entry point installs
//! it, and scoped worker threads install their own copy, so concurrent
//! encodes with different windows stay isolated and deterministic.
//! Outside an installed guard (direct helper calls in tests,
//! diagnostics) it defaults to WBITS=24.

use std::cell::Cell;

/// Window bits emitted by the encoder when no explicit window is given.
pub(crate) const DEFAULT_WINDOW_BITS: u8 = 24;

/// Window gap per upstream brotli (`kBrotliWindowGap = 16`): the
/// reserved bytes that disambiguate dictionary references from LZ77
/// back-references.
pub(crate) const WINDOW_GAP: u32 = 16;

#[derive(Clone, Copy)]
struct ActiveWindow {
    bits: u8,
    max_backward_distance: u32,
    large_window: bool,
}

thread_local! {
    static ACTIVE: Cell<ActiveWindow> = const {
        Cell::new(ActiveWindow {
            bits: DEFAULT_WINDOW_BITS,
            max_backward_distance: (1u32 << DEFAULT_WINDOW_BITS) - WINDOW_GAP,
            large_window: false,
        })
    };
}

/// Scoped installation of a window; restores the previous window on drop.
pub(crate) struct WindowGuard {
    prev: ActiveWindow,
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        ACTIVE.with(|c| c.set(self.prev));
    }
}

/// Install `bits` (`24` standard; `25..=30` RFC 7932 large-window
/// extension) as the active window for this thread.
pub(crate) fn enter(bits: u8, large_window: bool) -> WindowGuard {
    let max_backward_distance = ((1u64 << bits) - u64::from(WINDOW_GAP)) as u32;
    let next = ActiveWindow {
        bits,
        max_backward_distance,
        large_window,
    };
    let prev = ACTIVE.with(|c| c.replace(next));
    WindowGuard { prev }
}

/// Active WBITS value.
#[inline]
pub(crate) fn window_bits() -> u8 {
    ACTIVE.with(|c| c.get().bits)
}

/// Active `(1 << WBITS) - 16`.
#[inline]
pub(crate) fn max_backward_distance() -> u32 {
    ACTIVE.with(|c| c.get().max_backward_distance)
}

/// Whether the active frame uses the RFC 7932 large-window extension
/// (WBITS > 24).
#[inline]
pub(crate) fn large_window() -> bool {
    ACTIVE.with(|c| c.get().large_window)
}
