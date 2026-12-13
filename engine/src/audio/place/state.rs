//! An audio place's state: what both sides hold of it, in atomics.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::format::FramePos;
use crate::time::TickPos;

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
    /// Its scheduled plays, by slot index; never resized.
    scheduled: Box<[ScheduledPlayState]>,
}

impl AudioPlaceState {
    /// With `scheduled_count` slots, each empty.
    pub(super) fn new(scheduled_count: usize) -> Self {
        Self {
            start: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            looping: AtomicBool::new(false),
            level: AtomicU32::new(1.0_f32.to_bits()),
            scheduled: (0..scheduled_count)
                .map(|_| ScheduledPlayState::default())
                .collect(),
        }
    }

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

    /// Fixed at `new`.
    pub(super) fn scheduled_count(&self) -> usize {
        self.scheduled.len()
    }

    /// Panics past the last slot; the control side checks first.
    pub(super) fn scheduled(&self, index: usize) -> &ScheduledPlayState {
        &self.scheduled[index]
    }
}

/// One scheduled-play slot of a place; empty by default.
#[derive(Debug, Default)]
pub(super) struct ScheduledPlayState {
    /// The tick it plays at, as a `TickPos`'s value.
    at: AtomicU32,
    /// Whether the slot holds a play: stored after `at` and read before
    /// it, so a held slot is never seen with an old tick.
    held: AtomicBool,
}

impl ScheduledPlayState {
    // Only the control side stores. `held` is Release on store and Acquire
    // on load, so `at` may be Relaxed.

    /// The renderer's, after `is_held`.
    pub(super) fn at(&self) -> TickPos {
        TickPos(self.at.load(Ordering::Relaxed))
    }

    /// The control side's, before `set_held`.
    pub(super) fn set_at(&self, at: TickPos) {
        self.at.store(at.0, Ordering::Relaxed);
    }

    /// The renderer's, before `at`.
    pub(super) fn is_held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    /// The control side's, after `set_at`.
    pub(super) fn set_held(&self, held: bool) {
        self.held.store(held, Ordering::Release);
    }
}
