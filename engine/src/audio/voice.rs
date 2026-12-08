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

    use self::playhead::Playhead;
    use super::{Event, Play};
    use crate::audio::AudioBuffer;
    use crate::audio::realtime::Audio;
    use crate::format::{FrameCount, FramePos, StereoSample};
    use crate::math::add;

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
                Event::Play(Play {
                    place,
                    number,
                    offset,
                    velocity,
                }) => {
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
                        playhead: Playhead::new(audio.start(place)),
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

        /// Adds every sounding voice into `out`, after `receive` and after
        /// `audio` has taken the block's loads and clears. `scratch` is
        /// each voice's working space in turn, as long as `out` at least.
        pub(crate) fn render(
            &mut self,
            out: &mut [StereoSample],
            scratch: &mut [StereoSample],
            audio: &Audio,
        ) {
            for (place, slots) in self.slots.chunks_mut(self.voices_per_audio).enumerate() {
                let Some(buffer) = audio.buffer(place) else {
                    // Empty: its voices end.
                    slots.fill(None);
                    continue;
                };
                // Once a block, so every voice of the place stops or goes
                // back at the same frame.
                let loop_start = audio.loop_start(place);
                let end = audio.end(place);
                for slot in slots.iter_mut() {
                    if let Some(voice) = slot
                        && !voice.render(out, scratch, buffer, loop_start, end)
                    {
                        *slot = None;
                    }
                }
            }
        }
    }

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
