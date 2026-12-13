//! An audio place's state: what both sides hold of it, in atomics.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use crate::format::FramePos;
use std::num::NonZeroU8;

use crate::time::{PPQN, TickCount, TickPos};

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

/// One scheduled-play slot of a place.
#[derive(Debug)]
pub(super) struct ScheduledPlayState {
    /// The tick it plays at, as a `TickPos`'s value.
    at: AtomicU32,
    /// As a `NonZeroU8`'s value, so never 0.
    velocity: AtomicU8,
    /// Whether it plays again every `loop_length` ticks after `at`,
    /// rather than once.
    looping: AtomicBool,
    /// In ticks, as a `TickCount`'s value; above zero.
    loop_length: AtomicU32,
    /// Whether it plays: stored after `at` and read before it, so a slot
    /// switched on is seen with the tick set before it.
    active: AtomicBool,
}

impl Default for ScheduledPlayState {
    /// At tick 0, full velocity, playing once, and off. Not derived: a
    /// velocity or a loop length of 0 is none.
    fn default() -> Self {
        Self {
            at: AtomicU32::new(0),
            velocity: AtomicU8::new(u8::MAX),
            looping: AtomicBool::new(false),
            // A bar of 4/4.
            loop_length: AtomicU32::new(4 * PPQN as u32),
            active: AtomicBool::new(false),
        }
    }
}

impl ScheduledPlayState {
    // Only the control side stores; both sides read. `active` is Release
    // on store and Acquire on load, so the rest may be Relaxed: each is
    // stored before `set_active` and read after `active`.

    /// After `active`.
    pub(super) fn at(&self) -> TickPos {
        TickPos(self.at.load(Ordering::Relaxed))
    }

    /// Before `set_active`.
    pub(super) fn set_at(&self, at: TickPos) {
        self.at.store(at.0, Ordering::Relaxed);
    }

    pub(super) fn velocity(&self) -> NonZeroU8 {
        NonZeroU8::new(self.velocity.load(Ordering::Relaxed)).expect("only a NonZeroU8 is stored")
    }

    pub(super) fn set_velocity(&self, velocity: NonZeroU8) {
        self.velocity.store(velocity.get(), Ordering::Relaxed);
    }

    pub(super) fn looping(&self) -> bool {
        self.looping.load(Ordering::Relaxed)
    }

    pub(super) fn set_looping(&self, looping: bool) {
        self.looping.store(looping, Ordering::Relaxed);
    }

    pub(super) fn loop_length(&self) -> TickCount {
        TickCount(self.loop_length.load(Ordering::Relaxed))
    }

    /// Above zero; the control side checks first.
    pub(super) fn set_loop_length(&self, length: TickCount) {
        self.loop_length.store(length.0, Ordering::Relaxed);
    }

    /// Before `at`.
    pub(super) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// After `set_at`.
    pub(super) fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }
}
