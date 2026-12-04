use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use thiserror::Error;

/// The capture device's channels an input reads, counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputChannels {
    pub left: usize,
    pub right: usize,
}

/// No pair packs to it, since no capture device has `u32::MAX` channels.
const NO_CHANNELS: u64 = u64::MAX;

#[derive(Debug)]
pub(crate) struct InputState {
    /// Left in the high half, right in the low, so a change is one store
    /// and the renderer never reads half of one; or `NO_CHANNELS`. A mono
    /// source names the same channel twice.
    channels: AtomicU64,
    /// Off when the input opens, so an open mic is not heard until asked for.
    monitoring: AtomicBool,
}

impl InputState {
    fn new() -> Self {
        Self {
            channels: AtomicU64::new(NO_CHANNELS),
            monitoring: AtomicBool::new(false),
        }
    }

    /// `None` reads no channels. Channels are checked against the capture
    /// device first, so each fits a `u32`.
    fn set_channels(&self, channels: Option<InputChannels>) {
        let packed = match channels {
            Some(channels) => (channels.left as u64) << 32 | channels.right as u64,
            None => NO_CHANNELS,
        };
        // Relaxed: the pair is one value, and nothing else is published with it.
        self.channels.store(packed, Ordering::Relaxed);
    }

    fn channels(&self) -> Option<InputChannels> {
        let packed = self.channels.load(Ordering::Relaxed);
        if packed == NO_CHANNELS {
            return None;
        }
        Some(InputChannels {
            left: (packed >> 32) as usize,
            right: (packed & u64::from(u32::MAX)) as usize,
        })
    }
}

/// Nothing was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InputError {
    /// Past the capture device's channels.
    #[error("no such channel")]
    NoSuchChannel,
}

#[derive(Debug)]
pub struct Inputs {
    states: Box<[Arc<InputState>]>,
    /// The capture device's, so `open` can refuse channels past it.
    capture_channels: usize,
}

impl Inputs {
    /// `None` past the last input.
    pub fn get(&self, index: usize) -> Option<Input<'_>> {
        let state = self.states.get(index)?;
        Some(Input {
            state,
            capture_channels: self.capture_channels,
        })
    }
}

/// A borrowed view for setting one input, not a handle: inputs always
/// exist, so nothing is held or freed.
#[derive(Debug)]
pub struct Input<'a> {
    state: &'a InputState,
    /// The capture device's, so channels past it are refused.
    capture_channels: usize,
}

impl Input<'_> {
    /// Read from the renderer's next block.
    pub fn set_channels(&self, channels: InputChannels) -> Result<(), InputError> {
        if channels.left.max(channels.right) >= self.capture_channels {
            return Err(InputError::NoSuchChannel);
        }
        self.state.set_channels(Some(channels));
        Ok(())
    }

    /// Silent from the renderer's next block.
    pub fn clear_channels(&self) {
        self.state.set_channels(None);
    }

    /// Heard through the main out from the renderer's next block, while the
    /// input has channels.
    pub fn set_monitoring(&self, on: bool) {
        self.state.monitoring.store(on, Ordering::Relaxed);
    }
}

pub(crate) fn create(count: usize, capture_channels: usize) -> (Inputs, realtime::Inputs) {
    let states: Box<[Arc<InputState>]> = (0..count).map(|_| Arc::new(InputState::new())).collect();
    let realtime = realtime::Inputs::new(states.clone(), capture_channels);
    let inputs = Inputs {
        states,
        capture_channels,
    };
    (inputs, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::{InputState, Lifecycle};
    use crate::format::StereoSample;

    #[derive(Debug)]
    pub(crate) struct Input {
        state: Arc<InputState>,
        /// Samples per capture frame.
        capture_channels: usize,
    }

    impl Input {
        /// True if the block is rendered.
        fn advance_lifecycle(&self) -> bool {
            let lifecycle = &self.state.lifecycle;
            // Acquire takes the channels `open` wrote.
            match Lifecycle::from_u8(lifecycle.load(Ordering::Acquire)) {
                Lifecycle::Open => true,
                // A plain store: only the renderer moves a state out of
                // `CloseRequested`. Release: the channels are no longer
                // read, so `open` may rewrite them.
                Lifecycle::CloseRequested => {
                    lifecycle.store(Lifecycle::Idle as u8, Ordering::Release);
                    false
                }
                Lifecycle::Idle => false,
            }
        }

        /// Called every block, so opens and closes land on block boundaries.
        /// Silence unless open, so a stale `scratch` is never heard.
        pub(crate) fn render(&self, capture: &[f32], scratch: &mut [StereoSample]) {
            if !self.advance_lifecycle() {
                scratch.fill([0.0; 2]);
                return;
            }
            // Relaxed: `advance_lifecycle`'s Acquire already took them.
            let left = self.state.left.load(Ordering::Relaxed);
            let right = self.state.right.load(Ordering::Relaxed);
            let frames = capture.chunks_exact(self.capture_channels);
            for (into, frame) in scratch.iter_mut().zip(frames) {
                *into = [frame[left], frame[right]];
            }
        }

        pub(crate) fn monitoring(&self) -> bool {
            self.state.monitoring.load(Ordering::Relaxed)
        }
    }

    #[derive(Debug)]
    pub(crate) struct Inputs {
        inputs: Box<[Input]>,
    }

    impl Inputs {
        pub(crate) fn new(states: Box<[Arc<InputState>]>, capture_channels: usize) -> Self {
            let inputs = states
                .into_iter()
                .map(|state| Input {
                    state,
                    capture_channels,
                })
                .collect();
            Self { inputs }
        }

        pub(crate) fn iter(&self) -> impl Iterator<Item = &Input> {
            self.inputs.iter()
        }
    }
}
