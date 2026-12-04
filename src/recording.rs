use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rtrb::{Consumer, RingBuffer};
use thiserror::Error;

use crate::clock::ClockPos;
use crate::format::{FrameCount, StereoSample};
use crate::renderer::BLOCK_LENGTH;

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
    /// The `Option<Tap>` it records from, as one word so a change is one
    /// store: the kind in the top `KIND_BITS`, the index below. No tap at
    /// `create`. Read at each tap point, so a change lands on a block
    /// boundary; only a start tick falls inside a block.
    tap: AtomicU64,
    /// The tick a take starts at, as `ClockPos` bits, since there is no
    /// atomic float. Negative infinity unless scheduled: before every
    /// tick, so a take starts as soon as its tap is set, clock running or
    /// not.
    start: AtomicU64,
}

impl RecordingState {
    /// Room for 256 kinds of tap, each indexing far past any count we size.
    const KIND_BITS: u32 = 8;
    const INDEX_BITS: u32 = u64::BITS - Self::KIND_BITS;

    /// Kinds; not recording is zero, so a fresh word is no tap.
    const NO_TAP: u64 = 0;
    const MAIN_OUT: u64 = 1;
    const INPUT: u64 = 2;

    fn new() -> Self {
        Self {
            tap: AtomicU64::new(Self::NO_TAP << Self::INDEX_BITS),
            start: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
        }
    }

    /// `None` stops recording. An index is checked against its count first,
    /// so it fits `INDEX_BITS`.
    fn set_tap(&self, tap: Option<Tap>) {
        let (kind, index) = match tap {
            None => (Self::NO_TAP, 0),
            Some(Tap::MainOut) => (Self::MAIN_OUT, 0),
            Some(Tap::Input(index)) => (Self::INPUT, index as u64),
        };
        // Release: the start is set first, so a renderer that sees the new
        // tap sees its start too.
        self.tap
            .store(kind << Self::INDEX_BITS | index, Ordering::Release);
    }

    fn tap(&self) -> Option<Tap> {
        // Acquire: pairs with `set_tap`.
        let packed = self.tap.load(Ordering::Acquire);
        let kind = packed >> Self::INDEX_BITS;
        let index = (packed & ((1 << Self::INDEX_BITS) - 1)) as usize;
        match kind {
            Self::NO_TAP => None,
            Self::MAIN_OUT => Some(Tap::MainOut),
            Self::INPUT => Some(Tap::Input(index)),
            _ => unreachable!("only `set_tap` stores a tap"),
        }
    }

    /// `None` starts as soon as the tap is set, clock running or not.
    fn set_start(&self, start: Option<ClockPos>) {
        let bits = start.map_or(f64::NEG_INFINITY, |start| start.0).to_bits();
        self.start.store(bits, Ordering::Relaxed);
    }

    /// `None` when not scheduled on the clock.
    fn start(&self) -> Option<ClockPos> {
        // Acquire: so a tap read after it is not read before it.
        let start = f64::from_bits(self.start.load(Ordering::Acquire));
        if start == f64::NEG_INFINITY {
            return None;
        }
        Some(ClockPos(start))
    }

    /// The tap and its start as control set them together; `None` when not
    /// recording. The tap is read on both sides of the start, so a start
    /// read while control changes both is never paired with the other tap.
    fn snapshot(&self) -> Option<(Tap, Option<ClockPos>)> {
        // Two tries, so a control side changing the tap nonstop cannot hold
        // the renderer here.
        for _ in 0..2 {
            let tap = self.tap();
            let start = self.start();
            if self.tap() != tap {
                continue;
            }
            // Not recording.
            let tap = tap?;
            return Some((tap, start));
        }
        // Still changing, so control is between takes: the old one is over,
        // and the next block finds the new one.
        None
    }
}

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
    ///     recorders: 1,
    ///     ring_length: generations::FrameCount(24_000),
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
        // Clears a start an earlier `record_at` left, before the tap
        // publishes it.
        self.state.set_start(None);
        self.state.set_tap(Some(tap));
        Ok(())
    }

    /// Records `tap` from the frame `start` falls on, or from the next block
    /// once `start` has passed; waits while the clock is not running. On a
    /// recorder already armed or recording it replaces what was set, and
    /// nothing is recorded until `start`. Refused for an input past the last.
    pub fn record_at(&self, tap: Tap, start: ClockPos) -> Result<(), RecordError> {
        self.check(tap)?;
        // The start first: the tap publishes it.
        self.state.set_start(Some(start));
        self.state.set_tap(Some(tap));
        Ok(())
    }

    /// Not recorded from the renderer's next block.
    pub fn stop(&self) {
        self.state.set_tap(None);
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
    count: usize,
    ring_length: FrameCount,
    input_count: usize,
) -> (Recorders, realtime::Recorders, Recordings) {
    let mut states = Vec::with_capacity(count);
    let mut realtime_recorders = Vec::with_capacity(count);
    for _ in 0..count {
        let state = Arc::new(RecordingState::new());
        realtime_recorders.push(realtime::Recorder::new(Arc::clone(&state)));
        states.push(state);
    }
    // Sized for every recorder recording at once, a chunk each per block,
    // so each still holds `ring_length` frames.
    let chunks = count * ring_length.0.div_ceil(BLOCK_LENGTH.0);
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
                let Some((tap_recorded, start)) = recorder.state.snapshot() else {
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
