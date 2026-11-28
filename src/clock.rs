use std::ops::{Add, AddAssign};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use thiserror::Error;

use crate::format::{Frames, SAMPLE_RATE};

/// Ticks per quarter note. 960 splits into triplets and quintuplets, and a
/// tick (about 0.5 ms at 120 BPM) is finer than a press can be heard to land.
pub const PPQN: u64 = 960;

/// A position in ticks. Fractional, since a block rarely begins on a whole
/// tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct Tick(pub f64);

impl Add for Tick {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl AddAssign for Tick {
    fn add_assign(&mut self, other: Self) {
        self.0 += other.0;
    }
}

/// Caps the ticks one block covers, so the renderer's work per block stays
/// bounded however fast the tempo.
pub const MAX_BPM: f64 = 999.0;

/// In beats per minute. Only `new` makes one, so every tempo is above zero
/// and at most `MAX_BPM`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Tempo(f64);

impl Tempo {
    pub fn new(bpm: f64) -> Result<Self, TempoError> {
        if bpm.is_nan() || bpm <= 0.0 {
            return Err(TempoError::NotPositive);
        }
        if bpm > MAX_BPM {
            return Err(TempoError::TooFast);
        }
        Ok(Self(bpm))
    }

    /// The ticks `length` covers at this tempo.
    fn ticks_in(self, length: Frames) -> Tick {
        let per_frame = self.0 * PPQN as f64 / (60.0 * f64::from(SAMPLE_RATE));
        Tick(length.0 as f64 * per_frame)
    }
}

/// No `Tempo` was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TempoError {
    /// Zero, negative or NaN.
    #[error("the tempo is not above zero")]
    NotPositive,
    /// Infinity included.
    #[error("the tempo is above the maximum")]
    TooFast,
}

/// The one clock, made at `create` and held by both sides for the whole run.
#[derive(Debug)]
pub(crate) struct ClockState {
    /// Only the control side stores it. A stop is a pause: the position is
    /// kept for the next start.
    running: AtomicBool,
    /// A `Tempo`'s `f64` bits, since no atomic holds a float. The latest
    /// store wins, heard from the renderer's next block.
    tempo: AtomicU64,
}

impl ClockState {
    /// Stopped, at 120 BPM.
    fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            tempo: AtomicU64::new(120.0_f64.to_bits()),
        }
    }

    fn tempo(&self) -> Tempo {
        // Not through `new`: only a `Tempo` is ever stored.
        Tempo(f64::from_bits(self.tempo.load(Ordering::Relaxed)))
    }

    fn store_tempo(&self, tempo: Tempo) {
        // Relaxed: nothing else is published with it.
        self.tempo.store(tempo.0.to_bits(), Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct Clock {
    state: Arc<ClockState>,
}

impl Clock {
    pub fn start(&self) {
        // Release: a tempo set before the start is seen with it.
        self.state.running.store(true, Ordering::Release);
    }

    pub fn stop(&self) {
        // Relaxed: nothing else is published with it.
        self.state.running.store(false, Ordering::Relaxed);
    }

    pub fn set_tempo(&self, tempo: Tempo) {
        self.state.store_tempo(tempo);
    }
}

pub(crate) fn create() -> (Clock, realtime::Clock) {
    let state = Arc::new(ClockState::new());
    let realtime = realtime::Clock::new(Arc::clone(&state));
    (Clock { state }, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::{ClockState, Tempo, Tick};
    use crate::format::Frames;

    #[derive(Debug)]
    pub(crate) struct Clock {
        state: Arc<ClockState>,
        /// The tick where the current tempo began. The position is worked out
        /// from it each block rather than added to, so rounding never builds
        /// up between tempo changes.
        anchor: Tick,
        /// Frames run since `anchor`; still while stopped.
        since_anchor: Frames,
        /// Compared with the state's each block so a change is noticed.
        anchor_tempo: Tempo,
    }

    impl Clock {
        /// At tick 0, at the state's tempo.
        pub(super) fn new(state: Arc<ClockState>) -> Self {
            let anchor_tempo = state.tempo();
            Self {
                state,
                anchor: Tick(0.0),
                since_anchor: Frames(0),
                anchor_tempo,
            }
        }

        /// The ticks the next `length` covers; `None` while stopped.
        pub(crate) fn advance(&mut self, length: Frames) -> Option<Span> {
            // Acquire: pairs with `start`, so a tempo set before it is seen.
            if !self.state.running.load(Ordering::Acquire) {
                return None;
            }
            let tempo = self.state.tempo();
            if tempo != self.anchor_tempo {
                // Frames so far ran at the old tempo, so the anchor moves first.
                self.anchor = self.position();
                self.since_anchor = Frames(0);
                self.anchor_tempo = tempo;
            }
            let start = self.position();
            self.since_anchor += length;
            let end = self.position();
            Some(Span { start, end, length })
        }

        fn position(&self) -> Tick {
            self.anchor + self.anchor_tempo.ticks_in(self.since_anchor)
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Span {
        /// The tick at the block's first frame.
        start: Tick,
        /// The tick just past the block's last frame.
        end: Tick,
        length: Frames,
    }
}
