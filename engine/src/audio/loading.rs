//! Loaded audio crossing to the audio thread, and what it replaced coming
//! back to be freed.

use rtrb::{Consumer, Producer, RingBuffer};

use super::AudioBuffer;

/// The control side's end: sends a place's index with a buffer to load, or
/// with none for a clear.
#[derive(Debug)]
pub(super) struct LoadSender {
    loads: Producer<(usize, Option<AudioBuffer>)>,
    /// One per message sent: what the renderer replaced, dropped here.
    returns: Consumer<Option<AudioBuffer>>,
    queue_length: usize,
    /// Messages sent whose replies are not yet drained. Kept at most the
    /// queue length, so neither ring can fill and the renderer's reply
    /// always has room.
    owed: usize,
}

impl LoadSender {
    /// Sends `buffer` for the place at `index`, or none to clear it.
    /// Refused, handing `buffer` back, while as many as the queue length
    /// are unanswered.
    pub(super) fn send(
        &mut self,
        index: usize,
        buffer: Option<AudioBuffer>,
    ) -> Result<(), Option<AudioBuffer>> {
        // Replies are dropped here, so the renderer never frees.
        while self.returns.pop().is_ok() {
            self.owed -= 1;
        }
        if self.owed == self.queue_length {
            return Err(buffer);
        }
        self.loads
            .push((index, buffer))
            .expect("owed below the queue length leaves room");
        self.owed += 1;
        Ok(())
    }
}

/// The audio thread's end, used only there: takes each load and clear, and
/// sends back what it replaced.
#[derive(Debug)]
pub(super) struct LoadReceiver {
    loads: Consumer<(usize, Option<AudioBuffer>)>,
    /// Never full: the control side sends only while it has room for every
    /// reply.
    returns: Producer<Option<AudioBuffer>>,
}

impl LoadReceiver {
    /// Hands each load and clear since the last block to `replace`, which
    /// returns what the place held, and sends that back: one reply for
    /// every message.
    pub(super) fn receive(
        &mut self,
        mut replace: impl FnMut(usize, Option<AudioBuffer>) -> Option<AudioBuffer>,
    ) {
        while let Ok((index, buffer)) = self.loads.pop() {
            let old = replace(index, buffer);
            self.returns
                .push(old)
                .expect("the control side leaves room for every reply");
        }
    }
}

/// Both rings hold `queue_length`, the most the control side leaves
/// unanswered.
pub(super) fn create(queue_length: usize) -> (LoadSender, LoadReceiver) {
    let (loads_control, loads_realtime) = RingBuffer::new(queue_length);
    let (returns_realtime, returns_control) = RingBuffer::new(queue_length);
    let sender = LoadSender {
        loads: loads_control,
        returns: returns_control,
        queue_length,
        owed: 0,
    };
    let receiver = LoadReceiver {
        loads: loads_realtime,
        returns: returns_realtime,
    };
    (sender, receiver)
}
