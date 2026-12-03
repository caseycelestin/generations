use std::num::NonZeroU8;

use rtrb::{Producer, RingBuffer};
use thiserror::Error;

use crate::audio::Audio;
use crate::format::Frames;

/// One play, never reused, so a stale id names no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId {
    /// The place of the audio it plays, so a lookup scans only its voices.
    audio: usize,
    number: u32,
}

/// What voices are asked to do, by the control side or the sequencer, in
/// the order asked.
#[derive(Debug, Clone, Copy)]
enum Event {
    Play {
        /// The place of the audio to play.
        audio: usize,
        /// 0 for a voice no id names, so no stop matches it.
        number: u32,
        /// Frames into the block before it sounds.
        offset: Frames,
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
    pub fn play(&mut self, audio: &Audio) -> Result<VoiceId, VoiceError> {
        // Past `u32::MAX` it starts again at 1, since 0 is never an id.
        let number = self.played.wrapping_add(1).max(1);
        let id = VoiceId {
            audio: audio.place,
            number,
        };
        // Played now: from the block's first frame, at full velocity.
        let event = Event::Play {
            audio: audio.place,
            number,
            offset: Frames(0),
            velocity: NonZeroU8::MAX,
        };
        self.producer.push(event).map_err(|_| VoiceError::Full)?;
        // Counted only once sent, so a refused play uses no number.
        self.played = number;
        Ok(id)
    }

    /// Does nothing once the voice has ended or been stolen, so a stale id
    /// never stops a newer voice.
    pub fn stop(&mut self, id: VoiceId) -> Result<(), VoiceError> {
        self.producer
            .push(Event::Stop(id))
            .map_err(|_| VoiceError::Full)
    }
}

/// Nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VoiceError {
    #[error("more plays and stops are waiting than the renderer can take")]
    Full,
}

/// `voices` for each of `audio` places; `events` is how many plays and
/// stops can wait between two blocks.
pub(crate) fn create(audio: usize, voices: usize, events: usize) -> (Voices, realtime::Voices) {
    let (producer, consumer) = RingBuffer::new(events);
    let realtime = realtime::Voices::new(consumer, audio, voices);
    let voices = Voices {
        producer,
        played: 0,
    };
    (voices, realtime)
}

pub(crate) mod realtime {
    use rtrb::Consumer;

    use std::num::NonZeroU8;

    use super::Event;
    use crate::format::Frames;

    /// A sounding voice; a free slot holds none.
    #[derive(Debug, Clone, Copy)]
    struct Voice {
        /// Its id's number, which a stop must match.
        number: u32,
        /// From the renderer's own count, so the lowest is the oldest to
        /// steal.
        started: u64,
        playhead: Frames,
        /// Frames of the next block to stay silent for before it sounds; 0
        /// once it has.
        wait: Frames,
        velocity: NonZeroU8,
    }

    #[derive(Debug)]
    pub(crate) struct Voices {
        consumer: Consumer<Event>,
        /// Each audio place's voices in turn, `create`'s count to each.
        slots: Box<[Option<Voice>]>,
        /// To find an audio's slots: `audio * voices` onward.
        voices: usize,
        /// Voices started so far, each stamped with it as `started`.
        started: u64,
    }

    impl Voices {
        pub(super) fn new(consumer: Consumer<Event>, audio: usize, voices: usize) -> Self {
            Self {
                consumer,
                slots: vec![None; audio * voices].into_boxed_slice(),
                voices,
                started: 0,
            }
        }

        /// Takes every play and stop sent since the last block, in the
        /// order sent.
        pub(crate) fn receive(&mut self) {
            while let Ok(event) = self.consumer.pop() {
                match event {
                    Event::Play {
                        audio,
                        number,
                        offset,
                        velocity,
                    } => {
                        let first = audio * self.voices;
                        let slots = &mut self.slots[first..first + self.voices];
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
                            playhead: Frames(0),
                            wait: offset,
                            velocity,
                        });
                        self.started += 1;
                    }
                    Event::Stop(id) => {
                        let first = id.audio * self.voices;
                        let slots = &mut self.slots[first..first + self.voices];
                        let playing = slots
                            .iter_mut()
                            .find(|slot| slot.is_some_and(|voice| voice.number == id.number));
                        if let Some(slot) = playing {
                            *slot = None;
                        }
                    }
                }
            }
        }
    }
}
