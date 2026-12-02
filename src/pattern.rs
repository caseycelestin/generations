use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU64, AtomicUsize, Ordering};

use crate::clock::Tick;

/// A place in the note pool every pattern shares. Never 0, so a slot
/// stores 0 for empty and `Option<NoteIndex>` stays two bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteIndex(NonZeroU16);

/// An entry in the note pool. Atomic since a freed entry is reused while
/// the renderer may still be reading it; its fields go into one atomic as
/// they grow, so a read never mixes two notes.
#[derive(Debug)]
pub(crate) struct NoteState {
    /// 0 is a free entry, found by scanning, so no note is silent.
    velocity: AtomicU8,
}

#[derive(Debug)]
pub(crate) struct PatternState {
    /// A `Tick`'s `f64` bits, since no atomic holds a float: the ticks from
    /// one step's start to the next.
    step: AtomicU64,
    /// Every track uses this many; the pattern lasts `steps` times `step`.
    steps: AtomicUsize,
    tracks: Box<[TrackState]>,
}

impl PatternState {
    fn step(&self) -> Tick {
        Tick(f64::from_bits(self.step.load(Ordering::Relaxed)))
    }

    fn store_step(&self, step: Tick) {
        // Relaxed: nothing else is published with it.
        self.step.store(step.0.to_bits(), Ordering::Relaxed);
    }
}

/// Sized at `create` for the most steps and notes per step, so an edit is
/// a store into a slot. Changing `notes_per_step` moves every note to
/// another step, so it clears the track.
#[derive(Debug)]
pub(crate) struct TrackState {
    /// The place index of the audio every note plays. A place reloaded
    /// with other audio plays that instead.
    audio: AtomicUsize,
    notes_per_step: AtomicUsize,
    /// Step after step, `notes_per_step` slots to each. A slot holds a
    /// `NoteIndex`, or 0 when empty.
    slots: Box<[AtomicU16]>,
}

/// Only the control side has it; the renderer holds `notes` alone and
/// only reads.
#[derive(Debug)]
struct NotePool {
    /// `NoteIndex` n is entry n - 1, since no index is 0.
    notes: Arc<[NoteState]>,
}

#[derive(Debug)]
pub struct PatternPool {
    /// Made at `create`, each sized for the largest pattern; a load reuses
    /// a free one.
    places: Box<[Arc<PatternState>]>,
}
