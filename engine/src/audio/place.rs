//! One audio place as each side keeps it: the control side's record of it,
//! and the audio thread's audio and the voices playing it.

mod state;
mod voice;

use std::sync::Arc;

use self::state::AudioPlaceState;
use self::voice::{PlaceSettings, Voices};
use super::buffer::AudioBuffer;
use super::events::Event;
use crate::format::StereoSample;

/// For each of `count` places, the control side's end and the audio
/// thread's, sharing one state.
pub(super) fn create(
    count: usize,
    voices_per_audio: usize,
) -> (Box<[AudioPlaceControl]>, Box<[AudioPlace]>) {
    let states: Box<[Arc<AudioPlaceState>]> = (0..count)
        .map(|_| Arc::new(AudioPlaceState::new()))
        .collect();
    let controls = states.iter().cloned().map(AudioPlaceControl::new).collect();
    let places = states
        .into_iter()
        .map(|state| AudioPlace::new(state, voices_per_audio))
        .collect();
    (controls, places)
}

/// The control side's: what it holds of one place.
#[derive(Debug)]
pub(super) struct AudioPlaceControl {
    state: Arc<AudioPlaceState>,
}

impl AudioPlaceControl {
    fn new(state: Arc<AudioPlaceState>) -> Self {
        Self { state }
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
        self.voices.handle(event);
    }

    /// Adds each of its sounding voices into `out`. `scratch` is each
    /// voice's working space in turn, as long as `out` at least.
    pub(super) fn render(&mut self, out: &mut [StereoSample], scratch: &mut [StereoSample]) {
        let Some(buffer) = &self.buffer else {
            // Empty: its voices end.
            self.voices.slots.fill(None);
            return;
        };
        // Once a block, so every voice of the place has the same.
        let settings = PlaceSettings {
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

    /// Ends every voice a scheduled play started, through its declick
    /// ramp.
    pub(super) fn stop_scheduled_voices(&mut self) {
        self.voices.stop_scheduled();
    }
}
