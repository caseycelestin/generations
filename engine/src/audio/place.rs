//! One audio place as each side keeps it: the control side's record of it,
//! and the audio thread's audio and the voices playing it.

mod state;
mod voice;

use std::num::NonZeroU8;
use std::sync::Arc;

use thiserror::Error;

use self::state::AudioPlaceState;
use self::voice::{PlaceSettings, Voices};
use super::buffer::AudioBuffer;
use super::events::{Event, StartedBy};
use crate::clock::TickRange;
use crate::format::{FrameCount, FramePos, StereoSample};
use crate::time::{TickCount, TickPos};

/// For each of `count` places, the control side's end and the audio
/// thread's, sharing one state.
pub(super) fn create(
    count: usize,
    voices_per_audio: usize,
    scheduled_per_audio: usize,
) -> (Box<[AudioPlaceControl]>, Box<[AudioPlace]>) {
    let states: Box<[Arc<AudioPlaceState>]> = (0..count)
        .map(|_| Arc::new(AudioPlaceState::new(scheduled_per_audio)))
        .collect();
    let controls = states.iter().cloned().map(AudioPlaceControl::new).collect();
    let places = states
        .into_iter()
        .map(|state| AudioPlace::new(state, voices_per_audio))
        .collect();
    (controls, places)
}

/// The control side's: what it holds of one place, and the checks on its
/// points.
#[derive(Debug)]
pub(super) struct AudioPlaceControl {
    state: Arc<AudioPlaceState>,
    /// Its audio in frames, 0 while empty, to check its points against.
    /// Not shared: the renderer goes by the buffer it holds.
    length: FrameCount,
}

impl AudioPlaceControl {
    fn new(state: Arc<AudioPlaceState>) -> Self {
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
        self.state.set_start(FramePos(0));
        self.state.set_end(FramePos(0) + frames);
        self.state.set_looping(false);
    }

    /// Refused past the end.
    pub(super) fn set_start(&self, start: FramePos) -> Result<(), PointError> {
        if start > self.state.end() {
            return Err(PointError::StartPastEnd);
        }
        self.state.set_start(start);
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
        self.state.set_end(end);
        Ok(())
    }

    pub(super) fn set_looping(&self, looping: bool) {
        self.state.set_looping(looping);
    }

    pub(super) fn scheduled_count(&self) -> usize {
        self.state.scheduled_count()
    }

    pub(super) fn scheduled_at(&self, index: usize) -> TickPos {
        self.state.scheduled(index).at()
    }

    pub(super) fn set_scheduled_at(&self, index: usize, at: TickPos) {
        self.state.scheduled(index).set_at(at);
    }

    pub(super) fn scheduled_velocity(&self, index: usize) -> NonZeroU8 {
        self.state.scheduled(index).velocity()
    }

    pub(super) fn set_scheduled_velocity(&self, index: usize, velocity: NonZeroU8) {
        self.state.scheduled(index).set_velocity(velocity);
    }

    pub(super) fn scheduled_looping(&self, index: usize) -> bool {
        self.state.scheduled(index).looping()
    }

    pub(super) fn set_scheduled_looping(&self, index: usize, looping: bool) {
        self.state.scheduled(index).set_looping(looping);
    }

    pub(super) fn scheduled_loop_length(&self, index: usize) -> TickCount {
        self.state.scheduled(index).loop_length()
    }

    /// Refused at zero.
    pub(super) fn set_scheduled_loop_length(
        &self,
        index: usize,
        length: TickCount,
    ) -> Result<(), LoopLengthError> {
        if length.0 == 0 {
            return Err(LoopLengthError::Zero);
        }
        self.state.scheduled(index).set_loop_length(length);
        Ok(())
    }

    pub(super) fn scheduled_active(&self, index: usize) -> bool {
        self.state.scheduled(index).active()
    }

    pub(super) fn set_scheduled_active(&self, index: usize, active: bool) {
        self.state.scheduled(index).set_active(active);
    }

    /// Held to 0.0 through 1.0; a NaN is silence, since on the audio
    /// thread it would spread to the whole mix.
    pub(super) fn set_level(&self, level: f32) {
        let level = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        self.state.set_level(level);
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

/// Nothing was set; the slot's loop length is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LoopLengthError {
    #[error("a loop is at least one tick long")]
    Zero,
}

/// The audio thread's. Used only there.
#[derive(Debug)]
pub(super) struct AudioPlace {
    buffer: Option<AudioBuffer>,
    state: Arc<AudioPlaceState>,
    voices: Voices,
}

impl AudioPlace {
    fn new(state: Arc<AudioPlaceState>, voice_count: usize) -> Self {
        Self {
            buffer: None,
            state,
            voices: Voices::new(voice_count),
        }
    }

    /// Hands back what it held rather than dropping it, so it is freed
    /// on the control side. Ends its voices: a playhead may be past
    /// the new audio's end.
    pub(super) fn replace(&mut self, buffer: Option<AudioBuffer>) -> Option<AudioBuffer> {
        self.voices.slots.fill(None);
        std::mem::replace(&mut self.buffer, buffer)
    }

    /// One play or stop for this place.
    pub(super) fn handle(&mut self, event: Event) {
        self.voices.handle(event, self.state.start());
    }

    /// Starts a voice for each time an active slot's tick, or a looping
    /// slot's repeat of it, falls in `range`, reading the shared slots
    /// directly.
    pub(super) fn play_scheduled(&mut self, range: TickRange) {
        for index in 0..self.state.scheduled_count() {
            for event in self.scheduled_events(index, range) {
                self.voices.handle(event, self.state.start());
            }
        }
    }

    /// Slot `index`'s plays that fall in `range`: none, one, or more than
    /// one for a loop shorter than the range. Holds no borrow of the place,
    /// so its voices can be handed each.
    fn scheduled_events(
        &self,
        index: usize,
        range: TickRange,
    ) -> impl Iterator<Item = Event> + use<> {
        let slot = self.state.scheduled(index);
        todo!();
        #[allow(unreachable_code)]
        std::iter::empty()
    }

    /// Adds each of its sounding voices into `out`. `scratch` is each
    /// voice's working space in turn, as long as `out` at least.
    pub(super) fn render(&mut self, out: &mut [StereoSample], scratch: &mut [StereoSample]) {
        let Some(buffer) = &self.buffer else {
            // Empty: its voices end.
            self.voices.slots.fill(None);
            return;
        };
        // Once a block, so every voice of the place stops or goes back
        // at the same frame.
        let settings = PlaceSettings {
            loop_start: self.state.looping().then(|| self.state.start()),
            end: self.state.end(),
            level: self.state.level(),
        };
        for slot in self.voices.slots.iter_mut() {
            if let Some(voice) = slot
                && !voice.render(out, scratch, buffer, settings)
            {
                *slot = None;
            }
        }
    }

    /// Ends every voice the sequencer started.
    pub(super) fn stop_sequencer_voices(&mut self) {
        for slot in self.voices.slots.iter_mut() {
            if slot.is_some_and(|voice| voice.started_by == StartedBy::Sequencer) {
                *slot = None;
            }
        }
    }

    /// Ends every voice a scheduled slot started.
    pub(super) fn stop_scheduled_voices(&mut self) {
        for slot in self.voices.slots.iter_mut() {
            if slot.is_some_and(|voice| voice.started_by == StartedBy::Scheduled) {
                *slot = None;
            }
        }
    }
}
