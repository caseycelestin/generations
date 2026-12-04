use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rtrb::{Consumer, RingBuffer};

use crate::format::{FrameCount, StereoSample};
use crate::renderer::BLOCK_LENGTH;

#[derive(Debug)]
pub(crate) struct RecordingState {
    /// Its index in both sides' lists, fixed at `create`.
    id: usize,
    /// Off at `create`. Read once per block, so a change lands on a block
    /// boundary.
    recording: AtomicBool,
}

impl RecordingState {
    fn new(id: usize) -> Self {
        Self {
            id,
            recording: AtomicBool::new(false),
        }
    }
}

/// A borrowed view for starting and stopping one recorder, not a handle:
/// recorders always exist, so nothing is held or freed.
#[derive(Debug)]
pub struct Recorder<'a> {
    state: &'a RecordingState,
}

impl Recorder<'_> {
    /// Recorded from the renderer's next block.
    pub fn record(&self) {
        // Relaxed: the ring publishes the frames; the flag carries nothing
        // else.
        self.state.recording.store(true, Ordering::Relaxed);
    }

    /// Not recorded from the renderer's next block.
    pub fn stop(&self) {
        self.state.recording.store(false, Ordering::Relaxed);
    }
}

/// One recorder's audio as one ring entry, at most a block, the most the
/// realtime side writes of a recorder at a time.
#[derive(Debug, Clone, Copy)]
pub struct Chunk {
    pub recorder: usize,
    /// Dropped by a full ring since this recorder's last chunk, so the app
    /// can pad the gap and keep counting.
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

#[derive(Debug)]
pub struct Drain {
    /// Every recorder's chunks through one ring, each labelled with its
    /// recorder.
    consumer: Consumer<Chunk>,
}

impl Drain {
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

#[derive(Debug)]
pub struct Recorders {
    states: Box<[Arc<RecordingState>]>,
}

impl Recorders {
    /// `None` past the last recorder.
    pub fn get(&self, index: usize) -> Option<Recorder<'_>> {
        let state = self.states.get(index)?;
        Some(Recorder { state })
    }
}

pub(crate) fn create(count: usize, ring_length: FrameCount) -> (Recorders, realtime::Recorders) {
    let mut states = Vec::with_capacity(count);
    let mut realtime_recorders = Vec::with_capacity(count);
    for id in 0..count {
        let state = Arc::new(RecordingState::new(id));
        let (producer, consumer) = RingBuffer::new(ring_length.0);
        realtime_recorders.push(realtime::Recorder::new(Arc::clone(&state), producer));
        states.push(state);
    }
    let realtime = realtime::Recorders::new(realtime_recorders.into_boxed_slice());
    let recorders = Recorders {
        states: states.into_boxed_slice(),
    };
    (recorders, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use rtrb::Producer;

    use super::{Lifecycle, RecordingState};
    use crate::format::StereoSample;

    #[derive(Debug)]
    pub(crate) struct Recorder {
        state: Arc<RecordingState>,
        producer: Producer<StereoSample>,
    }

    impl Recorder {
        pub(crate) fn new(state: Arc<RecordingState>, producer: Producer<StereoSample>) -> Self {
            Self { state, producer }
        }

        /// Called every block, recording or not, so control's requests take
        /// effect at block boundaries.
        pub(crate) fn render(&mut self, block: &[StereoSample]) {
            let recording = self.advance_lifecycle();
            if recording {
                // A full ring takes the frames that fit, so a recording
                // loses its newest frames, never its oldest.
                let fits = block.len().min(self.producer.slots());
                if let Ok(chunk) = self.producer.write_chunk_uninit(fits) {
                    chunk.fill_from_iter(block[..fits].iter().copied());
                }
            }
        }

        /// Makes the move due this block; true if the block is recorded.
        fn advance_lifecycle(&mut self) -> bool {
            let lifecycle = &self.state.lifecycle;
            // Relaxed: each move below carries its own ordering.
            let current = Lifecycle::from_u8(lifecycle.load(Ordering::Relaxed));
            match current {
                // Acquire takes what `arm` prepared; fails only if the
                // `Recorder` was dropped first.
                Lifecycle::StartRequested => lifecycle
                    .compare_exchange(
                        Lifecycle::StartRequested as u8,
                        Lifecycle::Recording as u8,
                        Ordering::Acquire,
                        Ordering::Relaxed,
                    )
                    .is_ok(),
                Lifecycle::Recording => true,
                // Release publishes the frames already pushed. A drop that
                // turns it into `Releasing` first is ended next block.
                Lifecycle::StopRequested => {
                    let _ = lifecycle.compare_exchange(
                        Lifecycle::StopRequested as u8,
                        Lifecycle::Armed as u8,
                        Ordering::Release,
                        Ordering::Relaxed,
                    );
                    false
                }
                Lifecycle::Releasing => {
                    let _ = lifecycle.compare_exchange(
                        Lifecycle::Releasing as u8,
                        Lifecycle::Idle as u8,
                        Ordering::Release,
                        Ordering::Relaxed,
                    );
                    false
                }
                Lifecycle::Armed | Lifecycle::Idle => false,
            }
        }
    }

    #[derive(Debug)]
    pub(crate) struct Recorders {
        /// By id.
        recorders: Box<[Recorder]>,
    }

    impl Recorders {
        pub(crate) fn new(recorders: Box<[Recorder]>) -> Self {
            Self { recorders }
        }

        pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Recorder> {
            self.recorders.iter_mut()
        }
    }
}
