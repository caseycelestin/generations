use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Shared by the player and the renderer. Only the control side stores it.
#[derive(Debug)]
pub(crate) struct PlayerState {
    /// The pattern the clock plays from tick 0, or `NONE`.
    active: AtomicUsize,
}

impl PlayerState {
    const NONE: usize = usize::MAX;

    /// Nothing active.
    fn new() -> Self {
        Self {
            active: AtomicUsize::new(Self::NONE),
        }
    }

    fn active(&self) -> Option<usize> {
        // Relaxed: nothing else is published with it.
        let active = self.active.load(Ordering::Relaxed);
        (active != Self::NONE).then_some(active)
    }

    /// `index` is checked against the pattern count first, so it is never
    /// `NONE`.
    fn store_active(&self, index: Option<usize>) {
        let active = index.unwrap_or(Self::NONE);
        // Relaxed: nothing else is published with it.
        self.active.store(active, Ordering::Relaxed);
    }
}

/// Which pattern the clock plays. Every change is heard from the renderer's
/// next block.
#[derive(Debug)]
pub struct Player {
    state: Arc<PlayerState>,
    /// To refuse an index past the last pattern.
    patterns: usize,
}
