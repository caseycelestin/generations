use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use thiserror::Error;

/// The most inputs `create` makes, so any input's index fits the 27 bits a
/// recorder packs it into. A ceiling of the packing, not advice: capture
/// channels and the time each block has run out far sooner.
pub const MAX_INPUTS: usize = 1 << 27;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct InputsConfig {
    /// How many inputs can be open at once; at most [`MAX_INPUTS`].
    pub count: usize,
}

/// None, for tests and examples without an input device.
impl Default for InputsConfig {
    fn default() -> Self {
        Self { count: 0 }
    }
}

/// The capture device's channels an input reads, counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputChannels {
    pub left: usize,
    pub right: usize,
}

#[derive(Debug)]
pub(crate) struct InputState {
    /// Left in the high half, right in the low, so a change is one store
    /// and the renderer never reads half of one; or `NO_CHANNELS`. A mono
    /// source names the same channel twice.
    channels: AtomicU64,
    /// Off at `create`, so no mic is heard until asked for; nothing resets it.
    monitoring: AtomicBool,
}

impl InputState {
    /// No pair packs to it, since no capture device has `u32::MAX` channels.
    const NO_CHANNELS: u64 = u64::MAX;

    fn new() -> Self {
        Self {
            channels: AtomicU64::new(Self::NO_CHANNELS),
            monitoring: AtomicBool::new(false),
        }
    }

    /// `None` reads no channels. Channels are checked against the capture
    /// device first, so each fits a `u32`.
    fn set_channels(&self, channels: Option<InputChannels>) {
        let packed = match channels {
            Some(channels) => (channels.left as u64) << 32 | channels.right as u64,
            None => Self::NO_CHANNELS,
        };
        // Relaxed: the pair is one value, and nothing else is published with it.
        self.channels.store(packed, Ordering::Relaxed);
    }

    fn channels(&self) -> Option<InputChannels> {
        let packed = self.channels.load(Ordering::Relaxed);
        if packed == Self::NO_CHANNELS {
            return None;
        }
        Some(InputChannels {
            left: (packed >> 32) as usize,
            right: (packed & u64::from(u32::MAX)) as usize,
        })
    }
}

#[derive(Debug)]
pub struct Inputs {
    states: Box<[Arc<InputState>]>,
    /// The capture device's, handed to each view to refuse channels past it.
    capture_channels: usize,
}

impl Inputs {
    /// `None` past the last input.
    ///
    /// ```no_run
    /// use generations::InputChannels;
    ///
    /// // A mono device, with one input.
    /// let generations::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = generations::create(generations::Config {
    ///     capture_channels: 1,
    ///     inputs: generations::InputsConfig { count: 1 },
    ///     ..generations::Config::default()
    /// });
    /// let input = control.inputs().get(0).expect("one input");
    /// // Mono: the same channel on both sides.
    /// input.set_channels(InputChannels { left: 0, right: 0 })?;
    /// input.set_monitoring(true);
    ///
    /// // A duplex callback would own the renderer: a period of capture in,
    /// // the same frames out.
    /// renderer.render(&[0.0; 512], &mut [0.0; 512 * 2]);
    ///
    /// // Silent from the renderer's next block; monitoring stays on.
    /// input.clear_channels();
    /// renderer.render(&[0.0; 512], &mut [0.0; 512 * 2]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn get(&self, index: usize) -> Option<Input<'_>> {
        let state = self.states.get(index)?;
        Some(Input {
            state,
            index,
            capture_channels: self.capture_channels,
        })
    }
}

/// Names a place, not its channels, so a tap on it records whatever the
/// input reads then. Only [`Inputs`] makes one, so it is always in range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputId(usize);

impl InputId {
    /// For the renderer, which names inputs by the places that exist, and
    /// for reading one back from a recorder's packed state.
    pub(crate) fn new(index: usize) -> Self {
        Self(index)
    }

    /// The place's number, to save or show; [`Inputs::get`] turns it back.
    pub fn index(self) -> usize {
        self.0
    }
}

/// A borrowed view for setting one input, not a handle: inputs always
/// exist, so nothing is held or freed.
#[derive(Debug)]
pub struct Input<'a> {
    state: &'a InputState,
    index: usize,
    /// The capture device's, so channels past it are refused.
    capture_channels: usize,
}

impl Input<'_> {
    /// For a recorder to tap this input by, once the view is gone.
    pub fn id(&self) -> InputId {
        InputId(self.index)
    }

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

/// Nothing was set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InputError {
    /// Past the capture device's channels.
    #[error("no such channel")]
    NoSuchChannel,
}

pub(crate) fn create(config: InputsConfig, capture_channels: usize) -> (Inputs, realtime::Inputs) {
    let InputsConfig { count } = config;
    assert!(count <= MAX_INPUTS, "more inputs than MAX_INPUTS");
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

    use super::InputState;
    use crate::format::StereoSample;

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

    #[derive(Debug)]
    pub(crate) struct Input {
        state: Arc<InputState>,
        /// Samples per capture frame.
        capture_channels: usize,
    }

    impl Input {
        /// Called every block, so a change of channels lands on a block
        /// boundary. Silence while it has none, so a stale `scratch` is
        /// never heard.
        pub(crate) fn render(&self, capture: &[f32], scratch: &mut [StereoSample]) {
            let Some(channels) = self.state.channels() else {
                scratch.fill([0.0; 2]);
                return;
            };
            let frames = capture.chunks_exact(self.capture_channels);
            for (into, frame) in scratch.iter_mut().zip(frames) {
                *into = [frame[channels.left], frame[channels.right]];
            }
        }

        pub(crate) fn monitoring(&self) -> bool {
            self.state.monitoring.load(Ordering::Relaxed)
        }
    }
}
