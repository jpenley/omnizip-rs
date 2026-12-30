//! Monotonic clock helper for diagnostic timers and progress reporting.
//!
//! `std::time::Instant::now()` panics on `wasm32-unknown-unknown` ("time
//! not implemented on this platform"). Every codec timer and the progress
//! tracker are diagnostic only, so on that target [`Clock`] is inert and
//! reports zero elapsed time; native targets keep `Instant` semantics.

use std::time::Duration;

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use std::time::Instant;

/// A start timestamp usable in compiled codec paths on every target.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clock {
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    start: Instant,
}

impl Clock {
    /// Start a timer from now (a disabled timer on bare wasm).
    #[inline]
    #[must_use]
    pub(crate) fn now() -> Self {
        #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
        {
            Self {
                start: Instant::now(),
            }
        }
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        {
            Self {}
        }
    }

    /// Time elapsed since this clock was created (zero on bare wasm).
    #[inline]
    #[must_use]
    pub(crate) fn elapsed(&self) -> Duration {
        #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
        {
            self.start.elapsed()
        }
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        {
            let _ = self;
            Duration::ZERO
        }
    }

    /// Time elapsed since `earlier` (zero on bare wasm).
    #[inline]
    #[must_use]
    #[allow(dead_code)]
    pub(crate) fn duration_since(&self, earlier: Self) -> Duration {
        #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
        {
            self.start.duration_since(earlier.start)
        }
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        {
            let _ = (self, earlier);
            Duration::ZERO
        }
    }
}
