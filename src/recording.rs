use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rtrb::{Consumer, RingBuffer};
use thiserror::Error;

use crate::clock::TickPos;
use crate::format::{FrameCount, StereoSample};
use crate::inputs::MAX_INPUTS;
use crate::renderer::BLOCK_LENGTH;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct RecordersConfig {
    /// How many recorders there are, each recording one tap at a time.
    pub count: usize,
    /// Frames each recorder holds that [`Recordings`] has yet to hand out.
    /// Fewer with periods shorter than a block, since each chunk then
    /// carries only a period.
    pub queue_length: FrameCount,
}

/// None, for tests and examples that record nothing.
impl Default for RecordersConfig {
    fn default() -> Self {
        Self {
            count: 0,
            queue_length: FrameCount(0),
        }
    }
}

/// Where in the render a recorder takes its audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// After the mix is clipped: what is heard.
    MainOut,
    /// An input as read from the capture device, by its index in
    /// [`Inputs`](crate::Inputs), whether monitored or not; silence while
    /// it has no channels.
    Input(usize),
}

#[derive(Debug)]
pub(crate) struct RecordingState {
    /// What it records and from when, packed by `set` so a change is one
    /// store and a block never reads half of one. Not recording at
    /// `create`.
    recording: AtomicU64,
}

impl RecordingState {
    /// Low to high: the start tick, the input index, the tap kind in the top
    /// 4. The tick has a bit past a `u32`, so its all ones is no tick.
    const TICK_BITS: u32 = 33;
    const INPUT_BITS: u32 = 27;
    const KIND_SHIFT: u32 = Self::TICK_BITS + Self::INPUT_BITS;
    /// A start of all ones is none, so `record` starts at once.
    const NO_START: u64 = (1 << Self::TICK_BITS) - 1;

    /// Kinds; not recording is zero, so a fresh word is no tap.
    const NO_TAP: u64 = 0;
    const MAIN_OUT: u64 = 1;
    const INPUT: u64 = 2;

    fn new() -> Self {
        Self {
            recording: AtomicU64::new(Self::NO_TAP << Self::KIND_SHIFT),
        }
    }

    /// `None` stops recording; a tap with no start records at once. The
    /// index is checked against `MAX_INPUTS` first.
    fn set(&self, recording: Option<(Tap, Option<TickPos>)>) {
        let packed = match recording {
            None => Self::NO_TAP << Self::KIND_SHIFT,
            Some((tap, start)) => {
                let (kind, index) = match tap {
                    Tap::MainOut => (Self::MAIN_OUT, 0),
                    Tap::Input(index) => (Self::INPUT, index as u64),
                };
                debug_assert!(index < 1 << Self::INPUT_BITS, "input index past its bits");
                let tick = start.map_or(Self::NO_START, |start| u64::from(start.0));
                kind << Self::KIND_SHIFT | index << Self::TICK_BITS | tick
            }
        };
        // Relaxed: the word is the whole change, and the ring publishes the
        // frames.
        self.recording.store(packed, Ordering::Relaxed);
    }

    fn get(&self) -> Option<(Tap, Option<TickPos>)> {
        let packed = self.recording.load(Ordering::Relaxed);
        let kind = packed >> Self::KIND_SHIFT;
        let index = (packed >> Self::TICK_BITS & ((1 << Self::INPUT_BITS) - 1)) as usize;
        let tick = packed & Self::NO_START;
        let tap = match kind {
            Self::NO_TAP => return None,
            Self::MAIN_OUT => Tap::MainOut,
            Self::INPUT => Tap::Input(index),
            _ => unreachable!("only `set` stores a kind"),
        };
        // `set` stores only a `u32` or `NO_START`, so the cast keeps it all.
        let start = (tick != Self::NO_START).then_some(TickPos(tick as u32));
        Some((tap, start))
    }
}

// The public limits are the promise; the packing must hold them.
const _: () = assert!(MAX_INPUTS <= 1 << RecordingState::INPUT_BITS);
const _: () = assert!((TickPos::MAX.0 as u64) < RecordingState::NO_START);

#[derive(Debug)]
pub struct Recorders {
    states: Box<[Arc<RecordingState>]>,
    /// How many inputs exist, handed to each view to refuse a tap past them.
    input_count: usize,
}

