use rtrb::{Producer, RingBuffer};

/// One play, never reused, so a stale id names no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId {
    /// The audio's place, so a lookup scans only its voices.
    place: usize,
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
}

/// `events` is how many plays and stops can wait between two blocks.
pub(crate) fn create(events: usize) -> (Voices, realtime::Voices) {
    let (producer, consumer) = RingBuffer::new(events);
    let realtime = realtime::Voices::new(consumer);
    (Voices { producer }, realtime)
}

pub(crate) mod realtime {
    use rtrb::Consumer;

    use super::Event;

    #[derive(Debug)]
    pub(crate) struct Voices {
        consumer: Consumer<Event>,
    }

    impl Voices {
        pub(super) fn new(consumer: Consumer<Event>) -> Self {
            Self { consumer }
        }
    }
}
