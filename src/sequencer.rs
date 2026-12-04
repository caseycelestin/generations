use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use thiserror::Error;

use crate::pattern::realtime::PatternPool;

/// Shared by the sequencer and the renderer. Only the control side stores it.
#[derive(Debug)]
pub(crate) struct SequencerState {
    /// The pattern the control side asks for, or `NONE`.
    requested: AtomicUsize,
}

impl SequencerState {
    const NONE: usize = usize::MAX;

    /// Nothing requested.
    fn new() -> Self {
        Self {
            requested: AtomicUsize::new(Self::NONE),
        }
    }

    fn requested(&self) -> Option<usize> {
        // Relaxed: nothing else is published with it.
        let requested = self.requested.load(Ordering::Relaxed);
        (requested != Self::NONE).then_some(requested)
    }

    /// `index` is checked against the pattern count first, so it is never
    /// `NONE`.
    fn store_requested(&self, index: Option<usize>) {
        let requested = index.unwrap_or(Self::NONE);
        // Relaxed: nothing else is published with it.
        self.requested.store(requested, Ordering::Relaxed);
    }
}

/// Which pattern the clock plays. A change waits for the end of the pass
/// playing.
#[derive(Debug)]
pub struct Sequencer {
    state: Arc<SequencerState>,
    /// To refuse an index past the last pattern.
    pattern_count: usize,
}

impl Sequencer {
    /// Pattern `index` plays from the next pass, once the one playing
    /// ends, and loops until another is queued. A later call before then
    /// replaces this one; from a stop, the next pass is at tick 0.
    pub fn queue(&self, index: usize) -> Result<(), SequencerError> {
        if index >= self.pattern_count {
            return Err(SequencerError::NoSuchPattern);
        }
        self.state.store_requested(Some(index));
        Ok(())
    }

    /// Nothing plays from the next pass, once the one playing ends.
    pub fn stop_at_end(&self) {
        self.state.store_requested(None);
    }
}

/// Nothing changed; the request is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SequencerError {
    #[error("no pattern has that index")]
    NoSuchPattern,
}

