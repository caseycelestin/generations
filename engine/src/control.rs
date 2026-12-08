use crate::audio::Audio;
use crate::audio::voice::Voices;
use crate::clock::Clock;
use crate::inputs::Inputs;
use crate::pattern::Patterns;
use crate::recording::Recorders;
use crate::sequencer::Sequencer;

/// One per renderer; an app shares it its own way. Everything done here or
/// on a view takes effect at the renderer's next block.
#[derive(Debug)]
pub struct Control {
    inputs: Inputs,
    audio: Audio,
    recorders: Recorders,
    clock: Clock,
    patterns: Patterns,
    voices: Voices,
    sequencer: Sequencer,
}

impl Control {
    pub(crate) fn new(
        inputs: Inputs,
        audio: Audio,
        recorders: Recorders,
        clock: Clock,
        patterns: Patterns,
        voices: Voices,
        sequencer: Sequencer,
    ) -> Self {
        Self {
            inputs,
            audio,
            recorders,
            clock,
            patterns,
            voices,
            sequencer,
        }
    }

    pub fn audio(&mut self) -> &mut Audio {
        &mut self.audio
    }

    pub fn voices(&mut self) -> &mut Voices {
        &mut self.voices
    }

    pub fn inputs(&mut self) -> &mut Inputs {
        &mut self.inputs
    }

    pub fn recorders(&mut self) -> &mut Recorders {
        &mut self.recorders
    }

    pub fn patterns(&mut self) -> &mut Patterns {
        &mut self.patterns
    }

    /// Shared, unlike the others: its verbs only store atomics.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Shared, like the clock.
    pub fn sequencer(&self) -> &Sequencer {
        &self.sequencer
    }
}
