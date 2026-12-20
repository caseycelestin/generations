mod state;

use std::sync::Arc;

use self::state::ClockState;
use crate::format::{FrameCount, FramePos, SAMPLE_RATE};
use crate::time::{PPQN, TickPos};

/// Caps the ticks one block covers, so the renderer's work per block stays
/// bounded however fast the tempo.
pub const MAX_BPM: f64 = 999.0;

/// Above zero, so a frame always covers some ticks; 20 is the floor many
/// DAWs use.
pub const MIN_BPM: f64 = 20.0;

pub(crate) fn create() -> (ClockHandle, Clock) {
    let (handle_state, clock_state) = state::create();
    let clock = Clock::new(clock_state);
    (
        ClockHandle {
            state: handle_state,
        },
        clock,
    )
}

/// Every change is heard from the renderer's next block.
///
/// ```no_run
/// let engine::Created {
///     control,
///     mut renderer,
///     ..
/// } = engine::create(engine::Config::default());
/// let clock = control.clock();
/// // Set before the start, so the first block runs at it.
/// clock.set_tempo(90.0);
/// clock.start();
/// renderer.render(&[], &mut [0.0; 512 * 2]);
///
/// // A pause: the next start carries on from here.
/// clock.pause();
/// renderer.render(&[], &mut [0.0; 512 * 2]);
/// clock.start();
/// ```
#[derive(Debug)]
pub struct ClockHandle {
    state: Arc<ClockState>,
}

impl ClockHandle {
    pub fn start(&self) {
        self.state.set_running(true);
    }

    /// The voices scheduled plays started end at the renderer's next block.
    pub fn pause(&self) {
        self.state.set_running(false);
    }

    /// Back to tick 0 at the renderer's next block, even if a `start`
    /// comes before it. The voices scheduled plays started end there, as on
    /// a pause.
    pub fn stop(&self) {
        // The pause first, so a renderer that takes the reset is paused too.
        self.state.set_running(false);
        self.state.request_reset();
    }

    /// In beats per minute, held to the nearest of `MIN_BPM` and `MAX_BPM`
    /// outside them; a NaN is the minimum.
    pub fn set_tempo(&self, bpm: f64) {
        // `clamp` passes a NaN through.
        let bpm = if bpm.is_nan() {
            MIN_BPM
        } else {
            bpm.clamp(MIN_BPM, MAX_BPM)
        };
        self.state.set_tempo(bpm);
    }

    /// The first tick of the renderer's last block, or 0 from a stop;
    /// unchanged while paused.
    ///
    /// ```no_run
    /// let engine::Created {
    ///     control,
    ///     mut renderer,
    ///     ..
    /// } = engine::create(engine::Config::default());
    /// let clock = control.clock();
    /// clock.start();
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// // The second block's first tick: 512 frames at 120 BPM.
    /// assert_eq!(clock.position(), engine::TickPos(21));
    /// ```
    pub fn position(&self) -> TickPos {
        self.state.position()
    }
}

/// The audio thread's: where the clock is, moved on once a block.
#[derive(Debug)]
pub(crate) struct Clock {
    state: Arc<ClockState>,
    /// The tick where the current tempo began, or 0 after a stop; in
    /// fractional ticks, as it falls on a block's edge. The position is
    /// worked out from it each block rather than added to, so rounding
    /// never builds up between tempo changes.
    tempo_start: f64,
    /// Frames run since `tempo_start`; still while paused.
    frames_at_tempo: FrameCount,
    /// Beats per minute, compared with the state's each block so a change
    /// is noticed.
    bpm: f64,
    /// Whether the last block ran, so a running block can tell it follows
    /// one that did not.
    was_running: bool,
}

impl Clock {
    /// At tick 0, at the state's tempo.
    fn new(state: Arc<ClockState>) -> Self {
        let bpm = state.tempo();
        Self {
            state,
            tempo_start: 0.0,
            frames_at_tempo: FrameCount(0),
            bpm,
            // No block yet, so the first running one has started.
            was_running: false,
        }
    }