pub(crate) fn create(
    pattern_count: usize,
    patterns: PatternPool,
) -> (Sequencer, realtime::Sequencer) {
    let state = Arc::new(SequencerState::new());
    let realtime = realtime::Sequencer::new(Arc::clone(&state), patterns);
    let sequencer = Sequencer {
        state,
        pattern_count,
    };
    (sequencer, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use super::SequencerState;
    use crate::clock::realtime::TickRange;
    use crate::clock::{ClockDuration, ClockPos, TickPos};
    use crate::pattern::realtime::PatternPool;
    use crate::voice::Event;

    /// Only reads the state.
    #[derive(Debug)]
    pub(crate) struct Sequencer {
        state: Arc<SequencerState>,
        patterns: PatternPool,
        /// Takes the requested pattern at each loop point, so a switch lands
        /// on the frame of the pass's first step.
        playing: Option<usize>,
    }

    impl Sequencer {
        pub(super) fn new(state: Arc<SequencerState>, patterns: PatternPool) -> Self {
            Self {
                state,
                patterns,
                playing: None,
            }
        }

        /// A play for each note of the playing pattern that starts in
        /// `range`, the request taking over from a pass that starts in it;
        /// none while nothing plays.
        pub(crate) fn events(&mut self, range: TickRange) -> impl Iterator<Item = Event> + '_ {
            // Settled here, before any event, so how much of the iterator
            // the caller reads cannot change what plays next.
            let before = self.playing;
            let pass_start = self
                .steps_starting_in(range)
                .find(|&(step, _)| step == 0)
                .map(|(_, tick)| tick);
            if pass_start.is_some() {
                self.playing = self.state.requested();
            }
            let after = self.playing;
            let patterns = &self.patterns;
            self.steps_starting_in(range)
                // Always one: every tick it finds is in the range.
                .filter_map(move |(step, tick)| Some((step, tick, range.frame_of(tick.into())?)))
                .flat_map(move |(step, tick, offset)| {
                    let index = match pass_start {
                        Some(start) if tick >= start => after,
                        _ => before,
                    };
                    // Checked against the count when set; `get` keeps a bad
                    // one from panicking here.
                    let pattern = index.and_then(|index| patterns.get(index));
                    pattern.into_iter().flat_map(move |pattern| {
                        pattern.notes_on(step).map(move |note| Event::Play {
                            audio: note.audio,
                            // No id names a sequenced note.
                            number: 0,
                            offset,
                            velocity: note.velocity,
                        })
                    })
                })
        }

        /// Each step that starts in `range`, with its tick. Steps are
        /// counted on from tick 0 past the last, and the count modulo the
        /// steps is the pattern's step, so the pattern loops.
        fn steps_starting_in(&self, range: TickRange) -> impl Iterator<Item = (usize, TickPos)> {
            let step_length = self.patterns.step_length();
            let step_count = self.patterns.step_count();
            // The division only narrows the search, a step either side; the
            // filter decides by comparing ticks, as `TickRange::frame_of` does,
            // so a step it keeps always has a frame.
            let clock_step = ClockDuration::from(step_length);
            let first_step = ((range.start - ClockPos(0.0)) / clock_step).floor() as usize;
            let end_step = ((range.end - ClockPos(0.0)) / clock_step).ceil() as usize + 1;
            (first_step..end_step)
                .map(move |step| (step, TickPos(0) + step_length * step as u32))
                .filter(move |&(_, tick)| {
                    let tick = ClockPos::from(tick);
                    range.start <= tick && tick < range.end
                })
                .map(move |(step, tick)| (step % step_count, tick))
        }
    }

    #[cfg(test)]
    mod tests {
        use crate::clock::{self, Tempo};
        use crate::format::FrameCount;
        use crate::pattern::{self, PatternsConfig};

        #[test]
        fn each_step_plays_once_on_its_nearest_frame_across_block_edges() {
            // A step 240 ticks long is 720,000 / bpm frames, so at
            // 720,000 / (n + 0.5) every odd step falls halfway between two
            // frames: a tie, on a block edge when blocks are one frame long.
            let ties = (5990..6010).map(|n| (720_000.0 / (n as f64 + 0.5), 1));
            let sweep = (600..=2400).map(|tenths| (tenths as f64 / 10.0, 64));
            for (bpm, block) in ties.chain(sweep) {
                let config = PatternsConfig::default();
                let (_, patterns) = pattern::create(config);
                let (_, sequencer) = super::super::create(config.count, patterns);
                let (control, mut clock) = clock::create();
                control.set_tempo(Tempo::new(bpm).unwrap());
                control.start();
                let frames_per_step = 720_000.0 / bpm;
                let mut heard = Vec::new();
                let mut block_start = 0;
                // Two passes and a step, so the loop point is crossed and a
                // late step would show.
                while (block_start as f64) < 33.0 * frames_per_step {
                    let range = clock.advance(FrameCount(block)).unwrap();
                    for (step, tick) in sequencer.steps_starting_in(range) {
                        let offset = range.frame_of(tick.into()).expect("found in the range");
                        heard.push((step, block_start, offset.0));
                    }
                    block_start += block;
                }
                let steps: Vec<usize> = heard.iter().map(|&(step, ..)| step).take(32).collect();
                let two_passes: Vec<usize> = (0..32).map(|count| count % 16).collect();
                assert_eq!(steps, two_passes, "{bpm} BPM, {block}");
                // In order, so a step's place in what was heard counts it
                // across passes.
                for (count, (step, block_start, offset)) in heard.into_iter().take(32).enumerate() {
                    let exact = count as f64 * frames_per_step - block_start as f64;
                    let nearest = (offset as f64 - exact).abs() <= 0.5 + 1e-6;
                    // Nearest the next block's first frame, so held on this
                    // block's last.
                    let held = offset == block - 1 && exact > offset as f64;
                    assert!(
                        nearest || held,
                        "{bpm} BPM: step {step} at {offset}, not {exact}"
                    );
                }
            }
        }
    }
}
