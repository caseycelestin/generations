use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Lifecycle {
    /// Free for `load`.
    Idle,
    /// The renderer has its buffer.
    Loaded,
    /// Its handle is gone; only the renderer moves it on, to `Idle`, once
    /// it has dropped its buffer.
    UnloadRequested,
}

impl Lifecycle {
    fn from_u8(value: u8) -> Self {
        match value {
            v if v == Self::Idle as u8 => Self::Idle,
            v if v == Self::Loaded as u8 => Self::Loaded,
            v if v == Self::UnloadRequested as u8 => Self::UnloadRequested,
            _ => unreachable!("only a Lifecycle is stored"),
        }
    }
}

/// The control side keeps a clone, so the renderer never frees it.
#[derive(Debug)]
pub(crate) struct AudioBuffer {
    pub(crate) samples: Vec<f32>,
    pub(crate) layout: ChannelLayout,
}

#[derive(Debug)]
struct AudioState {
    /// A `Lifecycle` as its `u8`, since no atomic holds an enum.
    lifecycle: AtomicU8,
}

#[derive(Debug)]
#[must_use = "dropping it unloads the audio"]
pub struct Audio {
    state: Arc<AudioState>,
    /// The index its load filled, for a pattern track to name it by.
    pub(crate) place: usize,
}

impl Drop for Audio {
    fn drop(&mut self) {
        // Retried if the renderer moves it meanwhile, since its buffer may
        // not have arrived yet. Relaxed: nothing is published through it.
        let lifecycle = &self.state.lifecycle;
        let _ = lifecycle.try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            let next = match Lifecycle::from_u8(current) {
                Lifecycle::Idle | Lifecycle::Loaded => Lifecycle::UnloadRequested,
                Lifecycle::UnloadRequested => return None,
            };
            Some(next as u8)
        });
    }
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

/// Only the control side has it.
#[derive(Debug)]
struct Place {
    state: Arc<AudioState>,
    /// The control side's clone, so the renderer's is never the last.
    buffer: Option<Arc<AudioBuffer>>,
}

#[derive(Debug)]
pub struct AudioPool {
    places: Box<[Place]>,
    producer: Producer<(usize, Arc<AudioBuffer>)>,
}

impl AudioPool {
    fn new(states: Box<[Arc<AudioState>]>, producer: Producer<(usize, Arc<AudioBuffer>)>) -> Self {
        let places = states
            .into_iter()
            .map(|state| Place {
                state,
                buffer: None,
            })
            .collect();
        Self { places, producer }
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
        // Free once only the two sides' lists hold the state, and the
        // renderer has dropped its buffer.
        let free = self.places.iter_mut().enumerate().find(|(_, place)| {
            // Acquire: pairs with the store that frees the place.
            place.state.lifecycle.load(Ordering::Acquire) == Lifecycle::Idle as u8
                && Arc::strong_count(&place.state) == 2
                && place
                    .buffer
                    .as_ref()
                    .is_none_or(|buffer| Arc::strong_count(buffer) == 1)
        });
        let Some((index, free)) = free else {
            return Err(LoadError::Full(samples));
        };
        let buffer = Arc::new(AudioBuffer { samples, layout });
        // Drops the old buffer here, on the control side.
        free.buffer = Some(Arc::clone(&buffer));
        self.producer
            .push((index, buffer))
            .expect("the ring holds one message per place");
        Ok(Audio {
            state: Arc::clone(&free.state),
            place: index,
        })
    }
}

pub(crate) fn create(config: AudioConfig) -> (AudioPool, realtime::AudioPool) {
    let count = config.count;
    let states: Box<[Arc<AudioState>]> = (0..count)
        .map(|_| {
            Arc::new(AudioState {
                lifecycle: AtomicU8::new(Lifecycle::Idle as u8),
            })
        })
        .collect();
    // A place is refilled only after the renderer has taken its last
    // message, so a ring of one per place is never full.
    let (producer, consumer) = RingBuffer::new(count);
    let realtime = realtime::AudioPool::new(states.clone(), consumer);
    (AudioPool::new(states, producer), realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use rtrb::Consumer;

    use super::AudioBuffer;
    use super::{AudioState, Lifecycle};

    #[derive(Debug)]
    struct Audio {
        state: Arc<AudioState>,
        buffer: Option<Arc<AudioBuffer>>,
    }

    impl Audio {
        fn new(state: Arc<AudioState>) -> Self {
            Self {
                state,
                buffer: None,
            }
        }

        fn load(&mut self, buffer: Arc<AudioBuffer>) {
            self.buffer = Some(buffer);
            // Fails if the handle was dropped before its buffer arrived,
            // leaving the unload it asked for. Relaxed: nothing is published
            // through it.
            let _ = self.state.lifecycle.compare_exchange(
                Lifecycle::Idle as u8,
                Lifecycle::Loaded as u8,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }

        /// Only once its handle asked.
        fn unload(&mut self) {
            let lifecycle = self.state.lifecycle.load(Ordering::Relaxed);
            if lifecycle != Lifecycle::UnloadRequested as u8 {
                return;
            }
            self.buffer = None;
            // Release: the control side sees the buffer dropped before it
            // sees the audio free.
            self.state
                .lifecycle
                .store(Lifecycle::Idle as u8, Ordering::Release);
        }
    }

    #[derive(Debug)]
    pub(crate) struct AudioPool {
        /// In `create`'s order, so a message's index names the same audio
        /// on both sides; never resized.
        audio: Box<[Audio]>,
        consumer: Consumer<(usize, Arc<AudioBuffer>)>,
    }

    impl AudioPool {
        pub(super) fn new(
            states: Box<[Arc<AudioState>]>,
            consumer: Consumer<(usize, Arc<AudioBuffer>)>,
        ) -> Self {
            let audio = states.into_iter().map(Audio::new).collect();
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

        /// After `receive`, so an audio unloaded before its buffer arrived
        /// is freed in the same block.
        pub(crate) fn unload(&mut self) {
            for audio in &mut self.audio {
                audio.unload();
            }
        }

        /// `None` from the block its audio is unloaded in, so a voice of it
        /// ends before the place can be loaded again.
        pub(crate) fn buffer(&self, place: usize) -> Option<&AudioBuffer> {
            self.audio[place].buffer.as_deref()
        }
    }
}
