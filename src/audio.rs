use std::sync::Arc;

use rtrb::{Consumer, Producer, RingBuffer};
use thiserror::Error;

use crate::format::ChannelLayout;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct AudioConfig {
    /// How many audio can be loaded at once.
    pub count: usize,
    /// Voices each loaded audio has of its own. Above zero.
    pub voices: usize,
    /// Plays and stops that can wait between two blocks.
    pub voice_events: usize,
    /// Loads and clears that can wait between two blocks.
    pub load_events: usize,
}

/// Small sizes for tests and examples: a little loaded audio.
impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            count: 8,
            voices: 4,
            voice_events: 256,
            load_events: 8,
        }
    }
}

#[derive(Debug)]
pub(crate) struct AudioBuffer {
    pub(crate) samples: Vec<f32>,
    pub(crate) layout: ChannelLayout,
}

/// Nothing was loaded; the samples come back in it.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("the samples end part-way through a frame")]
    PartFrame(Vec<f32>),
    #[error("every place for loaded audio is held")]
    Full(Vec<f32>),
}

impl LoadError {
    pub fn into_samples(self) -> Vec<f32> {
        match self {
            Self::PartFrame(samples) | Self::Full(samples) => samples,
        }
    }
}

#[derive(Debug)]
pub struct Audio {
    loads: Producer<(usize, Arc<AudioBuffer>)>,
    /// One per message sent: what the renderer replaced, dropped here.
    returns: Consumer<Option<Arc<AudioBuffer>>>,
    count: usize,
}

impl Audio {
    fn new(
        loads: Producer<(usize, Arc<AudioBuffer>)>,
        returns: Consumer<Option<Arc<AudioBuffer>>>,
        count: usize,
    ) -> Self {
        Self {
            loads,
            returns,
            count,
        }
    }

    /// `None` past the last place.
    pub fn get(&mut self, index: usize) -> Option<AudioPlace<'_>> {
        (index < self.count).then_some(AudioPlace { audio: self, index })
    }
}

/// A borrowed view for loading one place, not a handle: places always
/// exist, so nothing is held or freed.
#[derive(Debug)]
pub struct AudioPlace<'a> {
    audio: &'a mut Audio,
    index: usize,
}

pub(crate) fn create(config: AudioConfig) -> (Audio, realtime::Audio) {
    let count = config.count;
    let (loads_control, loads_realtime) = RingBuffer::new(config.load_events);
    let (returns_realtime, returns_control) = RingBuffer::new(config.load_events);
    let realtime = realtime::Audio::new(count, loads_realtime, returns_realtime);
    (Audio::new(loads_control, returns_control, count), realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use rtrb::{Consumer, Producer};

    use super::AudioBuffer;

    #[derive(Debug)]
    struct AudioPlace {
        buffer: Option<Arc<AudioBuffer>>,
    }

    impl AudioPlace {
        fn new() -> Self {
            Self { buffer: None }
        }

        fn load(&mut self, buffer: Arc<AudioBuffer>) {
            self.buffer = Some(buffer);
        }
    }

    #[derive(Debug)]
    pub(crate) struct Audio {
        /// In `create`'s order, so a message's index names the same audio
        /// on both sides; never resized.
        audio: Box<[AudioPlace]>,
        loads: Consumer<(usize, Arc<AudioBuffer>)>,
        /// Never full: the control side sends only while it has room for
        /// every reply.
        returns: Producer<Option<Arc<AudioBuffer>>>,
    }

    impl Audio {
        pub(super) fn new(
            count: usize,
            loads: Consumer<(usize, Arc<AudioBuffer>)>,
            returns: Producer<Option<Arc<AudioBuffer>>>,
        ) -> Self {
            let audio = (0..count).map(|_| AudioPlace::new()).collect();
            Self {
                audio,
                loads,
                returns,
            }
        }

        /// Takes in every buffer loaded since the last block.
        pub(crate) fn receive(&mut self) {
            while let Ok((index, buffer)) = self.loads.pop() {
                let audio = &mut self.audio[index];
                // The control side refills an audio only once this side has
                // dropped its buffer, so nothing is dropped here.
                debug_assert!(audio.buffer.is_none(), "a loaded audio is refilled");
                audio.load(buffer);
            }
        }

        /// `None` from the block its audio is unloaded in, so a voice of it
        /// ends before the place can be loaded again.
        pub(crate) fn buffer(&self, place: usize) -> Option<&AudioBuffer> {
            self.audio[place].buffer.as_deref()
        }
    }
}