    /// The ticks the next `length` covers, and whether the clock started
    /// there after a block that did not run; `None` unless running.
    pub(crate) fn advance(&mut self, length: FrameCount) -> Option<(TickRange, bool)> {
        // The reset before the running check, so a stop and a start
        // inside one block still go back to 0.
        if self.state.take_reset() {
            self.tempo_start = 0.0;
            self.frames_at_tempo = FrameCount(0);
            // Stored here, as a stopped clock returns before the store below.
            self.state.set_position(TickPos(0));
        }
        // Read once, so the comparison and the store agree.
        let running = self.state.running();
        let started = running && !self.was_running;
        self.was_running = running;
        if !running {
            return None;
        }
        let bpm = self.state.tempo();
        if bpm != self.bpm {
            // Frames so far ran at the old tempo, so `tempo_start` moves first.
            self.tempo_start = self.position();
            self.frames_at_tempo = FrameCount(0);
            self.bpm = bpm;
        }
        let start = self.position();
        self.frames_at_tempo += length;
        let end = self.position();
        let range = TickRange {
            start,
            end,
            frames: length,
            bpm,
        };
        // The first tick, not the end: the block is heard after the
        // device's latency, so its start is nearer what is sounding.
        self.state.set_position(range.first_tick());
        Some((range, started))
    }

    fn position(&self) -> f64 {
        let ticks = self.frames_at_tempo.0 as f64 * ticks_per_frame(self.bpm);
        self.tempo_start + ticks
    }
}

/// The one rate both ways between frames and ticks, so they never drift
/// apart. Above zero, since the handle holds a tempo to `MIN_BPM`.
fn ticks_per_frame(bpm: f64) -> f64 {
    bpm * PPQN as f64 / (60.0 * f64::from(SAMPLE_RATE))
}

/// The audio thread's: the ticks one block covers. Half-open, and each
/// range's `end` is exactly the next one's `start`, so every tick falls
/// in one range.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TickRange {
    /// The tick at the first frame advanced, in fractional ticks: whole
    /// frames rarely land on whole ticks.
    start: f64,
    /// The tick just past the last frame advanced, in fractional ticks.
    end: f64,
    frames: FrameCount,
    /// Beats per minute across the whole range, since a change waits for
    /// the next `advance`.
    bpm: f64,
}

impl TickRange {
    /// The frame nearest `tick`, counted from the range's first frame;
    /// `None` outside the range. Kept below `frames`, since a tick in
    /// the range's last half frame is nearest the next range's first.
    pub(crate) fn frame_of(self, tick: TickPos) -> Option<FramePos> {
        let tick = f64::from(tick.0);
        if tick < self.start || tick >= self.end {
            return None;
        }
        // Not negative: the tick is at or after the start.
        let ticks_after_start = tick - self.start;
        let frames = (ticks_after_start / ticks_per_frame(self.bpm)).round();
        let frames_after_start = FrameCount(frames as usize);
        let last_frame = self.frames.saturating_sub(FrameCount(1));
        Some(FramePos(0) + frames_after_start.min(last_frame))
    }

    /// The frames from `tick` to the range's first frame, at the range's
    /// tempo; `None` when `tick` is after it.
    pub(crate) fn frames_since(self, tick: TickPos) -> Option<FrameCount> {
        let tick = f64::from(tick.0);
        if tick > self.start {
            return None;
        }
        let ticks_before_start = self.start - tick;
        let frames = (ticks_before_start / ticks_per_frame(self.bpm)).round();
        Some(FrameCount(frames as usize))
    }

