//! What both sides hold of each scheduled play, in atomics.

use std::num::NonZeroU8;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};

use crate::audio::ScheduledId;
use crate::time::{TickCount, TickPos};

/// One scheduled play.
#[derive(Debug)]
pub(super) struct ScheduledState {
    /// As a `ScheduledId`'s value, so the audio thread can mark the voices
    /// it starts.
    id: AtomicU32,
    /// The index of the audio place it plays.
    audio_place: AtomicUsize,
    /// The tick it plays at, as a `TickPos`'s value.
    at: AtomicU32,
    /// As a `NonZeroU8`'s value, so never 0.
    velocity: AtomicU8,
    /// In ticks, as a `TickCount`'s value; 0 plays once.
    loop_length: AtomicU32,
    /// In ticks, as a `TickCount`'s value; 0 plays to the end point.
    length: AtomicU32,
    /// Whether it plays.
    active: AtomicBool,
}

impl Default for ScheduledState {
    /// Id 0, the first audio place, at tick 0, full velocity, playing once to
    /// the end point, and off. Not derived: a velocity of 0 is none.
    fn default() -> Self {
        Self {
            id: AtomicU32::new(0),
            audio_place: AtomicUsize::new(0),
            at: AtomicU32::new(0),
            velocity: AtomicU8::new(u8::MAX),
            loop_length: AtomicU32::new(0),
            length: AtomicU32::new(0),
            active: AtomicBool::new(false),
        }
    }
}

impl ScheduledState {
    // Only the control side stores; both sides read. `active` is Release
    // on store and Acquire on load, so the rest may be Relaxed: each is
    // stored before `set_active` and read after `active`.

    pub(super) fn id(&self) -> ScheduledId {
        ScheduledId(self.id.load(Ordering::Relaxed))
    }

    pub(super) fn set_id(&self, id: ScheduledId) {
        self.id.store(id.0, Ordering::Relaxed);
    }

    pub(super) fn audio_place(&self) -> usize {
        self.audio_place.load(Ordering::Relaxed)
    }

    pub(super) fn set_audio_place(&self, audio_place: usize) {
        self.audio_place.store(audio_place, Ordering::Relaxed);
    }

    pub(super) fn at(&self) -> TickPos {
        TickPos(self.at.load(Ordering::Relaxed))
    }

    pub(super) fn set_at(&self, at: TickPos) {
        self.at.store(at.0, Ordering::Relaxed);
    }

    pub(super) fn velocity(&self) -> NonZeroU8 {
        NonZeroU8::new(self.velocity.load(Ordering::Relaxed)).expect("only a NonZeroU8 is stored")
    }

    pub(super) fn set_velocity(&self, velocity: NonZeroU8) {
        self.velocity.store(velocity.get(), Ordering::Relaxed);
    }

    /// `None` when it plays once.
    pub(super) fn loop_length(&self) -> Option<TickCount> {
        let length = self.loop_length.load(Ordering::Relaxed);
        (length > 0).then_some(TickCount(length))
    }

    pub(super) fn set_loop_length(&self, length: Option<TickCount>) {
        let length = length.map_or(0, |length| length.0);
        self.loop_length.store(length, Ordering::Relaxed);
    }

    /// `None` when it plays to the end point.
    pub(super) fn length(&self) -> Option<TickCount> {
        let length = self.length.load(Ordering::Relaxed);
        (length > 0).then_some(TickCount(length))
    }

    pub(super) fn set_length(&self, length: Option<TickCount>) {
        let length = length.map_or(0, |length| length.0);
        self.length.store(length, Ordering::Relaxed);
    }

    pub(super) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(super) fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Release);
    }
}
