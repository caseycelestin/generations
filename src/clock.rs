use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// Ticks per quarter note. 960 splits into triplets and quintuplets, and a
/// tick (about 0.5 ms at 120 BPM) is finer than a press can be heard to land.
pub const PPQN: u64 = 960;

/// The one clock, made at `create` and held by both sides for the whole run.
#[derive(Debug)]
pub(crate) struct ClockState {
    /// Beats per minute as `f64` bits. The latest store wins, heard from the
    /// renderer's next block.
    tempo: AtomicU64,
}

#[derive(Debug)]
pub struct Clock {
    state: Arc<ClockState>,
}

impl Clock {
    pub fn start(&self) {
        todo!()
    }

    pub fn set_tempo(&self, bpm: f64) {
        todo!()
    }
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use super::ClockState;

    #[derive(Debug)]
    pub(crate) struct Clock {
        state: Arc<ClockState>,
    }
}
