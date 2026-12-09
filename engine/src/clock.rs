mod state;

use std::ops::{Add, Div, Mul, Sub};
use std::sync::Arc;

use thiserror::Error;

use self::state::ClockState;
use crate::format::{FrameCount, SAMPLE_RATE};

/// Ticks per quarter note. 960 splits into triplets and quintuplets, and a
/// tick (about 0.5 ms at 120 BPM) is finer than a press can be heard to land.
pub const PPQN: u64 = 960;

/// Fractional, since a block rarely begins on a whole tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct ClockPos(pub f64);

/// A place on the grid of `PPQN` ticks, named ahead for the clock to pass;
/// whole, since nothing is scheduled between ticks. A `u32`, so the type
/// alone keeps it in range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickPos(pub u32);

impl TickPos {
    /// About 26 days in at 120 BPM, 3 at `MAX_BPM`.
    pub const MAX: Self = Self(u32::MAX);
}

/// A whole number of ticks on the grid, such as a step's length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickCount(pub u32);

/// Past `TickPos::MAX`: as with `u32`, panics in debug builds and wraps in
/// release.
impl Add<TickCount> for TickPos {
    type Output = Self;

    fn add(self, count: TickCount) -> Self {
        Self(self.0 + count.0)
    }
}

/// Past `u32::MAX` ticks: as with `u32`, panics in debug builds and wraps
/// in release.
impl Mul<u32> for TickCount {
    type Output = Self;

    fn mul(self, times: u32) -> Self {
        Self(self.0 * times)
    }
}

impl From<TickPos> for ClockPos {
    fn from(tick: TickPos) -> Self {
        Self(f64::from(tick.0))
    }
}

/// Fractional, since a block rarely covers a whole number of ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct ClockDuration(pub f64);

impl From<TickCount> for ClockDuration {
    fn from(count: TickCount) -> Self {
        Self(f64::from(count.0))
    }
}

impl Add<ClockDuration> for ClockPos {
    type Output = Self;

    fn add(self, length: ClockDuration) -> Self {
        Self(self.0 + length.0)
    }
}

impl Sub for ClockPos {
    type Output = ClockDuration;

    fn sub(self, earlier: Self) -> ClockDuration {
        ClockDuration(self.0 - earlier.0)
    }
}

impl Mul<usize> for ClockDuration {
    type Output = Self;

    fn mul(self, count: usize) -> Self {
        Self(self.0 * count as f64)
    }
}

/// How many of `other` fit in `self`.
impl Div for ClockDuration {
    type Output = f64;

