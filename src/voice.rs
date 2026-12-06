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
    place: usize,
    number: u32,
}

/// What voices are asked to do, by the control side or the sequencer, in
/// the order asked.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Play {
        /// The place to play.
        place: usize,
        /// 0 for a voice no id names, so no stop matches it.
        number: u32,
        /// From the block's first frame.
        offset: FramePos,
        velocity: NonZeroU8,
    },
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
        let event = Event::Play {
            place: place.index(),
            number,
            offset: FramePos(0),
            velocity: NonZeroU8::MAX,
        };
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

/// `per_audio` voices for each of the `audio_count` audio places.
pub(crate) fn create(config: VoicesConfig, audio_count: usize) -> (Voices, realtime::Voices) {
    let VoicesConfig {
        per_audio,
        queue_length,
    } = config;
    assert!(per_audio > 0, "an audio needs at least one voice");
    let (producer, consumer) = RingBuffer::new(queue_length);
    let realtime = realtime::Voices::new(consumer, audio_count, per_audio);
    let voices = Voices {
        producer,
        played: 0,
    };
    (voices, realtime)
}

pub(crate) mod realtime {
    mod playhead;

    use rtrb::Consumer;

    use std::num::NonZeroU8;

    use super::Event;
    use crate::audio::AudioBuffer;
    use crate::audio::realtime::Audio;
    use crate::format::{ChannelLayout, FrameCount, FramePos, StereoSample};

    #[derive(Debug)]
    pub(crate) struct Voices {
        consumer: Consumer<Event>,
        /// Each audio place's voices in turn, `create`'s count to each.
        slots: Box<[Option<Voice>]>,
        /// To find a place's slots: `place * voices_per_audio` onward.
        voices_per_audio: usize,
        /// Voices started so far, each stamped with it as `started`.
        started: u64,
    }

    impl Voices {
        pub(super) fn new(
            consumer: Consumer<Event>,
            places: usize,
            voices_per_audio: usize,
        ) -> Self {
            Self {
                consumer,
                slots: vec![None; places * voices_per_audio].into_boxed_slice(),
                voices_per_audio,
                started: 0,
            }
        }

        /// Takes every play and stop sent since the last block, in the
        /// order sent.
        pub(crate) fn receive(&mut self, audio: &Audio) {
            while let Ok(event) = self.consumer.pop() {
                self.handle(event, audio);
            }
        }

        /// One play or stop, from the ring or the sequencer. A play begins
        /// at its place's start as it is now.
        pub(crate) fn handle(&mut self, event: Event, audio: &Audio) {
            match event {
                Event::Play {
                    place,
                    number,
                    offset,
                    velocity,
                } => {
                    let first = place * self.voices_per_audio;
                    let slots = &mut self.slots[first..first + self.voices_per_audio];
                    // `None` sorts first, so a free slot is taken; with
                    // none free the oldest is cut, since a play must
                    // sound.
                    let slot = slots
                        .iter_mut()
                        .min_by_key(|slot| slot.map(|voice| voice.started))
                        .expect("an audio has at least one voice");
                    *slot = Some(Voice {
                        number,
                        started: self.started,
                        playhead: audio.start(place),
                        wait: offset - FramePos(0),
                        velocity,
                    });
                    self.started += 1;
                }
                Event::Stop(id) => {
                    let first = id.place * self.voices_per_audio;
                    let slots = &mut self.slots[first..first + self.voices_per_audio];
                    let playing = slots
                        .iter_mut()
                        .find(|slot| slot.is_some_and(|voice| voice.number == id.number));
                    if let Some(slot) = playing {
                        *slot = None;
                    }
                }
            }
        }

        /// Ends every voice of `place`, once its audio is replaced: a
        /// playhead may be past the new audio's end.
        pub(crate) fn end(&mut self, place: usize) {
            let first = place * self.voices_per_audio;
            self.slots[first..first + self.voices_per_audio].fill(None);
        }

        /// Adds every sounding voice into `scratch`, after `receive` and
        /// after `audio` has taken the block's loads and clears.
        pub(crate) fn render(&mut self, scratch: &mut [StereoSample], audio: &Audio) {
            for (place, slots) in self.slots.chunks_mut(self.voices_per_audio).enumerate() {
                let Some(buffer) = audio.buffer(place) else {
                    // Empty: its voices end.
                    slots.fill(None);
                    continue;
                };
                // Once a block, so every voice of the place stops at the
                // same frame.
                let end = audio.end(place);
                for slot in slots.iter_mut() {
                    if let Some(voice) = slot
                        && !voice.render(scratch, buffer, end)
                    {
                        *slot = None;
                    }
                }
            }
        }
    }

    /// A sounding voice; a free slot holds none.
    #[derive(Debug, Clone, Copy)]
    struct Voice {
        /// Its id's number, which a stop must match.
        number: u32,
        /// From the renderer's own count, so the lowest is the oldest to
        /// steal.
        started: u64,
        playhead: FramePos,
        /// Frames of the next block to stay silent for before it sounds; 0
        /// once it has.
        wait: FrameCount,
        velocity: NonZeroU8,
    }

    impl Voice {
        /// Adds this block of it into `scratch`, up to `end` or the buffer's
        /// end if that is sooner; false once it has ended.
        fn render(
            &mut self,
            scratch: &mut [StereoSample],
            buffer: &AudioBuffer,
            end: FramePos,
        ) -> bool {
            let channels = buffer.layout.count();
            let frames = (buffer.samples.len() / channels).min(end.0);
            // The points can be a block ahead of the buffer, so a playhead
            // past it ends here rather than slicing backwards.
            if self.playhead.0 >= frames {
                return false;
            }
            // An offset is inside its block; clamped anyway, so a bad one
            // never panics here.
            let wait = self.wait.0.min(scratch.len());
            let out = &mut scratch[wait..];
            // Linear for now, so the top velocity is full level.
            let gain = f32::from(self.velocity.get()) / f32::from(u8::MAX);
            // Past its end it adds nothing.
            let block_end = (self.playhead.0 + out.len()).min(frames);
            let samples = &buffer.samples[self.playhead.0 * channels..block_end * channels];
            match buffer.layout {
                // Both sides at the voice's level.
                ChannelLayout::Mono => {
                    for (frame, &sample) in out.iter_mut().zip(samples) {
                        frame[0] += sample * gain;
                        frame[1] += sample * gain;
                    }
                }
                ChannelLayout::Stereo => {
                    let (pairs, _) = samples.as_chunks::<2>();
                    for (frame, pair) in out.iter_mut().zip(pairs) {
                        frame[0] += pair[0] * gain;
                        frame[1] += pair[1] * gain;
                    }
                }
            }
            self.playhead = FramePos(block_end);
            self.wait = FrameCount(0);
            block_end < frames
        }
    }
}
