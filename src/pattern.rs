use std::iter;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering};

use thiserror::Error;

use crate::audio::Audio;
use crate::clock::{PPQN, TickLength};

/// The same for every pattern, fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct PatternsConfig {
    /// The ticks from one step's start to the next. Above zero.
    pub step_length: TickLength,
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
            step_length: TickLength(PPQN as f64 / 4.0),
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

    /// The renderer's; `None` while deactivated.
    fn audio(&self) -> Option<usize> {
        // Relaxed: nothing else is published with it.
        let audio = self.audio.load(Ordering::Relaxed);
        (audio != Self::NO_AUDIO).then_some(audio)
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
            audio: AtomicUsize::new(Self::NO_AUDIO),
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
    ///
    /// ```no_run
    /// use std::num::NonZeroU8;
    ///
    /// use generations::ChannelLayout;
    ///
    /// let (mut control, _renderer) = generations::create(generations::Config::default());
    /// // Loaded first: a view borrows `control` until it is dropped.
    /// let kick = control
    ///     .audio()
    ///     .load(vec![0.5; 4_800], ChannelLayout::Mono)?;
    ///
    /// let mut patterns = control.patterns();
    /// let mut pattern = patterns.get(0).expect("the default has 4 patterns");
    /// let mut track = pattern.track(0).expect("and 4 tracks");
    /// track.set_audio(&kick);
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

/// No note was set; the cell is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoteError {
    #[error("every note in the pool is in use")]
    Full,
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
    use std::num::NonZeroU8;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::{NoteState, PatternState};
    use crate::clock::TickLength;
    use crate::clock::realtime::TickRange;
    use crate::format::FramePos;
    use crate::voice::Event;

    /// Shares the control side's places and note entries and only reads
    /// them. The rest is set once at `create` and the same for every
    /// pattern, so plain values.
    #[derive(Debug)]
    pub(crate) struct PatternPool {
        places: Box<[Arc<PatternState>]>,
        entries: Arc<[NoteState]>,
        /// The ticks from one step's start to the next.
        step_length: TickLength,
        steps: usize,
        notes_per_step: usize,
    }

    impl PatternPool {
        pub(super) fn new(
            places: Box<[Arc<PatternState>]>,
            entries: Arc<[NoteState]>,
            step_length: TickLength,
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

        /// `None` past the last pattern.
        pub(crate) fn get(&self, index: usize) -> Option<Pattern<'_>> {
            let state = self.places.get(index)?;
            Some(Pattern {
                state,
                entries: &self.entries,
                step_length: self.step_length,
                steps: self.steps,
                notes_per_step: self.notes_per_step,
            })
        }
    }

    /// One note on a step, which gives it its time.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Note {
        /// The place of the audio it plays, its track's.
        pub(crate) audio: usize,
        pub(crate) velocity: NonZeroU8,
    }

    /// A read-only view of one pattern, with the sizes every pattern
    /// shares. Copied, not borrowed, so its iterators outlive it.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Pattern<'a> {
        state: &'a PatternState,
        entries: &'a [NoteState],
        step_length: TickLength,
        steps: usize,
        notes_per_step: usize,
    }

    impl<'a> Pattern<'a> {
        pub(crate) fn step_length(self) -> TickLength {
            self.step_length
        }

        pub(crate) fn steps(self) -> usize {
            self.steps
        }

        /// Each note on `step`, across the tracks.
        pub(crate) fn notes_on(self, step: usize) -> impl Iterator<Item = Note> + 'a {
            let entries = self.entries;
            let notes_per_step = self.notes_per_step;
            let step_start = step * notes_per_step;
            self.state.tracks.iter().flat_map(move |track| {
                // A deactivated track yields no audio, so none of its notes.
                track.audio().into_iter().flat_map(move |audio| {
                    (step_start..step_start + notes_per_step).filter_map(move |slot| {
                        let position = track.note(slot)?;
                        // 0 if cleared since the position was read.
                        let velocity = entries[position].velocity.load(Ordering::Relaxed);
                        Some(Note {
                            audio,
                            velocity: NonZeroU8::new(velocity)?,
                        })
                    })
                })
            })
        }

        /// The steps that start in `range`, each with its frame in the block.
        /// Steps count from tick 0 and stop at the last, so the pattern
        /// plays once.
        fn steps_in(self, range: TickRange) -> impl Iterator<Item = (usize, FramePos)> {
            let length = range.frames.0;
            let ticks = range.end.0 - range.start.0;
            let step_length = self.step_length.0;
            // Half a frame earlier at both ends, so a step goes to the block
            // holding its nearest frame, and to no other.
            let half_frame = if length == 0 {
                0.0
            } else {
                ticks / length as f64 / 2.0
            };
            let window_start = range.start.0 - half_frame;
            let window_end = range.end.0 - half_frame;
            let first = (window_start / step_length).ceil().max(0.0) as usize;
            let last = ((window_end / step_length).ceil().max(0.0) as usize).min(self.steps);
            // Empty when the clock did not move.
            let steps = if length == 0 || ticks <= 0.0 {
                0..0
            } else {
                first..last.max(first)
            };
            steps.map(move |step| {
                let tick = step as f64 * step_length;
                let frame = ((tick - range.start.0) / ticks * length as f64 + 0.5).floor();
                // Inside the block by the window, unless rounding says not.
                (step, FramePos((frame as usize).min(length - 1)))
            })
        }

        /// A play for each note on a step that starts in `range`.
        pub(crate) fn notes(self, range: TickRange) -> impl Iterator<Item = Event> + 'a {
            let entries = self.entries;
            let notes_per_step = self.notes_per_step;
            self.steps_in(range).flat_map(move |(step, offset)| {
                self.state.tracks.iter().flat_map(move |track| {
                    let first = step * notes_per_step;
                    // A deactivated track yields no audio, so none of its
                    // notes.
                    track.audio().into_iter().flat_map(move |audio| {
                        (first..first + notes_per_step).filter_map(move |slot| {
                            let position = track.note(slot)?;
                            // 0 if cleared since the position was read.
                            let velocity = entries[position].velocity.load(Ordering::Relaxed);
                            Some(Event::Play {
                                audio,
                                // No id names a sequenced note.
                                number: 0,
                                offset,
                                velocity: NonZeroU8::new(velocity)?,
                            })
                        })
                    })
                })
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{PatternsConfig, create};
        use super::*;
        use crate::clock::TickPos;
        use crate::format::FrameCount;

        /// One tick a frame, so a frame's number is its tick's distance
        /// from the block's start; steps are the default 240 ticks.
        fn steps_in(start: f64, length: usize) -> Vec<(usize, FramePos)> {
            let (_, patterns) = create(PatternsConfig::default());
            let range = TickRange {
                start: TickPos(start),
                end: TickPos(start + length as f64),
                frames: FrameCount(length),
            };
            let pattern = patterns.get(0).expect("the default has 4 patterns");
            pattern.steps_in(range).collect()
        }

        #[test]
        fn a_block_holds_every_step_that_starts_in_it() {
            let steps = steps_in(0.0, 1000);
            let expected: Vec<(usize, FramePos)> =
                (0..5).map(|step| (step, FramePos(step * 240))).collect();
            assert_eq!(steps, expected);
        }

        #[test]
        fn a_step_on_a_block_edge_plays_in_the_later_block_only() {
            assert_eq!(steps_in(236.0, 4), []);
            assert_eq!(steps_in(240.0, 4), [(1, FramePos(0))]);
        }

        #[test]
        fn a_step_nearer_the_next_blocks_first_frame_plays_there() {
            // Tick 240 is 3.6 frames into the first block: nearer frame 4,
            // the next block's first.
            assert_eq!(steps_in(236.4, 4), []);
            assert_eq!(steps_in(240.4, 4), [(1, FramePos(0))]);
        }

        #[test]
        fn no_step_plays_past_the_last() {
            // The default's 16 steps end at tick 3840.
            assert_eq!(steps_in(3838.0, 4), []);
        }
    }
}
