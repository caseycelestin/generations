//! Plays scheduled at a tick, in one pool for every place: the control side
//! takes and frees its entries, the audio thread starts the ones due.

mod state;

use std::num::NonZeroU8;
use std::sync::Arc;

use self::state::ScheduledState;
use super::ScheduledId;
use super::events::{Event, Play, StartedBy, Stop};
use crate::clock::TickRange;
use crate::format::FramePos;
use crate::time::{TickCount, TickPos};

/// Both ends of a pool of `count`, sharing its entries.
pub(super) fn create(count: usize) -> (ScheduledControl, ScheduledPlays) {
    let pool: Arc<[ScheduledState]> = (0..count).map(|_| ScheduledState::default()).collect();
    let control = ScheduledControl::new(pool.clone());
    let plays = ScheduledPlays { pool };
    (control, plays)
}

/// One play of a place being set up: once, at full velocity, to the end
/// point, unless set otherwise. Nothing is scheduled until
/// [`schedule`](Self::schedule).
#[derive(Debug)]
#[must_use = "nothing is scheduled until `schedule`"]
pub struct Schedule<'a> {
    control: &'a mut ScheduledControl,
    place: usize,
    at: TickPos,
    velocity: NonZeroU8,
    loop_length: Option<TickCount>,
    length: Option<TickCount>,
}

impl<'a> Schedule<'a> {
    pub(super) fn new(control: &'a mut ScheduledControl, place: usize, at: TickPos) -> Self {
        Self {
            control,
            place,
            at,
            velocity: NonZeroU8::MAX,
            loop_length: None,
            length: None,
        }
    }

    pub fn velocity(&mut self, velocity: NonZeroU8) -> &mut Self {
        self.velocity = velocity;
        self
    }

    /// Plays again every `loop_length` after `at`, until cancelled; zero
    /// plays once.
    pub fn loop_every(&mut self, loop_length: TickCount) -> &mut Self {
        self.loop_length = Some(loop_length);
        self
    }

    /// Stops each play after `length`, instead of at the end point.
    pub fn length(&mut self, length: TickCount) -> &mut Self {
        self.length = Some(length);
        self
    }

    /// Puts the play in the pool; `None` when the pool is full.
    pub fn schedule(&mut self) -> Option<ScheduledId> {
        self.control.schedule(
            self.place,
            self.at,
            self.velocity,
            self.loop_length,
            self.length,
        )
    }
}

/// The control side's: which entry of the pool holds which play.
#[derive(Debug)]
pub(super) struct ScheduledControl {
    /// Never resized.
    pool: Arc<[ScheduledState]>,
    /// Which play each entry holds, by index; `None` when free.
    ids: Box<[Option<ScheduledId>]>,
    /// The last play's number, 0 before any.
    last: u32,
}

impl ScheduledControl {
    fn new(pool: Arc<[ScheduledState]>) -> Self {
        Self {
            ids: vec![None; pool.len()].into_boxed_slice(),
            pool,
            last: 0,
        }
    }

    /// Puts a play of the place at `place` in a free entry; `None` when
    /// the pool is full.
    pub(super) fn schedule(
        &mut self,
        place: usize,
        at: TickPos,
        velocity: NonZeroU8,
        loop_length: Option<TickCount>,
        length: Option<TickCount>,
    ) -> Option<ScheduledId> {
        let index = self.pool.iter().position(|entry| !entry.active())?;
        self.last = self.last.wrapping_add(1);
        let id = ScheduledId(self.last);
        let entry = &self.pool[index];
        entry.set_id(id);
        entry.set_audio_place(place);
        entry.set_at(at);
        entry.set_velocity(velocity);
        entry.set_loop_length(loop_length);
        entry.set_length(length);
        entry.set_active(true);
        self.ids[index] = Some(id);
        Some(id)
    }

    /// Does nothing once cancelled, so a stale id never cancels a newer
    /// play.
    pub(super) fn cancel(&mut self, id: ScheduledId) {
        let Some(index) = self.ids.iter().position(|entry| *entry == Some(id)) else {
            return;
        };
        self.pool[index].set_active(false);
        self.ids[index] = None;
    }
}