impl Recorders {
    /// `None` past the last recorder.
    ///
    /// ```no_run
    /// use generations::Tap;
    ///
    /// // One recorder, holding up to half a second not yet drained.
    /// let generations::Created {
    ///     mut control,
    ///     mut renderer,
    ///     mut recordings,
    /// } = generations::create(generations::Config {
    ///     recorders: generations::RecordersConfig {
    ///         count: 1,
    ///         queue_length: generations::FrameCount(24_000),
    ///     },
    ///     ..generations::Config::default()
    /// });
    /// let recorder = control.recorders().get(0).expect("one recorder");
    ///
    /// // Recorded from the renderer's next block until its block after the
    /// // stop.
    /// recorder.record(Tap::MainOut)?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// recorder.stop();
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    ///
    /// // Usually on a thread of its own; frames a full ring lost are padded
    /// // so the take keeps its length.
    /// let mut take = Vec::new();
    /// for chunk in recordings.drain() {
    ///     take.resize(take.len() + chunk.lost.0, [0.0; 2]);
    ///     take.extend_from_slice(chunk.audio());
    /// }
    /// assert_eq!(take.len(), 512);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn get(&self, index: usize) -> Option<Recorder<'_>> {
        let state = self.states.get(index)?;
        Some(Recorder {
            state,
            input_count: self.input_count,
        })
    }
}

/// A borrowed view for starting and stopping one recorder, not a handle:
/// recorders always exist, so nothing is held or freed.
#[derive(Debug)]
pub struct Recorder<'a> {
    state: &'a RecordingState,
    /// How many inputs exist, so a tap past them is refused.
    input_count: usize,
}

impl Recorder<'_> {
    /// Records `tap` from the renderer's next block. On a recorder already
    /// armed or recording it replaces what was set, in the same stream of
    /// chunks with no gap. Refused for an input past the last.
    pub fn record(&self, tap: Tap) -> Result<(), RecordError> {
        self.check(tap)?;
        self.state.set(Some((tap, None)));
        Ok(())
    }

    /// Records `tap` from the frame `start` falls on, or from the next block
    /// once `start` has passed; waits while the clock is not running. On a
    /// recorder already armed or recording it replaces what was set, and
    /// nothing is recorded until `start`. Refused for an input past the last.
    pub fn record_at(&self, tap: Tap, start: TickPos) -> Result<(), RecordError> {
        self.check(tap)?;
        self.state.set(Some((tap, Some(start))));
        Ok(())
    }

    /// Not recorded from the renderer's next block.
    pub fn stop(&self) {
        self.state.set(None);
    }

    /// Refuses an input past the last.
    fn check(&self, tap: Tap) -> Result<(), RecordError> {
        if let Tap::Input(index) = tap
            && index >= self.input_count
        {
            return Err(RecordError::NoSuchInput);
        }
        Ok(())
    }
}

/// Nothing was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RecordError {
    /// Past the last input.
    #[error("no such input")]
    NoSuchInput,
}

/// One recorder's audio as one ring entry, at most a block, the most the
/// realtime side writes of a recorder at a time.
#[derive(Debug, Clone, Copy)]
pub struct Chunk {
    pub recorder: usize,
    /// Dropped by a full ring since this recorder's last chunk, so the app
    /// can pad the gap and keep counting. Frames lost at a take's end come
    /// on a chunk of no audio.
    pub lost: FrameCount,
    /// How many of `samples` are audio; fewer than a block only at a take's
    /// edges and in short blocks.
    frames: FrameCount,
    samples: [StereoSample; BLOCK_LENGTH.0],
}

impl Chunk {
    pub fn audio(&self) -> &[StereoSample] {
        &self.samples[..self.frames.0]
    }
}

/// Every recorder's audio, read on a thread of its own or on the control
/// side; either way often enough that the ring never fills between reads.
#[derive(Debug)]
pub struct Recordings {
    /// Every recorder's chunks through one ring, each labelled with its
    /// recorder.
    consumer: Consumer<Chunk>,
}

impl Recordings {
    /// Every chunk recorded so far, in order. Those not iterated before the
    /// iterator drops stay for the next call.
    pub fn drain(&mut self) -> impl Iterator<Item = Chunk> + '_ {
        let available = self.consumer.slots();
        let chunks = self
            .consumer
            .read_chunk(available)
            .expect("reads no more than are available");
        chunks.into_iter()
    }
}

