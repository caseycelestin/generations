//! An audio place's state: what both sides hold of it, in atomics.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::format::FramePos;

/// One state for each of `count` places, every one empty: no frames, and
/// not looping.
pub(super) fn create(count: usize) -> Box<[Arc<AudioPlaceState>]> {
    (0..count).map(|_| Arc::default()).collect()
}

/// One place's settings, stored by the control side and read by the
/// renderer each block. The control side keeps the start at or before
/// the end and the end inside the audio; a load sets them to the whole of
/// the new audio and turns looping off.
#[derive(Debug, Default)]
pub(super) struct AudioPlaceState {
    /// The frame a voice plays from.
    start: AtomicUsize,
    /// One past the last frame a voice plays.
    end: AtomicUsize,
    /// Whether a voice at the end goes back to the start instead of ending.
    looping: AtomicBool,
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
}
