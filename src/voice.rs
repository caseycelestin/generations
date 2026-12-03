use rtrb::{Producer, RingBuffer};

#[derive(Debug)]
pub struct Voices {
    // `()` until the event type exists.
    producer: Producer<()>,
}

/// `events` is how many plays and stops can wait between two blocks.
pub(crate) fn create(events: usize) -> (Voices, realtime::Voices) {
    let (producer, consumer) = RingBuffer::new(events);
    let realtime = realtime::Voices::new(consumer);
    (Voices { producer }, realtime)
}

pub(crate) mod realtime {
    use rtrb::Consumer;

    #[derive(Debug)]
    pub(crate) struct Voices {
        consumer: Consumer<()>,
    }

    impl Voices {
        pub(super) fn new(consumer: Consumer<()>) -> Self {
            Self { consumer }
        }
    }
}
