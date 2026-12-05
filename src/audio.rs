use std::sync::Arc;

use rtrb::{Consumer, Producer, RingBuffer};
use thiserror::Error;

use crate::format::ChannelLayout;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct AudioConfig {
    /// How many audio can be loaded at once.
    pub count: usize,
    /// Loads and clears that can wait between two blocks.
    pub queue_length: usize,
}

/// Small sizes for tests and examples: a little loaded audio.
impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            count: 8,
            queue_length: 8,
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
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull(Vec<f32>),
}

impl LoadError {
    pub fn into_samples(self) -> Vec<f32> {
        match self {
            Self::PartFrame(samples) | Self::QueueFull(samples) => samples,
        }
    }
}

/// Nothing was cleared; the place is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ClearError {
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull,
}

#[derive(Debug)]
pub struct Audio {
    loads: Producer<(usize, Option<Arc<AudioBuffer>>)>,
    /// One per message sent: what the renderer replaced, dropped here.
    returns: Consumer<Option<Arc<AudioBuffer>>>,
    count: usize,
    queue_length: usize,
    /// Messages sent whose replies are not yet drained. Kept at most the
    /// queue length, so neither ring can fill and the renderer's reply
    /// always has room.
    owed: usize,
}

impl Audio {
    fn new(
        loads: Producer<(usize, Option<Arc<AudioBuffer>>)>,
        returns: Consumer<Option<Arc<AudioBuffer>>>,
        count: usize,
        queue_length: usize,
    ) -> Self {
        Self {
            loads,
            returns,
            count,
            queue_length,
            owed: 0,
        }
    }

    /// Drops every reply on this side, so the renderer never frees.
    fn drain(&mut self) {
        while self.returns.pop().is_ok() {
            self.owed -= 1;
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

impl AudioPlace<'_> {
    /// Replaces what the place holds from the renderer's next block; a
    /// refused load hands the samples back.
    pub fn load(&mut self, samples: Vec<f32>, layout: ChannelLayout) -> Result<(), LoadError> {
        self.audio.drain();
        if !samples.len().is_multiple_of(layout.count()) {
            return Err(LoadError::PartFrame(samples));
        }
        if self.audio.owed == self.audio.queue_length {
            return Err(LoadError::QueueFull(samples));
        }
        let buffer = Arc::new(AudioBuffer { samples, layout });
        self.audio
            .loads
            .push((self.index, Some(buffer)))
            .expect("owed below the queue length leaves room");
        self.audio.owed += 1;
        Ok(())
    }

    /// Empties the place from the renderer's next block.
    pub fn clear(&mut self) -> Result<(), ClearError> {
        self.audio.drain();
        if self.audio.owed == self.audio.queue_length {
            return Err(ClearError::QueueFull);
        }
        self.audio
            .loads
            .push((self.index, None))
            .expect("owed below the queue length leaves room");
        self.audio.owed += 1;
        Ok(())
    }
}

pub(crate) fn create(config: AudioConfig) -> (Audio, realtime::Audio) {
    let count = config.count;
    let (loads_control, loads_realtime) = RingBuffer::new(config.queue_length);
    let (returns_realtime, returns_control) = RingBuffer::new(config.queue_length);
    let realtime = realtime::Audio::new(count, loads_realtime, returns_realtime);
    (
        Audio::new(loads_control, returns_control, count, config.queue_length),
        realtime,
    )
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
        loads: Consumer<(usize, Option<Arc<AudioBuffer>>)>,
        /// Never full: the control side sends only while it has room for
        /// every reply.
        returns: Producer<Option<Arc<AudioBuffer>>>,
    }

    impl Audio {
        pub(super) fn new(
            count: usize,
            loads: Consumer<(usize, Option<Arc<AudioBuffer>>)>,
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
