//! Plays and stops crossing to the audio thread.

use std::num::NonZeroU8;

use rtrb::{Consumer, Producer, RingBuffer};
use thiserror::Error;

use super::{ScheduledId, VoiceId};
use crate::format::{FrameCount, FramePos};

/// The ring holds `queue_length` plays and stops, the most that can wait
/// between two blocks.
pub(super) fn create(queue_length: usize) -> (EventSender, EventReceiver) {
    let (events_control, events_realtime) = RingBuffer::new(queue_length);
    let sender = EventSender {
        events: events_control,
        played: 0,
    };
    let receiver = EventReceiver {
        events: events_realtime,
    };
    (sender, receiver)
}

/// Who started a voice, so a stop can find the voices it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartedBy {
    /// A play the control side sent, by its message number.
    Control(u32),
    /// A scheduled play whose tick came round.
    Scheduled(ScheduledId),
}

/// One voice to start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Play {
    /// The place to play.
    pub(crate) place: usize,
    pub(crate) started_by: StartedBy,
    /// From the block's first frame.
    pub(crate) offset: FramePos,
    pub(crate) velocity: NonZeroU8,
    /// Where in the audio the voice begins; past 0 only for a play the clock
    /// starts partway through.
    pub(crate) start: FrameCount,
}

/// The voices to end: those `started_by` started, in any place.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stop {
    /// What each voice's own is matched against; unique across places.
    pub(crate) started_by: StartedBy,
    /// From the block's first frame.
    pub(crate) offset: FramePos,
}

/// What voices are asked to do, by the control side or a scheduled play,
/// in the order asked.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Play(Play),
    Stop(Stop),
}

/// The control side's end: sends a play or a stop for any place, and
/// numbers each play.
#[derive(Debug)]
pub(super) struct EventSender {
    events: Producer<Event>,
    /// The last play's number, 0 before any. One count for every place,
    /// so a stop sent to the wrong place matches nothing.
    played: u32,
}

impl EventSender {
    /// Asks for a voice of `place` from the renderer's next block, and
    /// names it.
    pub(super) fn play(&mut self, place: usize) -> Result<VoiceId, VoiceError> {
        let number = self.played.wrapping_add(1);
        // Played now: from the block's first frame, at full velocity,
        // from the start.
        let event = Event::Play(Play {
            place,
            started_by: StartedBy::Control(number),
            offset: FramePos(0),
            velocity: NonZeroU8::MAX,
            start: FrameCount(0),
        });
        self.events.push(event).map_err(|_| VoiceError::QueueFull)?;
        // Counted only once sent, so a refused play uses no number.
        self.played = number;
        Ok(VoiceId { place, number })
    }

    /// Asks for the voices `started_by` started to end.
    pub(super) fn stop(&mut self, started_by: StartedBy) -> Result<(), VoiceError> {
        // Stopped now: at the block's first frame.
        let event = Event::Stop(Stop {
            started_by,
            offset: FramePos(0),
        });
        self.events.push(event).map_err(|_| VoiceError::QueueFull)
    }
}

/// Nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VoiceError {
    #[error("more plays and stops are waiting than the renderer can take")]
    QueueFull,
}

/// The audio thread's end, used only there: takes each play and stop in
/// the order sent.
#[derive(Debug)]
pub(super) struct EventReceiver {
    events: Consumer<Event>,
}

impl EventReceiver {
    /// The next play or stop waiting, in the order sent; `None` once every
    /// one sent has been taken.
    pub(super) fn pop(&mut self) -> Option<Event> {
        self.events.pop().ok()
    }
}
