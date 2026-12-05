use std::iter;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering};

use thiserror::Error;

use crate::audio::AudioPlaceId;
use crate::clock::{PPQN, TickCount};

/// The same for every pattern, fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct PatternsConfig {
    /// The ticks from one step's start to the next. Above zero.
    pub step_length: TickCount,
    /// How many patterns exist, each always there to be written.
    pub count: usize,
    pub tracks: usize,
    /// Above zero.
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
            step_length: TickCount(PPQN as u32 / 4),
            count: 4,
            tracks: 4,
            steps: 16,
            notes_per_step: 1,
            notes: 256,
        }
    }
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
    /// The place every note plays, or `NO_PLACE` while deactivated. A place
    /// reloaded with other audio plays that instead.
    place: AtomicUsize,
    /// Step after step, `create`'s notes per step to each. A slot holds a
    /// note pool entry's position, or `EMPTY`.
    slots: Box<[AtomicU16]>,
}

impl TrackState {
    /// No place has this index, so `place` reads it as deactivated.
    const NO_PLACE: usize = usize::MAX;

    /// No entry has this position, since the pool is capped below it.
    const EMPTY: u16 = u16::MAX;

    /// The renderer's; `None` while deactivated.
    fn place(&self) -> Option<usize> {
        // Relaxed: nothing else is published with it.
        let place = self.place.load(Ordering::Relaxed);
        (place != Self::NO_PLACE).then_some(place)
    }

    /// The renderer's: the entry slot `index` names, if any.
    fn note(&self, index: usize) -> Option<usize> {
        // Acquire: pairs with `set`'s Release, so the entry's velocity
        // comes with its position.
        let position = self.slots[index].load(Ordering::Acquire);
        (position != Self::EMPTY).then_some(usize::from(position))
    }

    fn new(steps: usize, notes_per_step: usize) -> Self {
        Self {
            place: AtomicUsize::new(Self::NO_PLACE),
            slots: iter::repeat_with(|| AtomicU16::new(Self::EMPTY))
                .take(steps * notes_per_step)
                .collect(),
        }
    }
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
pub struct Patterns {
    /// Made at `create` and never freed: setting a pattern stores into its
    /// place.
    places: Box<[Arc<PatternState>]>,
    notes: NotePool,
    /// The same as the renderer's, to turn a step and note into a slot.
    notes_per_step: usize,
}

impl Patterns {
    /// `None` past the last pattern.
    ///
    /// ```no_run
    /// use std::num::NonZeroU8;
    ///
    /// use generations::ChannelLayout;
    ///
    /// let generations::Created {
    ///     mut control,
    ///     renderer: _renderer,
    ///     ..
    /// } =
    ///     generations::create(generations::Config::default());
    /// // Loaded first: a view borrows `control` until it is dropped.
    /// let mut audio = control.audio().get(0).expect("the default has 8 places");
    /// audio.load(vec![0.5; 4_800], ChannelLayout::Mono)?;
    /// let place = audio.id();
    ///
    /// let mut patterns = control.patterns();
    /// let mut pattern = patterns.get(0).expect("the default has 4 patterns");
    /// let mut track = pattern.track(0).expect("and 4 tracks");
    /// track.set_audio(place);
    ///
    /// // A kick on every beat of a bar of 16ths.
    /// let velocity = NonZeroU8::new(100).expect("not zero");
    /// for step in [0, 4, 8, 12] {
    ///     track.cell(step, 0).expect("16 steps").set(velocity)?;
    /// }
    /// track.cell(12, 0).expect("16 steps").clear();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn get(&mut self, index: usize) -> Option<Pattern<'_>> {
        let state = self.places.get(index)?;
        Some(Pattern {
            state,
            index,
            notes: &mut self.notes,
            notes_per_step: self.notes_per_step,
        })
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

/// Names a place, not its steps, so queueing it plays whatever the
/// pattern holds then. Only [`Patterns`] makes one, so it is always in range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PatternId(usize);

impl PatternId {
    /// The place's number, to save or show; [`Patterns::get`] turns it back.
    pub fn index(self) -> usize {
        self.0
    }
}

/// A borrowed view for editing one pattern, not a handle: patterns always
/// exist, so nothing is held or freed. It borrows the note pool mutably,
/// since every pattern's notes come from it.
#[derive(Debug)]
pub struct Pattern<'a> {
    state: &'a PatternState,
    index: usize,
    notes: &'a mut NotePool,
    notes_per_step: usize,
}

impl Pattern<'_> {
    /// For the sequencer to queue this pattern by, once the view is gone.
    pub fn id(&self) -> PatternId {
        PatternId(self.index)
    }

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
    /// Every note plays whatever `place` holds, from the renderer's next
    /// block.
    pub fn set_audio(&self, place: AudioPlaceId) {
        // Relaxed: nothing else is published with it.
        self.state.place.store(place.index(), Ordering::Relaxed);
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
            .place
            .store(TrackState::NO_PLACE, Ordering::Relaxed);
    }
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
            .ok_or(NoteError::OutOfNotes)?;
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

/// No note was set; the cell is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoteError {
    #[error("every note the patterns can hold is in use")]
    OutOfNotes,
}