pub(crate) fn create(
    config: RecordersConfig,
    input_count: usize,
) -> (Recorders, realtime::Recorders, Recordings) {
    let RecordersConfig {
        count,
        queue_length,
    } = config;
    let mut states = Vec::with_capacity(count);
    let mut realtime_recorders = Vec::with_capacity(count);
    for _ in 0..count {
        let state = Arc::new(RecordingState::new());
        realtime_recorders.push(realtime::Recorder::new(Arc::clone(&state)));
        states.push(state);
    }
    // Sized for every recorder recording at once, a chunk each per block,
    // so each still holds `queue_length` frames.
    let chunks = count * queue_length.0.div_ceil(BLOCK_LENGTH.0);
    let (producer, consumer) = RingBuffer::new(chunks);
    let realtime = realtime::Recorders::new(realtime_recorders.into_boxed_slice(), producer);
    let recorders = Recorders {
        states: states.into_boxed_slice(),
        input_count,
    };
    (recorders, realtime, Recordings { consumer })
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use rtrb::Producer;

    use super::{Chunk, RecordingState, Tap};
    use crate::clock::ClockPos;
    use crate::clock::realtime::TickRange;
    use crate::format::{FrameCount, FramePos, StereoSample};
    use crate::renderer::BLOCK_LENGTH;

    #[derive(Debug)]
    pub(crate) struct Recorder {
        state: Arc<RecordingState>,
        /// Frames dropped by a full ring since this recorder's last chunk
        /// went in; carried on the next one that fits.
        lost: FrameCount,
    }

    impl Recorder {
        pub(crate) fn new(state: Arc<RecordingState>) -> Self {
            Self {
                state,
                lost: FrameCount(0),
            }
        }
    }

    #[derive(Debug)]
    pub(crate) struct Recorders {
        /// By index, the same on both sides and in a chunk's `recorder`.
        recorders: Box<[Recorder]>,
        /// Every recorder's chunks go through this one ring.
        producer: Producer<Chunk>,
    }

    impl Recorders {
        pub(crate) fn new(recorders: Box<[Recorder]>, producer: Producer<Chunk>) -> Self {
            Self {
                recorders,
                producer,
            }
        }

        /// Called at every tap point every block, so a `record` or `stop`
        /// lands on a block boundary and a start tick on its own frame.
        /// One chunk per recorder recording `tap`; a chunk that does not
        /// fit is added to its recorder's `lost` instead.
        pub(crate) fn record(
            &mut self,
            tap: Tap,
            block: &[StereoSample],
            range: Option<TickRange>,
        ) {
            for (index, recorder) in self.recorders.iter_mut().enumerate() {
                let Some((tap_recorded, start)) = recorder.state.get() else {
                    // Stopped with frames lost: a chunk of no audio carries
                    // the count, so it is not put on the recorder's next take.
                    if recorder.lost > FrameCount(0) {
                        let chunk = Chunk {
                            recorder: index,
                            lost: recorder.lost,
                            frames: FrameCount(0),
                            samples: [[0.0; 2]; BLOCK_LENGTH.0],
                        };
                        if self.producer.push(chunk).is_ok() {
                            recorder.lost = FrameCount(0);
                        }
                    }
                    continue;
                };
                if tap_recorded != tap {
                    continue;
                }
                let start = start.map(ClockPos::from);
                let offset = match (range, start) {
                    (_, None) => FramePos(0),
                    // Scheduled on a clock not running: waits for it.
                    (None, Some(_)) => continue,
                    (Some(range), Some(start)) if start < range.start => FramePos(0),
                    (Some(range), Some(start)) => match range.frame_of(start) {
                        Some(frame) => frame,
                        None => continue,
                    },
                };
                let audio = &block[offset.0..];
                let mut samples = [[0.0; 2]; BLOCK_LENGTH.0];
                samples[..audio.len()].copy_from_slice(audio);
                let chunk = Chunk {
                    recorder: index,
                    lost: recorder.lost,
                    frames: FrameCount(audio.len()),
                    samples,
                };
                match self.producer.push(chunk) {
                    Ok(()) => recorder.lost = FrameCount(0),
                    Err(_) => recorder.lost += FrameCount(audio.len()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_recorder_is_set_to_comes_back_as_it_went_in() {
        let highest_input = (1 << RecordingState::INPUT_BITS) - 1;
        let highest_tick = TickPos::MAX;
        let cases = [
            None,
            Some((Tap::MainOut, None)),
            Some((Tap::MainOut, Some(TickPos(0)))),
            Some((Tap::Input(0), Some(TickPos(3840)))),
            Some((Tap::Input(highest_input), None)),
            Some((Tap::Input(highest_input), Some(highest_tick))),
        ];
        let state = RecordingState::new();
        assert_eq!(state.get(), None);
        for recording in cases {
            state.set(recording);
            assert_eq!(state.get(), recording);
        }
    }
}
