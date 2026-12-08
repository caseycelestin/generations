use std::num::NonZeroU8;

use rtrb::{Producer, RingBuffer};
use thiserror::Error;

use crate::audio::AudioPlaceId;
use crate::format::FramePos;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct VoicesConfig {
    /// Voices each audio place has of its own. Above zero.
    pub per_audio: usize,
    /// Plays and stops that can wait between two blocks.
    pub queue_length: usize,
}

impl Default for VoicesConfig {
    fn default() -> Self {
        Self {
            per_audio: 4,
            queue_length: 256,
        }
    }
}

/// One play, never reused, so a stale id names no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId {
    /// The place it plays, so a lookup scans only that place's voices.
    pub(super) place: usize,
    pub(super) number: u32,
}

/// One voice to start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Play {
    /// The place to play.
    pub(crate) place: usize,
    /// 0 for a voice no id names, so no stop matches it.
    pub(crate) number: u32,
    /// From the block's first frame.
    pub(crate) offset: FramePos,
    pub(crate) velocity: NonZeroU8,
}

/// What voices are asked to do, by the control side or the sequencer, in
/// the order asked.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Play(Play),
    Stop(VoiceId),
}

#[derive(Debug)]
pub struct Voices {
    producer: Producer<Event>,
    /// The last play's number, 0 before any, so no id is 0.
    played: u32,
}

impl Voices {
    pub fn play(&mut self, place: AudioPlaceId) -> Result<VoiceId, VoiceError> {
        // Past `u32::MAX` it starts again at 1, since 0 is never an id.
        let number = self.played.wrapping_add(1).max(1);
        let id = VoiceId {
            place: place.index(),
            number,
        };
        // Played now: from the block's first frame, at full velocity.
        let event = Event::Play(Play {
            place: place.index(),
            number,
            offset: FramePos(0),
            velocity: NonZeroU8::MAX,
        });
        self.producer
            .push(event)
            .map_err(|_| VoiceError::QueueFull)?;
        // Counted only once sent, so a refused play uses no number.
        self.played = number;
        Ok(id)
    }

    /// Does nothing once the voice has ended or been stolen, so a stale id
    /// never stops a newer voice.
    pub fn stop(&mut self, id: VoiceId) -> Result<(), VoiceError> {
        self.producer
            .push(Event::Stop(id))
            .map_err(|_| VoiceError::QueueFull)
    }
}

/// Nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VoiceError {
    #[error("more plays and stops are waiting than the renderer can take")]
    QueueFull,
}

pub(crate) fn create(config: VoicesConfig) -> Voices {
    let VoicesConfig {
        per_audio,
        queue_length,
    } = config;
    assert!(per_audio > 0, "an audio needs at least one voice");
    // Nothing reads it: plays and stops go through an audio place now.
    let (producer, _) = RingBuffer::new(queue_length);
    Voices {
        producer,
        played: 0,
    }
}

pub(crate) mod realtime {
    mod playhead;

    use std::num::NonZeroU8;

    use self::playhead::Playhead;
    use crate::audio::AudioBuffer;
    use crate::format::{FrameCount, FramePos, StereoSample};
    use crate::math::add;

    /// A sounding voice; a free slot holds none.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Voice {
        /// Its id's number, which a stop must match.
        pub(crate) number: u32,
        /// From the renderer's own count, so the lowest is the oldest to
        /// steal.
        pub(crate) started: u64,
        playhead: Playhead,
        /// Frames of the next block to stay silent for before it sounds; 0
        /// once it has.
        wait: FrameCount,
        velocity: NonZeroU8,
    }

    impl Voice {
        /// Sounds from `start` in its audio, `offset` frames into the next
        /// block.
        pub(crate) fn new(
            number: u32,
            started: u64,
            start: FramePos,
            offset: FramePos,
            velocity: NonZeroU8,
        ) -> Self {
            Self {
                number,
                started,
                playhead: Playhead::new(start),
                wait: offset - FramePos(0),
                velocity,
            }
        }

        /// Adds this block of it into `out`, up to `end` or the buffer's end
        /// if that is sooner, going back to `loop_start` from there if
        /// there is one; false once it has ended. `scratch` is its working
        /// space, as long as `out` at least.
        pub(crate) fn render(
            &mut self,
            out: &mut [StereoSample],
            scratch: &mut [StereoSample],
            buffer: &AudioBuffer,
            loop_start: Option<FramePos>,
            end: FramePos,
        ) -> bool {
            // An offset is inside its block; clamped anyway, so a bad one
            // never panics here.
            let wait = self.wait.0.min(out.len());
            let out = &mut out[wait..];
            self.wait = FrameCount(0);
            let count = self
                .playhead
                .render(&mut scratch[..out.len()], buffer, loop_start, end);
            let block = &mut scratch[..count.0];
            // Linear for now, so the top velocity is full level.
            let gain = f32::from(self.velocity.get()) / f32::from(u8::MAX);
            for sample in block.as_flattened_mut() {
                *sample *= gain;
            }
            add(out, block);
            // Short of the block, its audio ran out.
            count.0 == out.len()
        }
    }
}