    /// The first whole tick in the range: its start rounded up, so a start
    /// on a whole tick is that tick.
    pub(crate) fn first_tick(self) -> TickPos {
        // Not negative: the clock starts at 0 and only moves on.
        TickPos(self.start.ceil() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: FrameCount = FrameCount(SAMPLE_RATE as usize);

    /// Ticks are summed in floats, so equal to within rounding.
    fn assert_near(tick: f64, expected: f64) {
        assert!((tick - expected).abs() < 1e-9, "{tick} is not {expected}");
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
        let first = clock.advance(FrameCount(64)).unwrap().0;
        let second = clock.advance(FrameCount(64)).unwrap().0;
        assert_eq!(first.start, 0.0);
        assert_eq!(first.end, second.start);
        assert_eq!(second.frames, FrameCount(64));
    }

    #[test]
    fn the_first_running_block_has_started_and_the_next_has_not() {
        let (control, mut clock) = create();
        control.start();
        let (_, first) = clock.advance(FrameCount(64)).unwrap();
        let (_, second) = clock.advance(FrameCount(64)).unwrap();
        assert!(first);
        assert!(!second);
    }

    #[test]
    fn a_start_after_a_pause_or_a_stop_has_started() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(64)).unwrap();
        control.pause();
        assert!(clock.advance(FrameCount(64)).is_none());
        control.start();
        let (_, after_pause) = clock.advance(FrameCount(64)).unwrap();
        control.stop();
        assert!(clock.advance(FrameCount(64)).is_none());
        control.start();
        let (_, after_stop) = clock.advance(FrameCount(64)).unwrap();
        assert!(after_pause);
        assert!(after_stop);
    }

    #[test]
    fn a_tick_before_the_range_is_its_frames_back_from_the_first() {
        // At 120 BPM a frame is 0.04 ticks, so a tick is 25 frames.
        let range = TickRange {
            start: 10.0,
            end: 14.0,
            frames: FrameCount(100),
            bpm: 120.0,
        };
        assert_eq!(range.frames_since(TickPos(10)), Some(FrameCount(0)));
        assert_eq!(range.frames_since(TickPos(6)), Some(FrameCount(100)));
        assert_eq!(range.frames_since(TickPos(11)), None);
    }

    #[test]
    fn a_second_at_120_bpm_covers_two_beats() {
        let (control, mut clock) = create();
        control.start();
        let range = clock.advance(SECOND).unwrap().0;
        assert_near(range.end, 2.0 * 960.0);
    }

    #[test]
    fn a_pause_keeps_the_position_for_the_next_start() {
        let (control, mut clock) = create();
        control.start();
        let before = clock.advance(FrameCount(64)).unwrap().0;
        control.pause();
        assert!(clock.advance(FrameCount(64)).is_none());
        control.start();
        let after = clock.advance(FrameCount(64)).unwrap().0;
        assert_eq!(after.start, before.end);
    }

