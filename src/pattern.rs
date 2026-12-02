use std::iter;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering};

use thiserror::Error;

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

/// Names a pattern: from 0 to one below `PatternsConfig::count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatternIndex(pub usize);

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
    /// note pool entry's position, or `EMPTY`.
    slots: Box<[AtomicU16]>,
}

impl TrackState {
    /// No place has this index, so the renderer's range check skips the
    /// track.
    const NO_AUDIO: usize = usize::MAX;

    /// No entry has this position, since the pool is capped below it.
    const EMPTY: u16 = u16::MAX;

    fn new(steps: usize, notes_per_step: usize) -> Self {
        Self {
            audio: AtomicUsize::new(Self::NO_AUDIO),
            slots: iter::repeat_with(|| AtomicU16::new(Self::EMPTY))
                .take(steps * notes_per_step)
                .collect(),
        }
    }
}

/// Shared by both pattern pools. Only the control side stores it.
#[derive(Debug)]
pub(crate) struct PlayerState {
    /// A `PatternIndex`, since no atomic holds one: the pattern the clock
    /// plays from tick 0, or `NONE`.
    active: AtomicUsize,
}

impl PlayerState {
    const NONE: usize = usize::MAX;

    /// Nothing active.
    fn new() -> Self {
        Self {
            active: AtomicUsize::new(Self::NONE),
        }
    }

    fn active(&self) -> Option<PatternIndex> {
        // Relaxed: nothing else is published with it.
        let active = self.active.load(Ordering::Relaxed);
        (active != Self::NONE).then_some(PatternIndex(active))
    }

    /// `pattern` is checked against the pattern count first, so it is never
    /// `NONE`.
    fn store_active(&self, pattern: Option<PatternIndex>) {
        let active = pattern.map_or(Self::NONE, |pattern| pattern.0);
        // Relaxed: nothing else is published with it.
        self.active.store(active, Ordering::Relaxed);
    }
}

/// Only the control side has it; the renderer holds `entries` alone and
/// only reads.
#[derive(Debug)]
struct NotePool {
    entries: Arc<[NoteState]>,
}

impl NotePool {
    /// Every position below `EMPTY` can name an entry.
    const MAX: usize = TrackState::EMPTY as usize;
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

    /// `None` past the last step, or past the last slot of a step.
    pub fn cell(&mut self, step: usize, slot: usize) -> Option<Cell<'_>> {
        // Checked, or slot n of a step would be slot 0 of the next.
        if slot >= self.notes_per_step {
            return None;
        }
        let index = step.checked_mul(self.notes_per_step)?.checked_add(slot)?;
        let slot = self.state.slots.get(index)?;
        Some(Cell {
            slot,
            notes: self.notes,
        })
    }

    /// Deactivates the track: its notes stay but play nothing.
    pub fn clear_audio(&self) {
        // Relaxed: nothing else is published with it.
        self.state
            .audio
            .store(TrackState::NO_AUDIO, Ordering::Relaxed);
    }
}

/// No note was set; the cell is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoteError {
    #[error("every note in the pool is in use")]
    Full,
}

/// A borrowed view for one step's slot in a track: the note there, if any.
#[derive(Debug)]
pub struct Cell<'a> {
    slot: &'a AtomicU16,
    notes: &'a mut NotePool,
}

impl Cell<'_> {
    /// Replaces the note here, or claims a free one from the pool.
    pub fn set(&mut self, velocity: NonZeroU8) -> Result<(), NoteError> {
        let entries = &self.notes.entries;
        // Relaxed: only the control side stores slots.
        let current = self.slot.load(Ordering::Relaxed);
        if current != TrackState::EMPTY {
            let entry = &entries[usize::from(current)];
            entry.velocity.store(velocity.get(), Ordering::Relaxed);
            return Ok(());
        }
        let free = entries
            .iter()
            .position(|entry| entry.velocity.load(Ordering::Relaxed) == 0)
            .ok_or(NoteError::Full)?;
        entries[free]
            .velocity
            .store(velocity.get(), Ordering::Relaxed);
        let index = u16::try_from(free).expect("create caps the pool at NotePool::MAX");
        // Release: the renderer sees the entry's velocity with its position.
        self.slot.store(index, Ordering::Release);
        Ok(())
    }

    /// Empties the cell and frees its note back to the pool.
    pub fn clear(&mut self) {
        // Relaxed: only the control side stores slots.
        let current = self.slot.swap(TrackState::EMPTY, Ordering::Relaxed);
        if current == TrackState::EMPTY {
            return;
        }
        // Emptied first: a renderer that read the position this block finds a
        // free entry, velocity 0, and plays nothing.
        let entry = &self.notes.entries[usize::from(current)];
        entry.velocity.store(0, Ordering::Relaxed);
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
    assert!(notes <= NotePool::MAX, "more notes than a slot can name");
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