pub(crate) fn create(config: PatternsConfig) -> (Patterns, realtime::Patterns) {
    let PatternsConfig {
        step_length,
        count: patterns,
        tracks,
        steps,
        notes_per_step,
        notes,
    } = config;
    assert!(step_length.0 > 0, "a step needs a length above zero");
    assert!(steps > 0, "a pattern needs a step to loop over");
    assert!(notes <= NotePool::MAX, "more notes than a slot can name");
    let entries: Arc<[NoteState]> = iter::repeat_with(NoteState::default).take(notes).collect();
    let places: Box<[Arc<PatternState>]> =
        iter::repeat_with(|| Arc::new(PatternState::new(tracks, steps, notes_per_step)))
            .take(patterns)
            .collect();
    let realtime = realtime::Patterns::new(
        places.clone(),
        Arc::clone(&entries),
        step_length,
        steps,
        notes_per_step,
    );
    let control = Patterns {
        places,
        notes: NotePool { entries },
        notes_per_step,
    };
    (control, realtime)
}

pub(crate) mod realtime {
    use std::num::NonZeroU8;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::{NoteState, PatternState};
    use crate::clock::TickCount;

    /// Shares the control side's places and note entries and only reads
    /// them. The rest is set once at `create` and the same for every
    /// pattern, so plain values.
    #[derive(Debug)]
    pub(crate) struct Patterns {
        places: Box<[Arc<PatternState>]>,
        entries: Arc<[NoteState]>,
        /// The ticks from one step's start to the next.
        step_length: TickCount,
        step_count: usize,
        notes_per_step: usize,
    }

    impl Patterns {
        pub(super) fn new(
            places: Box<[Arc<PatternState>]>,
            entries: Arc<[NoteState]>,
            step_length: TickCount,
            step_count: usize,
            notes_per_step: usize,
        ) -> Self {
            Self {
                places,
                entries,
                step_length,
                step_count,
                notes_per_step,
            }
        }

        pub(crate) fn step_length(&self) -> TickCount {
            self.step_length
        }

        pub(crate) fn step_count(&self) -> usize {
            self.step_count
        }

        /// `None` past the last pattern.
        pub(crate) fn get(&self, index: usize) -> Option<Pattern<'_>> {
            let state = self.places.get(index)?;
            Some(Pattern {
                state,
                entries: &self.entries,
                notes_per_step: self.notes_per_step,
            })
        }
    }

    /// One note on a step, which gives it its time.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Note {
        /// The place it plays, its track's.
        pub(crate) place: usize,
        pub(crate) velocity: NonZeroU8,
    }

    /// A read-only view of one pattern, with the notes per step every
    /// pattern shares. Copied, not borrowed, so its iterators outlive it.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Pattern<'a> {
        state: &'a PatternState,
        entries: &'a [NoteState],
        notes_per_step: usize,
    }

    impl<'a> Pattern<'a> {
        /// Each note on `step`, across the tracks.
        pub(crate) fn notes_on(self, step: usize) -> impl Iterator<Item = Note> + 'a {
            let entries = self.entries;
            let notes_per_step = self.notes_per_step;
            let step_start = step * notes_per_step;
            self.state.tracks.iter().flat_map(move |track| {
                // A deactivated track yields no place, so none of its notes.
                track.place().into_iter().flat_map(move |place| {
                    (step_start..step_start + notes_per_step).filter_map(move |slot| {
                        let position = track.note(slot)?;
                        // 0 if cleared since the position was read.
                        let velocity = entries[position].velocity.load(Ordering::Relaxed);
                        Some(Note {
                            place,
                            velocity: NonZeroU8::new(velocity)?,
                        })
                    })
                })
            })
        }
    }
}