    fn div(self, other: Self) -> f64 {
        self.0 / other.0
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
    fn ticks_in(self, length: FrameCount) -> ClockDuration {
        let per_frame = self.0 * PPQN as f64 / (60.0 * f64::from(SAMPLE_RATE));
        ClockDuration(length.0 as f64 * per_frame)
    }

    /// The whole frames nearest to `length` at this tempo; 0 for a negative
    /// length.
    fn frames_in(self, length: ClockDuration) -> FrameCount {
        let ticks_per_frame = self.0 * PPQN as f64 / (60.0 * f64::from(SAMPLE_RATE));
        // A negative result saturates to 0 in the cast.
        FrameCount((length.0 / ticks_per_frame).round() as usize)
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

/// Every change is heard from the renderer's next block.
///
/// ```no_run
/// use engine::Tempo;
///
/// let engine::Created {
///     control,
///     mut renderer,
///     ..
/// } = engine::create(engine::Config::default());
/// let clock = control.clock();
/// // Set before the start, so the first block runs at it.
/// clock.set_tempo(Tempo::new(90.0)?);
/// clock.start();
/// renderer.render(&[], &mut [0.0; 512 * 2]);
///
/// // A pause: the next start carries on from here.
/// clock.pause();
/// renderer.render(&[], &mut [0.0; 512 * 2]);
/// clock.start();
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ClockHandle {
    state: Arc<ClockState>,
}

impl ClockHandle {
    pub fn start(&self) {
        self.state.set_running(true);
    }

    pub fn pause(&self) {
        self.state.set_running(false);
    }

    /// Back to tick 0 at the renderer's next block, even if a `start`
    /// comes before it.
    pub fn stop(&self) {
        // The pause first, so a renderer that takes the reset is paused too.
        self.state.set_running(false);
        self.state.request_reset();
    }

    pub fn set_tempo(&self, tempo: Tempo) {
        self.state.set_tempo(tempo);
    }
}

pub(crate) fn create() -> (ClockHandle, realtime::Clock) {
    let (handle_state, clock_state) = state::create();
    let realtime = realtime::Clock::new(clock_state);
    (
        ClockHandle {
            state: handle_state,
        },
        realtime,
    )
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use super::{ClockPos, ClockState, Tempo};
    use crate::format::{FrameCount, FramePos};

    #[derive(Debug)]
    pub(crate) struct Clock {
        state: Arc<ClockState>,
        /// The tick where the current tempo began, or 0 after a stop. The
        /// position is worked out from it each block rather than added to,
        /// so rounding never builds up between tempo changes.
        tempo_start: ClockPos,
        /// Frames run since `tempo_start`; still while paused.
        frames_at_tempo: FrameCount,
        /// Compared with the state's each block so a change is noticed.
        tempo: Tempo,
    }

    impl Clock {
        /// At tick 0, at the state's tempo.
        pub(super) fn new(state: Arc<ClockState>) -> Self {
            let tempo = state.tempo();
            Self {
                state,
                tempo_start: ClockPos(0.0),
                frames_at_tempo: FrameCount(0),
                tempo,
            }
        }

        /// The ticks the next `length` covers; `None` unless running.
        pub(crate) fn advance(&mut self, length: FrameCount) -> Option<TickRange> {
            // The reset before the running check, so a stop and a start
            // inside one block still go back to 0.
            if self.state.take_reset() {
                self.tempo_start = ClockPos(0.0);
                self.frames_at_tempo = FrameCount(0);
            }
            if !self.state.running() {
                return None;
            }
            let tempo = self.state.tempo();
            if tempo != self.tempo {
                // Frames so far ran at the old tempo, so `tempo_start` moves first.
                self.tempo_start = self.position();
                self.frames_at_tempo = FrameCount(0);
                self.tempo = tempo;
            }
            let start = self.position();
            self.frames_at_tempo += length;
            let end = self.position();
            Some(TickRange {
                start,
                end,
                frames: length,
                tempo,
            })
        }

        fn position(&self) -> ClockPos {
            self.tempo_start + self.tempo.ticks_in(self.frames_at_tempo)
        }
    }

    /// Half-open, and each range's `end` is exactly the next one's `start`,
    /// so every tick falls in one range.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct TickRange {
        /// The tick at the first frame advanced.
        pub(crate) start: ClockPos,
        /// The tick just past the last frame advanced.
        pub(crate) end: ClockPos,
        pub(crate) frames: FrameCount,
        /// The tempo across the whole range, since a change waits for the
        /// next `advance`.
        pub(crate) tempo: Tempo,
    }

    impl TickRange {
        /// The frame nearest `tick`, counted from the range's first frame;
        /// `None` outside the range. Kept below `frames`, since a tick in
        /// the range's last half frame is nearest the next range's first.
        pub(crate) fn frame_of(self, tick: ClockPos) -> Option<FramePos> {
            if tick < self.start || tick >= self.end {
                return None;
            }
            let frames_after_start = self.tempo.frames_in(tick - self.start);
            let last_frame = self.frames.saturating_sub(FrameCount(1));
            Some(FramePos(0) + frames_after_start.min(last_frame))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::create;
        use super::*;
        use crate::format::SAMPLE_RATE;

        const SECOND: FrameCount = FrameCount(SAMPLE_RATE as usize);

        /// Ticks are summed in floats, so equal to within rounding.
        fn assert_near(tick: ClockPos, expected: f64) {
            assert!(
                (tick.0 - expected).abs() < 1e-9,
                "{} is not {expected}",
                tick.0
            );
        }

        #[test]
        fn a_stopped_clock_covers_no_ticks() {
            let (_control, mut clock) = create();
            assert!(clock.advance(FrameCount(64)).is_none());
        }

        #[test]
        fn a_started_clock_begins_at_zero_and_its_ranges_meet() {
            let (control, mut clock) = create();
            control.start();
            let first = clock.advance(FrameCount(64)).unwrap();
            let second = clock.advance(FrameCount(64)).unwrap();
            assert_eq!(first.start, ClockPos(0.0));
            assert_eq!(first.end, second.start);
            assert_eq!(second.frames, FrameCount(64));
        }

        #[test]
        fn a_second_at_120_bpm_covers_two_beats() {
            let (control, mut clock) = create();
            control.start();
            let range = clock.advance(SECOND).unwrap();
            assert_near(range.end, 2.0 * 960.0);
        }

        #[test]
        fn a_pause_keeps_the_position_for_the_next_start() {
            let (control, mut clock) = create();
            control.start();
            let before = clock.advance(FrameCount(64)).unwrap();
            control.pause();
            assert!(clock.advance(FrameCount(64)).is_none());
            control.start();
            let after = clock.advance(FrameCount(64)).unwrap();
            assert_eq!(after.start, before.end);
        }

        #[test]
        fn a_tempo_change_keeps_the_position_and_changes_the_rate() {
            let (control, mut clock) = create();
            control.start();
            let at_120 = clock.advance(SECOND).unwrap();
            control.set_tempo(Tempo::new(60.0).unwrap());
            let at_60 = clock.advance(SECOND).unwrap();
            assert_eq!(at_60.start, at_120.end);
            assert_near(at_60.end, 3.0 * 960.0);
        }

        #[test]
        fn a_tempo_set_before_the_start_is_heard_from_the_first_block() {
            let (control, mut clock) = create();
            control.set_tempo(Tempo::new(60.0).unwrap());
            control.start();
            let range = clock.advance(SECOND).unwrap();
            assert_near(range.end, 960.0);
        }

        #[test]
        fn a_tick_falls_on_its_nearest_frame_within_the_range() {
            // At 120 BPM a frame is 0.04 ticks, so these 100 frames are 4.
            let range = TickRange {
                start: ClockPos(10.0),
                end: ClockPos(14.0),
                frames: FrameCount(100),
                tempo: Tempo::new(120.0).unwrap(),
            };
            assert_eq!(range.frame_of(ClockPos(10.0)), Some(FramePos(0)));
            // 25.25 and 25.75 frames in.
            assert_eq!(range.frame_of(ClockPos(11.01)), Some(FramePos(25)));
            assert_eq!(range.frame_of(ClockPos(11.03)), Some(FramePos(26)));
            // 99.75 frames in, nearest the next range's first.
            assert_eq!(range.frame_of(ClockPos(13.99)), Some(FramePos(99)));
            assert_eq!(range.frame_of(ClockPos(9.99)), None);
            assert_eq!(range.frame_of(ClockPos(14.0)), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tempo_not_above_zero_is_refused() {
        for bpm in [0.0, -1.0, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!(Tempo::new(bpm), Err(TempoError::NotPositive), "{bpm}");
        }
    }

    #[test]
    fn a_tempo_above_the_maximum_is_refused() {
        assert!(Tempo::new(MAX_BPM).is_ok());
        for bpm in [MAX_BPM + 0.1, f64::INFINITY] {
            assert_eq!(Tempo::new(bpm), Err(TempoError::TooFast), "{bpm}");
        }
    }
}
