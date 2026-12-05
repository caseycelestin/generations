use std::sync::Arc;

use rtrb::{Producer, RingBuffer};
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
}

/// Small sizes for tests and examples: a little loaded audio.
impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            count: 8,
            voices: 4,
            voice_events: 256,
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
    producer: Producer<(usize, Arc<AudioBuffer>)>,
}

impl Audio {
    fn new(producer: Producer<(usize, Arc<AudioBuffer>)>) -> Self {
        Self { producer }
    }

    /// The engine holds `samples` until the audio is unloaded; a refused
    /// load hands them back.
    ///
    /// ```no_run
    /// use generations::ChannelLayout;
    ///
    /// let generations::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = generations::create(generations::Config::default());
    /// let pluck = control
    ///     .audio()
    ///     .load(vec![0.5; 48_000], ChannelLayout::Mono)?;
    /// let voice = control.voices().play(&pluck)?;
    ///
    /// // Heard from the renderer's next block until it is stopped.
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// control.voices().stop(voice)?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(&mut self, samples: Vec<f32>, layout: ChannelLayout) -> Result<Audio, LoadError> {
        if !samples.len().is_multiple_of(layout.count()) {
            return Err(LoadError::PartFrame(samples));
        }
        todo!()
    }
}

pub(crate) fn create(config: AudioConfig) -> (Audio, realtime::Audio) {
    let count = config.count;
    let (producer, consumer) = RingBuffer::new(count);
    let realtime = realtime::Audio::new(count, consumer);
    (Audio::new(producer), realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use rtrb::Consumer;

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
        consumer: Consumer<(usize, Arc<AudioBuffer>)>,
    }

    impl Audio {
        pub(super) fn new(count: usize, consumer: Consumer<(usize, Arc<AudioBuffer>)>) -> Self {
            let audio = (0..count).map(|_| AudioPlace::new()).collect();
            Self { audio, consumer }
        }

        /// Takes in every buffer loaded since the last block.
        pub(crate) fn receive(&mut self) {
            while let Ok((index, buffer)) = self.consumer.pop() {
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
