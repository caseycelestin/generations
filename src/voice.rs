use rtrb::{Producer, RingBuffer};
use thiserror::Error;

use crate::audio::Audio;

/// One play, never reused, so a stale id names no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId {
    /// The place of the audio it plays, so a lookup scans only its voices.
    audio: usize,
    number: u32,
}

/// What the renderer is asked to do, in the order asked.
#[derive(Debug, Clone, Copy)]
enum Event {
    Play(VoiceId),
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
        self.producer
            .push(Event::Play(id))
            .map_err(|_| VoiceError::Full)?;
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
    }

    #[derive(Debug)]
    pub(crate) struct Voices {
        consumer: Consumer<Event>,
        /// Each audio place's voices in turn, `create`'s count to each.
        slots: Box<[Option<Voice>]>,
        /// To find an audio's slots: `audio * voices` onward.
        voices: usize,
    }

    impl Voices {
        pub(super) fn new(consumer: Consumer<Event>, audio: usize, voices: usize) -> Self {
            Self {
                consumer,
                slots: vec![None; audio * voices].into_boxed_slice(),
                voices,
            }
        }
    }
}
