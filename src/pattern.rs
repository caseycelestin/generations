use std::iter;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering};

use crate::audio::Audio;
use crate::clock::{PPQN, Tick};

/// The same for every pattern, fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct PatternsConfig {
    /// The ticks from one step's start to the next. Above zero.
    pub step_length: Tick,
    /// How many patterns exist, each always there to be written.
    pub count: usize,
    pub tracks: usize,
    pub steps: usize,
    /// Notes each step of a track can hold at once.
    pub notes_per_step: usize,
    /// Notes all patterns can hold together; at most 65,535.
    pub notes: usize,
}

/// Small sizes for tests and examples: a few one-bar patterns of 16ths.
impl Default for PatternsConfig {
    fn default() -> Self {
        Self {
            step_length: Tick(PPQN as f64 / 4.0),
            count: 4,
            tracks: 4,
            steps: 16,
            notes_per_step: 1,
            notes: 256,
        }
    }
}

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
    notes_per_step: usize,
}

impl PatternPool {
    /// `None` past the last pattern.
    pub fn pattern(&mut self, index: usize) -> Option<Pattern<'_>> {
        let state = self.places.get(index)?;
        Some(Pattern {
            state,
            notes: &mut self.notes,
            notes_per_step: self.notes_per_step,
        })
    }
}

/// A borrowed view for editing one pattern, not a handle: patterns always
/// exist, so nothing is held or freed. It borrows the note pool mutably,
/// since every pattern's notes come from it.
#[derive(Debug)]
pub struct Pattern<'a> {
    state: &'a PatternState,
    notes: &'a mut NotePool,
    notes_per_step: usize,
}

impl Pattern<'_> {
    /// `None` past the last track.
    pub fn track(&mut self, index: usize) -> Option<Track<'_>> {
        let state = self.state.tracks.get(index)?;
        Some(Track {
            state,
            notes: self.notes,
            notes_per_step: self.notes_per_step,
        })
    }
}

/// A borrowed view for editing one track of a pattern, made the same way.
#[derive(Debug)]
pub struct Track<'a> {
    state: &'a TrackState,
    notes: &'a mut NotePool,
    notes_per_step: usize,
}

impl Track<'_> {
    /// Every note plays `audio` from the renderer's next block. Once its
    /// handle drops, its place can be loaded again, and the track plays
    /// whatever is loaded there.
    pub fn set_audio(&self, audio: &Audio) {
        // Relaxed: nothing else is published with it.
        self.state.audio.store(audio.place, Ordering::Relaxed);
    }

    /// Deactivates the track: its notes stay but play nothing.
    pub fn clear_audio(&self) {
        // Relaxed: nothing else is published with it.
        self.state
            .audio
            .store(TrackState::NO_AUDIO, Ordering::Relaxed);
    }
}

pub(crate) fn create(config: PatternsConfig) -> (PatternPool, realtime::PatternPool) {
    let PatternsConfig {
        step_length,
        count: patterns,
        tracks,
        steps,
        notes_per_step,
        notes,
    } = config;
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
