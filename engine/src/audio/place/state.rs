//! An audio place's state: what both sides hold of it, in atomics.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::format::FramePos;

/// One place's settings, stored by the control side and read by the
/// renderer each block. It starts empty: no frames, and not looping. The
/// control side keeps the start at or before the end and the end inside
/// the audio; a load sets them to the whole of the new audio and turns
/// looping off.
#[derive(Debug)]
pub(super) struct AudioPlaceState {
    /// The frame a voice plays from.
    start: AtomicUsize,
    /// One past the last frame a voice plays.
    end: AtomicUsize,
    /// Whether a voice at the end goes back to the start instead of ending.
    looping: AtomicBool,
    /// A gain on every voice of the place, as an `f32`'s bits: 1.0 is the
    /// audio as loaded.
    level: AtomicU32,
}

impl Default for AudioPlaceState {
    /// Not derived: a level of zero bits would be silence.
    fn default() -> Self {
        Self {
            start: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            looping: AtomicBool::new(false),
            level: AtomicU32::new(1.0_f32.to_bits()),
        }
    }
}

impl AudioPlaceState {
    // Relaxed throughout: each value is a whole change on its own. Only the
    // control side stores.

    pub(super) fn start(&self) -> FramePos {
        FramePos(self.start.load(Ordering::Relaxed))
    }

    pub(super) fn set_start(&self, start: FramePos) {
        self.start.store(start.0, Ordering::Relaxed);
    }

    pub(super) fn end(&self) -> FramePos {
        FramePos(self.end.load(Ordering::Relaxed))
    }

    pub(super) fn set_end(&self, end: FramePos) {
        self.end.store(end.0, Ordering::Relaxed);
    }

    pub(super) fn looping(&self) -> bool {
        self.looping.load(Ordering::Relaxed)
    }

    pub(super) fn set_looping(&self, looping: bool) {
        self.looping.store(looping, Ordering::Relaxed);
    }

    pub(super) fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub(super) fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }
}
