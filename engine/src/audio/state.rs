//! An audio place's state: what both sides hold of it, in atomics, and the
//! control side's entry, its only writer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use thiserror::Error;

use crate::format::{FrameCount, FramePos};

/// One place's settings, stored by the control side and read by the
/// renderer each block. The control side keeps the start at or before
/// the end and the end inside the audio; a load sets them to the whole of
/// the new audio and turns looping off.
#[derive(Debug)]
pub(super) struct AudioPlaceState {
    /// The frame a voice plays from.
    start: AtomicUsize,
    /// One past the last frame a voice plays.
    end: AtomicUsize,
    /// Whether a voice at the end goes back to the start instead of ending.
    looping: AtomicBool,
}

impl AudioPlaceState {
    /// An empty place has no frames.
    pub(super) fn new() -> Self {
        Self {
            start: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            looping: AtomicBool::new(false),
        }
    }

    // Relaxed throughout, here and where the entry stores: each value is a
    // whole change on its own.

    pub(super) fn start(&self) -> FramePos {
        FramePos(self.start.load(Ordering::Relaxed))
    }

    pub(super) fn end(&self) -> FramePos {
        FramePos(self.end.load(Ordering::Relaxed))
    }

    pub(super) fn looping(&self) -> bool {
        self.looping.load(Ordering::Relaxed)
    }
}

/// What the control side holds of one place.
#[derive(Debug)]
pub(super) struct AudioPlaceEntry {
    state: Arc<AudioPlaceState>,
    /// Its audio in frames, 0 while empty, to check its points against.
    /// Not shared: the renderer goes by the buffer it holds.
    length: FrameCount,
}

impl AudioPlaceEntry {
    pub(super) fn new(state: Arc<AudioPlaceState>) -> Self {
        Self {
            state,
            length: FrameCount(0),
        }
    }

    /// For audio of `frames` newly held, or none: its length, and its
    /// settings back to playing it whole and once. The renderer sees the
    /// settings a block before the audio at most.
    pub(super) fn reset(&mut self, frames: FrameCount) {
        self.length = frames;
        self.state.start.store(0, Ordering::Relaxed);
        self.state.end.store(frames.0, Ordering::Relaxed);
        self.state.looping.store(false, Ordering::Relaxed);
    }

    /// Refused past the end.
    pub(super) fn set_start(&self, start: FramePos) -> Result<(), PointError> {
        if start > self.state.end() {
            return Err(PointError::StartPastEnd);
        }
        self.state.start.store(start.0, Ordering::Relaxed);
        Ok(())
    }

    /// Refused before the start, or past the audio's last frame.
    pub(super) fn set_end(&self, end: FramePos) -> Result<(), PointError> {
        if end < self.state.start() {
            return Err(PointError::StartPastEnd);
        }
        if end.0 > self.length.0 {
            return Err(PointError::PastAudio);
        }
        self.state.end.store(end.0, Ordering::Relaxed);
        Ok(())
    }

    pub(super) fn set_looping(&self, looping: bool) {
        self.state.looping.store(looping, Ordering::Relaxed);
    }
}

/// Nothing was set; the place's points are as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PointError {
    #[error("the start would be past the end")]
    StartPastEnd,
    #[error("the end would be past the audio's last frame")]
    PastAudio,
}