/// The audio thread's: reads the pool for the plays due in a block.
#[derive(Debug)]
pub(super) struct ScheduledPlays {
    /// Never resized.
    pool: Arc<[ScheduledState]>,
}

impl ScheduledPlays {
    /// Calls `handle` with a play for each active play already under way
    /// at `range`'s first tick, started at the part gone by; for
    /// the block the clock starts on, before [`due`](Self::due).
    pub(super) fn due_start(&self, range: TickRange, mut handle: impl FnMut(Play)) {
        let now = range.first_tick();
        for entry in self.pool.iter().filter(|entry| entry.active()) {
            let Some(repeat) = current_repeat(entry.at(), entry.loop_length(), range) else {
                continue;
            };
            // One on the first tick is `due`'s, played on its own frame.
            if repeat == now {
                continue;
            }
            let ended = entry
                .length()
                .is_some_and(|length| repeat.saturating_add(length) <= now);
            if ended {
                continue;
            }
            let Some(since) = range.frames_since(repeat) else {
                continue;
            };
            handle(Play {
                place: entry.audio_place(),
                started_by: StartedBy::Scheduled(entry.id()),
                offset: FramePos(0),
                velocity: entry.velocity(),
                start: FramePos(0) + since,
            });
        }
    }

    /// Calls `handle` with a stop for each active play with a length whose
    /// end falls in `range`, and a play for each whose next tick does.
    pub(super) fn due(&self, range: TickRange, mut handle: impl FnMut(Event)) {
        for entry in self.pool.iter().filter(|entry| entry.active()) {
            let place = entry.audio_place();
            let started_by = StartedBy::Scheduled(entry.id());
            let start = next_start(entry, range);
            let end = next_end(entry, range);
            // The stop first, so a play on the same frame is not stopped.
            if let Some(offset) = end.and_then(|end| range.frame_of(end)) {
                handle(Event::Stop(Stop { started_by, offset }));
            }
            if let Some(offset) = range.frame_of(start) {
                handle(Event::Play(Play {
                    place,
                    started_by,
                    offset,
                    velocity: entry.velocity(),
                    // On its tick, so from the start.
                    start: FramePos(0),
                }));
            }
        }
    }
}

/// `entry`'s tick, or with a loop the first repeat of it at or after
/// `range`'s first tick.
fn next_start(entry: &ScheduledState, range: TickRange) -> TickPos {
    next_repeat(entry.at(), entry.loop_length(), range)
}

/// `entry`'s tick plus its length, or with a loop the first repeat of that
/// at or after `range`'s first tick; `None` without a length.
fn next_end(entry: &ScheduledState, range: TickRange) -> Option<TickPos> {
    let end = entry.at().saturating_add(entry.length()?);
    Some(next_repeat(end, entry.loop_length(), range))
}

/// `tick`, or with a loop its first repeat at or after `range`'s first
/// tick.
fn next_repeat(tick: TickPos, loop_length: Option<TickCount>, range: TickRange) -> TickPos {
    let Some(loop_length) = loop_length else {
        return tick;
    };
    let Some(behind) = range.first_tick().checked_sub(tick) else {
        return tick;
    };
    let repeat = behind.div_ceil(loop_length);
    tick.saturating_add(loop_length.saturating_mul(repeat))
}

/// `tick`, or with a loop its last repeat at or before `range`'s first
/// tick; `None` when `tick` is after it, so none has begun.
fn current_repeat(
    tick: TickPos,
    loop_length: Option<TickCount>,
    range: TickRange,
) -> Option<TickPos> {
    let behind = range.first_tick().checked_sub(tick)?;
    let Some(loop_length) = loop_length else {
        return Some(tick);
    };
    let repeat = behind.0 / loop_length.0;
    Some(tick.saturating_add(loop_length.saturating_mul(repeat)))
}
