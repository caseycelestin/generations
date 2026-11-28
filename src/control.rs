use crate::audio::AudioPool;
use crate::clock::Clock;
use crate::inputs::Inputs;
use crate::recording::Recorders;

/// One per renderer; an app shares it its own way. Everything done here or
/// on a handle takes effect at the renderer's next block.
#[derive(Debug)]
pub struct Control {
    inputs: Inputs,
    pool: AudioPool,
    recorders: Recorders,
    clock: Clock,
}

impl Control {
    pub(crate) fn new(inputs: Inputs, pool: AudioPool, recorders: Recorders, clock: Clock) -> Self {
        Self {
            inputs,
            pool,
            recorders,
            clock,
        }
    }

    pub fn audio(&mut self) -> &mut AudioPool {
        &mut self.pool
    }

    pub fn inputs(&mut self) -> &mut Inputs {
        &mut self.inputs
    }

    pub fn recorders(&mut self) -> &mut Recorders {
        &mut self.recorders
    }

    /// Shared, unlike the others: its verbs only store atomics.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}
