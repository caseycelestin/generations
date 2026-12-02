use std::iter;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize};

use crate::clock::Tick;

/// A place in the note pool every pattern shares. Never 0, so a slot
/// stores 0 for empty and `Option<NoteIndex>` stays two bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteIndex(NonZeroU16);

impl NoteIndex {
    /// The most entries the note pool can have, one per index.
    const MAX: usize = NonZeroU16::MAX.get() as usize;
}

/// An entry in the note pool. Atomic since a freed entry is reused while
/// the renderer may still be reading it; its fields go into one atomic as
/// they grow, so a read never mixes two notes.
#[derive(Debug, Default)]
pub(crate) struct NoteState {
    /// 0 is a free entry, found by scanning, so no note is silent.
    velocity: AtomicU8,
}

#[derive(Debug)]
pub(crate) struct PatternState {
    tracks: Box<[TrackState]>,
}

impl PatternState {
    fn new(tracks: usize, steps: usize, notes_per_step: usize) -> Self {
        Self {
            tracks: iter::repeat_with(|| TrackState::new(steps, notes_per_step))
                .take(tracks)
                .collect(),
        }
    }
}

/// Sized at `create` and never grown, so an edit is a store into a slot.
#[derive(Debug)]
pub(crate) struct TrackState {
    /// The place index of the audio every note plays, or `NO_AUDIO` while
    /// deactivated. A place reloaded with other audio plays that instead.
    audio: AtomicUsize,
    /// Step after step, `create`'s notes per step to each. A slot holds a
    /// `NoteIndex`, or 0 when empty.
    slots: Box<[AtomicU16]>,
}

impl TrackState {
    /// No place has this index, so the renderer's range check skips the
    /// track.
    const NO_AUDIO: usize = usize::MAX;

    fn new(steps: usize, notes_per_step: usize) -> Self {
        Self {
            audio: AtomicUsize::new(Self::NO_AUDIO),
            slots: iter::repeat_with(AtomicU16::default)
                .take(steps * notes_per_step)
                .collect(),
        }
    }
}

/// Only the control side has it; the renderer holds `entries` alone and
/// only reads.
#[derive(Debug)]
struct NotePool {
    /// `NoteIndex` n is entry n - 1, since no index is 0.
    entries: Arc<[NoteState]>,
}

#[derive(Debug)]
pub struct PatternPool {
    /// Made at `create` and never freed: setting a pattern stores into its
    /// place.
    places: Box<[Arc<PatternState>]>,
    notes: NotePool,
    /// The same as the renderer's, to turn a step and note into a slot.
    steps: usize,
    notes_per_step: usize,
}

/// `patterns` places, each with `tracks` tracks of `steps` steps,
/// `step_length` ticks apart, and `notes_per_step` notes to each step;
/// `notes` entries in the note pool they share.
pub(crate) fn create(
    step_length: Tick,
    patterns: usize,
    tracks: usize,
    steps: usize,
    notes_per_step: usize,
    notes: usize,
) -> (PatternPool, realtime::PatternPool) {
    assert!(step_length.0 > 0.0, "a step needs a length above zero");
    assert!(
        notes <= NoteIndex::MAX,
        "more notes than a note index can name"
    );
    let entries: Arc<[NoteState]> = iter::repeat_with(NoteState::default).take(notes).collect();
    let places: Box<[Arc<PatternState>]> =
        iter::repeat_with(|| Arc::new(PatternState::new(tracks, steps, notes_per_step)))
            .take(patterns)
            .collect();
    let realtime = realtime::PatternPool::new(
        places.clone(),
        Arc::clone(&entries),
        step_length,
        steps,
        notes_per_step,
    );
    let control = PatternPool {
        places,
        notes: NotePool { entries },
        steps,
        notes_per_step,
    };
    (control, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use super::{NoteState, PatternState};
    use crate::clock::Tick;

    /// Shares the control side's places and note entries and only reads
    /// them. The rest is set once at `create` and the same for every
    /// pattern, so plain values.
    #[derive(Debug)]
    pub(crate) struct PatternPool {
        places: Box<[Arc<PatternState>]>,
        entries: Arc<[NoteState]>,
        /// The ticks from one step's start to the next.
        step_length: Tick,
        steps: usize,
        notes_per_step: usize,
    }

    impl PatternPool {
        pub(super) fn new(
            places: Box<[Arc<PatternState>]>,
            entries: Arc<[NoteState]>,
            step_length: Tick,
            steps: usize,
            notes_per_step: usize,
        ) -> Self {
            Self {
                places,
                entries,
                step_length,
                steps,
                notes_per_step,
            }
        }
    }
}
