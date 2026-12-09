use crate::audio::AudioHandle;
use crate::clock::ClockHandle;
use crate::inputs::Inputs;
use crate::pattern::Patterns;
use crate::recording::Recorders;
use crate::sequencer::Sequencer;

/// One per renderer; an app shares it its own way. Everything done here or
/// on a view takes effect at the renderer's next block.
#[derive(Debug)]
pub struct Control {
    inputs: Inputs,
    audio: AudioHandle,
    recorders: Recorders,
    clock: ClockHandle,
    patterns: Patterns,
    sequencer: Sequencer,
}

impl Control {
    pub(crate) fn new(
        inputs: Inputs,
        audio: AudioHandle,
        recorders: Recorders,
        clock: ClockHandle,
        patterns: Patterns,
        sequencer: Sequencer,
    ) -> Self {
        Self {
            inputs,
            audio,
            recorders,
            clock,
            patterns,
            sequencer,
        }
    }

    pub fn audio(&mut self) -> &mut AudioHandle {
        &mut self.audio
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
    pub fn clock(&self) -> &ClockHandle {
        &self.clock
    }

    /// Shared, like the clock.
    pub fn sequencer(&self) -> &Sequencer {
        &self.sequencer
    }
}
