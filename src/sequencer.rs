use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use thiserror::Error;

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

pub(crate) fn create(pattern_count: usize) -> (Sequencer, realtime::Sequencer) {
    let state = Arc::new(SequencerState::new());
    let realtime = realtime::Sequencer::new(Arc::clone(&state));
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
    use crate::pattern::realtime::PatternPool;
    use crate::voice::Event;

    /// Only reads the state.
    #[derive(Debug)]
    pub(crate) struct Sequencer {
        state: Arc<SequencerState>,
    }

    impl Sequencer {
        pub(super) fn new(state: Arc<SequencerState>) -> Self {
            Self { state }
        }

        /// A play for each note of the active pattern that starts in
        /// `range`; none while no pattern is active.
        pub(crate) fn notes<'a>(
            &self,
            range: TickRange,
            patterns: &'a PatternPool,
        ) -> impl Iterator<Item = Event> + use<'a> {
            // Checked against the count when set; `get` keeps a bad one from
            // panicking here.
            let pattern = self.state.active().and_then(|index| patterns.get(index));
            pattern
                .into_iter()
                .flat_map(move |pattern| pattern.notes(range))
        }
    }
}
