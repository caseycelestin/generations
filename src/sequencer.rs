use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use thiserror::Error;

use crate::pattern::realtime::PatternPool;

/// Shared by the sequencer and the renderer. Only the control side stores it.
#[derive(Debug)]
pub(crate) struct SequencerState {
    /// The pattern the clock plays from tick 0, or `NONE`.
    active: AtomicUsize,
}

impl SequencerState {
    const NONE: usize = usize::MAX;

    /// Nothing active.
    fn new() -> Self {
        Self {
            active: AtomicUsize::new(Self::NONE),
        }
    }

    fn active(&self) -> Option<usize> {
        // Relaxed: nothing else is published with it.
        let active = self.active.load(Ordering::Relaxed);
        (active != Self::NONE).then_some(active)
    }

    /// `index` is checked against the pattern count first, so it is never
    /// `NONE`.
    fn store_active(&self, index: Option<usize>) {
        let active = index.unwrap_or(Self::NONE);
        // Relaxed: nothing else is published with it.
        self.active.store(active, Ordering::Relaxed);
    }
}

/// Which pattern the clock plays. Every change is heard from the renderer's
/// next block.
#[derive(Debug)]
pub struct Sequencer {
    state: Arc<SequencerState>,
    /// To refuse an index past the last pattern.
    pattern_count: usize,
}

impl Sequencer {
    /// Pattern `index` plays once from tick 0.
    pub fn set_active(&self, index: usize) -> Result<(), SequencerError> {
        if index >= self.pattern_count {
            return Err(SequencerError::NoSuchPattern);
        }
        self.state.store_active(Some(index));
        Ok(())
    }

    /// The clock plays no pattern.
    pub fn clear_active(&self) {
        self.state.store_active(None);
    }
}

/// Nothing changed; the active pattern is as it was.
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
    use crate::clock::{TickLength, TickPos};
    use crate::pattern::realtime::{Pattern, PatternPool};
    use crate::voice::Event;

    /// Only reads the state.
    #[derive(Debug)]
    pub(crate) struct Sequencer {
        state: Arc<SequencerState>,
        patterns: PatternPool,
    }

    impl Sequencer {
        pub(super) fn new(state: Arc<SequencerState>, patterns: PatternPool) -> Self {
            Self { state, patterns }
        }

        /// A play for each note of the active pattern that starts in
        /// `range`; none while no pattern is active.
        pub(crate) fn events(&self, range: TickRange) -> impl Iterator<Item = Event> + '_ {
            // Checked against the count when set; `get` keeps a bad one from
            // panicking here.
            let pattern = self
                .state
                .active()
                .and_then(|index| self.patterns.get(index));
            pattern.into_iter().flat_map(move |pattern| {
                steps_starting_in(range, pattern).flat_map(move |(step, tick)| {
                    // Always one: every tick it finds is in the range.
                    range.frame_of(tick).into_iter().flat_map(move |offset| {
                        pattern.notes_on(step).map(move |note| Event::Play {
                            audio: note.audio,
                            // No id names a sequenced note.
                            number: 0,
                            offset,
                            velocity: note.velocity,
                        })
                    })
                })
            })
        }
    }

    /// Each step that starts in `range`, with its tick, counting from tick 0
    /// and stopping at the last so a pattern plays once.
    fn steps_starting_in(
        range: TickRange,
        pattern: Pattern<'_>,
    ) -> impl Iterator<Item = (usize, TickPos)> {
        let step_length = pattern.step_length();
        let steps = pattern.steps();
        // The division only narrows the search, a step either side; the
        // filter decides by comparing ticks, as `TickRange::frame_of` does,
        // so a step it keeps always has a frame.
        let first_step = ((range.start - TickPos(0.0)) / step_length).floor() as usize;
        let end_step = (((range.end - TickPos(0.0)) / step_length).ceil() as usize + 1).min(steps);
        (first_step..end_step)
            .map(move |step| (step, TickPos(0.0) + TickLength(step as f64 * step_length.0)))
            .filter(move |&(_, tick)| range.start <= tick && tick < range.end)
    }
}
