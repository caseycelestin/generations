//! An audio place's state: what both sides hold of it, in atomics.

use std::sync::atomic::{AtomicU32, Ordering};

/// One place's settings, stored by the control side and read by the
/// renderer each block.
#[derive(Debug)]
pub(super) struct AudioPlaceState {
    /// A gain on every voice of the place, as an `f32`'s bits: 1.0 is the
    /// audio as loaded.
    level: AtomicU32,
}

impl AudioPlaceState {
    pub(super) fn new() -> Self {
        Self {
            level: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    // Relaxed throughout: each value is a whole change on its own. Only the
    // control side stores.

    pub(super) fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub(super) fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }
}