    #[test]
    fn a_stop_goes_back_to_zero_for_the_next_start() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(64)).unwrap().0;
        control.stop();
        assert!(clock.advance(FrameCount(64)).is_none());
        control.start();
        let after = clock.advance(FrameCount(64)).unwrap().0;
        assert_eq!(after.start, 0.0);
    }

    #[test]
    fn a_stop_and_a_start_inside_one_block_still_go_back_to_zero() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(64)).unwrap().0;
        // No block between them, so the renderer never sees the clock stopped.
        control.stop();
        control.start();
        let after = clock.advance(FrameCount(64)).unwrap().0;
        assert_eq!(after.start, 0.0);
    }

    #[test]
    fn a_stop_resets_once_and_the_clock_then_runs_on() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(64)).unwrap().0;
        control.stop();
        control.start();
        let first = clock.advance(FrameCount(64)).unwrap().0;
        let second = clock.advance(FrameCount(64)).unwrap().0;
        assert_eq!(second.start, first.end);
    }

    #[test]
    fn a_tempo_change_keeps_the_position_and_changes_the_rate() {
        let (control, mut clock) = create();
        control.start();
        let at_120 = clock.advance(SECOND).unwrap().0;
        control.set_tempo(60.0);
        let at_60 = clock.advance(SECOND).unwrap().0;
        assert_eq!(at_60.start, at_120.end);
        assert_near(at_60.end, 3.0 * 960.0);
    }

    #[test]
    fn a_tempo_set_before_the_start_is_heard_from_the_first_block() {
        let (control, mut clock) = create();
        control.set_tempo(60.0);
        control.start();
        let range = clock.advance(SECOND).unwrap().0;
        assert_near(range.end, 960.0);
    }

    #[test]
    fn a_tick_falls_on_its_nearest_frame_within_the_range() {
        // At 120 BPM a frame is 0.04 ticks, so these 100 frames are 4, and
        // a block's edges fall between whole ticks.
        let rounds_down = TickRange {
            start: 9.99,
            end: 13.99,
            frames: FrameCount(100),
            bpm: 120.0,
        };
        // 0.25 and 75.25 frames in.
        assert_eq!(rounds_down.frame_of(TickPos(10)), Some(FramePos(0)));
        assert_eq!(rounds_down.frame_of(TickPos(13)), Some(FramePos(75)));
        assert_eq!(rounds_down.frame_of(TickPos(9)), None);
        assert_eq!(rounds_down.frame_of(TickPos(14)), None);

        let rounds_up = TickRange {
            start: 9.01,
            end: 13.01,
            frames: FrameCount(100),
            bpm: 120.0,
        };
        // 24.75 frames in.
        assert_eq!(rounds_up.frame_of(TickPos(10)), Some(FramePos(25)));
        // 99.75 frames in, nearest the next range's first.
        assert_eq!(rounds_up.frame_of(TickPos(13)), Some(FramePos(99)));
        assert_eq!(rounds_up.frame_of(TickPos(9)), None);
        assert_eq!(rounds_up.frame_of(TickPos(14)), None);
    }

    #[test]
    fn a_tempo_below_the_minimum_or_nan_is_held_to_the_minimum() {
        let (control, _clock) = create();
        control.set_tempo(MIN_BPM);
        assert_eq!(control.state.tempo(), MIN_BPM);
        for bpm in [0.0, -1.0, f64::NAN, f64::NEG_INFINITY] {
            control.set_tempo(bpm);
            assert_eq!(control.state.tempo(), MIN_BPM, "{bpm}");
        }
    }

    #[test]
    fn a_tempo_above_the_maximum_is_held_to_the_maximum() {
        let (control, _clock) = create();
        control.set_tempo(MAX_BPM);
        assert_eq!(control.state.tempo(), MAX_BPM);
        for bpm in [MAX_BPM + 0.1, f64::INFINITY] {
            control.set_tempo(bpm);
            assert_eq!(control.state.tempo(), MAX_BPM, "{bpm}");
        }
    }

    #[test]
    fn the_position_is_the_first_tick_of_the_last_block() {
        let (control, mut clock) = create();
        assert_eq!(control.position(), TickPos(0));
        control.start();
        let first = clock.advance(FrameCount(512)).unwrap().0;
        assert_eq!(control.position(), first.first_tick());
        let second = clock.advance(FrameCount(512)).unwrap().0;
        assert_eq!(control.position(), second.first_tick());
        assert!(second.first_tick() > first.first_tick());
    }

    #[test]
    fn a_pause_holds_the_position() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(512)).unwrap().0;
        let last = clock.advance(FrameCount(512)).unwrap().0;
        control.pause();
        assert!(clock.advance(FrameCount(512)).is_none());
        assert_eq!(control.position(), last.first_tick());
    }

    #[test]
    fn a_stop_puts_the_position_back_to_zero_without_a_start() {
        let (control, mut clock) = create();
        control.start();
        clock.advance(FrameCount(512)).unwrap().0;
        clock.advance(FrameCount(512)).unwrap().0;
        assert_ne!(control.position(), TickPos(0));
        control.stop();
        assert!(clock.advance(FrameCount(512)).is_none());
        assert_eq!(control.position(), TickPos(0));
    }
}
