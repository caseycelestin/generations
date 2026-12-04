use crate::audio::AudioPool;
use crate::clock::Clock;
use crate::inputs::Inputs;
use crate::pattern::PatternPool;
use crate::recording::Recorders;
use crate::sequencer::Sequencer;
use crate::voice::Voices;

/// One per renderer; an app shares it its own way. Everything done here or
/// on a handle or view takes effect at the renderer's next block.
#[derive(Debug)]
pub struct Control {
    inputs: Inputs,
    pool: AudioPool,
    recorders: Recorders,
    clock: Clock,
    patterns: PatternPool,
    voices: Voices,
    sequencer: Sequencer,
}

impl Control {
    pub(crate) fn new(
        inputs: Inputs,
        pool: AudioPool,
        recorders: Recorders,
        clock: Clock,
        patterns: PatternPool,
        voices: Voices,
        sequencer: Sequencer,
    ) -> Self {
        Self {
            inputs,
            pool,
            recorders,
            clock,
            patterns,
            voices,
            sequencer,
        }
    }

    pub fn audio(&mut self) -> &mut AudioPool {
        &mut self.pool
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

    pub fn patterns(&mut self) -> &mut PatternPool {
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
