//! The clock's state: what both sides hold of it, in atomics.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::Tempo;

/// One state, held by each side.
pub(super) fn create() -> (Arc<ClockState>, Arc<ClockState>) {
    let state = Arc::new(ClockState::default());
    (Arc::clone(&state), state)
}

/// The one clock, made at `create` and held by both sides for the whole
/// run. It starts stopped, at tick 0, at 120 BPM. Only the control side
/// stores, except that the renderer takes a reset back with a swap.
#[derive(Debug)]
pub(super) struct ClockState {
    running: AtomicBool,
    /// A request to go back to tick 0 at the renderer's next block. Any
    /// number of requests before that block are one reset.
    reset_pending: AtomicBool,
    /// A `Tempo`'s `f64` bits, since no atomic holds a float. The latest
    /// store wins, heard from the renderer's next block.
    tempo: AtomicU64,
}

impl Default for ClockState {
    /// Not derived: a tempo of zero bits is not a `Tempo`.
    fn default() -> Self {
        Self {
            running: AtomicBool::new(false),
            reset_pending: AtomicBool::new(false),
            tempo: AtomicU64::new(120.0_f64.to_bits()),
        }
    }
}

impl ClockState {
    pub(super) fn running(&self) -> bool {
        // Acquire: pairs with `set_running`, so a tempo set before a start
        // is seen with it.
        self.running.load(Ordering::Acquire)
    }

    pub(super) fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::Release);
    }

    pub(super) fn request_reset(&self) {
        // Release: a renderer that takes the reset also sees the pause
        // stored before it.
        self.reset_pending.store(true, Ordering::Release);
    }

    /// Whether a reset was requested since the last call, clearing it in
    /// the same step so a request landing meanwhile is never lost.
    pub(super) fn take_reset(&self) -> bool {
        // Acquire: pairs with `request_reset`.
        self.reset_pending.swap(false, Ordering::Acquire)
    }

    pub(super) fn tempo(&self) -> Tempo {
        // Not through `Tempo::new`: only a `Tempo` is ever stored.
        Tempo(f64::from_bits(self.tempo.load(Ordering::Relaxed)))
    }

    /// In beats per minute, already held to `MIN_BPM` through `MAX_BPM` by
    /// the handle, so `tempo` can rebuild one unchecked.
    pub(super) fn set_tempo(&self, bpm: f64) {
        // Relaxed: nothing else is published with it.
        self.tempo.store(bpm.to_bits(), Ordering::Relaxed);
    }
}
