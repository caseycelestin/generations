use std::num::NonZeroU16;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU16};

use rtrb::Producer;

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
    /// Ticks from one step's start to the next.
    step: Tick,
    /// Every track has this many; the pattern lasts `steps` times `step`.
    steps: usize,
    tracks: Box<[TrackState]>,
}

/// Sized at load and never grown, so an edit is a store into a slot.
#[derive(Debug)]
pub(crate) struct TrackState {
    /// The place index of the audio every note plays. A place reloaded
    /// with other audio plays that instead.
    audio: usize,
    notes_per_step: usize,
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
    /// The control side's clone of each loaded pattern, so the renderer's
    /// is never the last.
    places: Box<[Option<Arc<PatternState>>]>,
    producer: Producer<(usize, Arc<PatternState>)>,
}
