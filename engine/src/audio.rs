pub(crate) mod voice;

use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};
use thiserror::Error;

use self::voice::{Event, Play, VoiceError, VoiceId, VoicesConfig};
use crate::format::{ChannelLayout, FrameCount, FramePos};

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct AudioConfig {
    /// How many places there are, each holding at most one audio.
    pub count: usize,
    /// Loads and clears sent whose replies the control side has not yet
    /// taken back; in practice, those sent within one block.
    pub queue_length: usize,
    pub voices: VoicesConfig,
}

/// Small sizes for tests and examples: a little loaded audio.
impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            count: 8,
            queue_length: 8,
            voices: VoicesConfig::default(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct AudioBuffer {
    pub(crate) samples: Vec<f32>,
    pub(crate) layout: ChannelLayout,
}

impl AudioBuffer {
    /// Whole frames only; refused samples come back in the error.
    pub(crate) fn new(samples: Vec<f32>, layout: ChannelLayout) -> Result<Self, LoadError> {
        if !samples.len().is_multiple_of(layout.count()) {
            return Err(LoadError::PartFrame(samples));
        }
        Ok(Self { samples, layout })
    }
}

/// Nothing was loaded; the samples come back in it.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("the samples end part-way through a frame")]
    PartFrame(Vec<f32>),
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull(Vec<f32>),
}

impl LoadError {
    pub fn into_samples(self) -> Vec<f32> {
        match self {
            Self::PartFrame(samples) | Self::QueueFull(samples) => samples,
        }
    }
}

/// One place's settings, stored by the control side and read by the
/// renderer each block. The control side keeps the start at or before
/// the end and the end inside the audio; a load sets them to the whole of
/// the new audio and turns looping off.
#[derive(Debug)]
pub(crate) struct AudioPlaceState {
    /// The frame a voice plays from.
    start: AtomicUsize,
    /// One past the last frame a voice plays.
    end: AtomicUsize,
    /// Whether a voice at the end goes back to the start instead of ending.
    looping: AtomicBool,
}

impl AudioPlaceState {
    /// An empty place has no frames.
    fn new() -> Self {
        Self {
            start: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            looping: AtomicBool::new(false),
        }
    }

    // Relaxed throughout: each value is a whole change on its own.

    fn start(&self) -> FramePos {
        FramePos(self.start.load(Ordering::Relaxed))
    }

    fn set_start(&self, start: FramePos) {
        self.start.store(start.0, Ordering::Relaxed);
    }

    fn end(&self) -> FramePos {
        FramePos(self.end.load(Ordering::Relaxed))
    }

    fn set_end(&self, end: FramePos) {
        self.end.store(end.0, Ordering::Relaxed);
    }

    fn looping(&self) -> bool {
        self.looping.load(Ordering::Relaxed)
    }

    fn set_looping(&self, looping: bool) {
        self.looping.store(looping, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct Audio {
    loads: Producer<(usize, Option<AudioBuffer>)>,
    /// One per message sent: what the renderer replaced, dropped here.
    returns: Consumer<Option<AudioBuffer>>,
    /// Plays and stops, for every place.
    commands: Producer<Event>,
    /// The last play's number, 0 before any, so no id is 0. One count for
    /// every place, so a stop sent to the wrong place matches nothing.
    played: u32,
    /// By index, the same on both sides.
    entries: Box<[AudioPlaceEntry]>,
    queue_length: usize,
    /// Messages sent whose replies are not yet drained. Kept at most the
    /// queue length, so neither ring can fill and the renderer's reply
    /// always has room.
    owed: usize,
}

impl Audio {
    fn new(
        loads: Producer<(usize, Option<AudioBuffer>)>,
        returns: Consumer<Option<AudioBuffer>>,
        commands: Producer<Event>,
        states: Box<[Arc<AudioPlaceState>]>,
        queue_length: usize,
    ) -> Self {
        let entries = states.into_iter().map(AudioPlaceEntry::new).collect();
        Self {
            loads,
            returns,
            commands,
            played: 0,
            entries,
            queue_length,
            owed: 0,
        }
    }

    /// Drops every reply on this side, so the renderer never frees.
    fn drain(&mut self) {
        while self.returns.pop().is_ok() {
            self.owed -= 1;
        }
    }

    /// `None` past the last place.
    pub fn get(&mut self, index: usize) -> Option<AudioPlace<'_>> {
        (index < self.entries.len()).then_some(AudioPlace { audio: self, index })
    }
}

/// What the control side holds of one place.
#[derive(Debug)]
struct AudioPlaceEntry {
    state: Arc<AudioPlaceState>,
    /// Its audio in frames, 0 while empty, to check its points against.
    /// Not shared: the renderer goes by the buffer it holds.
    length: FrameCount,
}

impl AudioPlaceEntry {
    fn new(state: Arc<AudioPlaceState>) -> Self {
        Self {
            state,
            length: FrameCount(0),
        }
    }
}

/// Names a place, not what is loaded there, so every copy plays whatever
/// the place holds now. Only [`Audio`] makes one, so it is always in range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioPlaceId(usize);

impl AudioPlaceId {
    /// The place's number, to save or show; [`Audio::get`] turns it back.
    pub fn index(self) -> usize {
        self.0
    }
}

/// A borrowed view for loading one place, not a handle: places always
/// exist, so nothing is held or freed.
#[derive(Debug)]
pub struct AudioPlace<'a> {
    audio: &'a mut Audio,
    index: usize,
}

impl AudioPlace<'_> {
    /// For a voice or a track to name this place by, once the view is gone.
    pub fn id(&self) -> AudioPlaceId {
        AudioPlaceId(self.index)
    }

    /// Replaces what the place holds from the renderer's next block; a
    /// refused load hands the samples back.
    ///
    /// ```no_run
    /// use engine::ChannelLayout;
    ///
    /// let engine::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = engine::create(engine::Config::default());
    /// let mut audio = control.audio().get(0).expect("the default has 8 places");
    /// audio.load(vec![0.5; 48_000], ChannelLayout::Mono)?;
    /// let place = audio.id();
    /// let voice = control.voices().play(place)?;
    ///
    /// // Heard from the renderer's next block until it is stopped.
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// control.voices().stop(voice)?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    ///
    /// // Empty again from the next block.
    /// control.audio().get(0).expect("still there").clear()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(&mut self, samples: Vec<f32>, layout: ChannelLayout) -> Result<(), LoadError> {
        self.audio.drain();
        let buffer = AudioBuffer::new(samples, layout)?;
        if self.audio.owed == self.audio.queue_length {
            return Err(LoadError::QueueFull(buffer.samples));
        }
        let frames = buffer.samples.len() / buffer.layout.count();
        self.audio
            .loads
            .push((self.index, Some(buffer)))
            .expect("owed below the queue length leaves room");
        self.audio.owed += 1;
        let entry = &mut self.audio.entries[self.index];
        entry.length = FrameCount(frames);
        // New audio plays whole; the renderer sees this a block before the
        // audio at most.
        entry.state.set_start(FramePos(0));
        entry.state.set_end(FramePos(frames));
        entry.state.set_looping(false);
        Ok(())
    }

    /// Empties the place from the renderer's next block.
    pub fn clear(&mut self) -> Result<(), ClearError> {
        self.audio.drain();
        if self.audio.owed == self.audio.queue_length {
            return Err(ClearError::QueueFull);
        }
        self.audio
            .loads
            .push((self.index, None))
            .expect("owed below the queue length leaves room");
        self.audio.owed += 1;
        let entry = &mut self.audio.entries[self.index];
        entry.length = FrameCount(0);
        entry.state.set_start(FramePos(0));
        entry.state.set_end(FramePos(0));
        Ok(())
    }

    /// The frame voices started from now on play from; at most the end.
    ///
    /// ```no_run
    /// use engine::{ChannelLayout, FramePos};
    ///
    /// let engine::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = engine::create(engine::Config::default());
    /// let mut audio = control.audio().get(0).expect("the default has 8 places");
    /// audio.load(vec![0.5; 48_000], ChannelLayout::Mono)?;
    ///
    /// // The middle half. The end first: the start may not pass it.
    /// audio.set_end(FramePos(36_000))?;
    /// audio.set_start(FramePos(12_000))?;
    /// let place = audio.id();
    /// control.voices().play(place)?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    ///
    /// // Heard on the voice already sounding, which stops there.
    /// control
    ///     .audio()
    ///     .get(0)
    ///     .expect("still there")
    ///     .set_end(FramePos(24_000))?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_start(&self, start: FramePos) -> Result<(), PointError> {
        let entry = &self.audio.entries[self.index];
        if start > entry.state.end() {
            return Err(PointError::StartPastEnd);
        }
        entry.state.set_start(start);
        Ok(())
    }

    /// One past the last frame played, from the renderer's next block, by
    /// sounding voices too; from the start to the audio's length.
    pub fn set_end(&self, end: FramePos) -> Result<(), PointError> {
        let entry = &self.audio.entries[self.index];
        if end < entry.state.start() {
            return Err(PointError::StartPastEnd);
        }
        if end.0 > entry.length.0 {
            return Err(PointError::PastAudio);
        }
        entry.state.set_end(end);
        Ok(())
    }

    /// Whether a voice at the end goes back to the start instead of
    /// ending, from the renderer's next block. Turned off, sounding voices
    /// play out to the end.
    ///
    /// ```no_run
    /// use engine::ChannelLayout;
    ///
    /// let engine::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = engine::create(engine::Config::default());
    /// let mut audio = control.audio().get(0).expect("the default has 8 places");
    /// audio.load(vec![0.5; 300], ChannelLayout::Mono)?;
    ///
    /// // After the load, which turns it off.
    /// audio.set_looping(true);
    /// let place = audio.id();
    /// control.voices().play(place)?;
    /// // One play, round and round: the whole period is filled.
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    ///
    /// // This time round is the voice's last. To cut it short, stop it.
    /// control
    ///     .audio()
    ///     .get(0)
    ///     .expect("still there")
    ///     .set_looping(false);
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_looping(&self, looping: bool) {
        let entry = &self.audio.entries[self.index];
        entry.state.set_looping(looping);
    }

    /// Starts a voice of this place from the renderer's next block.
    pub fn play(&mut self) -> Result<VoiceId, VoiceError> {
        // Past `u32::MAX` it starts again at 1, since 0 is never an id.
        let number = self.audio.played.wrapping_add(1).max(1);
        let id = VoiceId {
            place: self.index,
            number,
        };
        // Played now: from the block's first frame, at full velocity.
        let event = Event::Play(Play {
            place: self.index,
            number,
            offset: FramePos(0),
            velocity: NonZeroU8::MAX,
        });
        self.audio
            .commands
            .push(event)
            .map_err(|_| VoiceError::QueueFull)?;
        // Counted only once sent, so a refused play uses no number.
        self.audio.played = number;
        Ok(id)
    }

    /// Does nothing once the voice has ended or been stolen, so a stale id
    /// never stops a newer voice.
    pub fn stop(&mut self, id: VoiceId) -> Result<(), VoiceError> {
        self.audio
            .commands
            .push(Event::Stop(id))
            .map_err(|_| VoiceError::QueueFull)
    }
}

/// Nothing was cleared; the place is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ClearError {
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull,
}

/// Nothing was set; the place's points are as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PointError {
    #[error("the start would be past the end")]
    StartPastEnd,
    #[error("the end would be past the audio's last frame")]
    PastAudio,
}

pub(crate) fn create(config: AudioConfig) -> (Audio, realtime::Audio) {
    let count = config.count;
    let (loads_control, loads_realtime) = RingBuffer::new(config.queue_length);
    let (returns_realtime, returns_control) = RingBuffer::new(config.queue_length);
    let (commands_control, commands_realtime) =
        RingBuffer::<Event>::new(config.voices.queue_length);
    let states: Box<[Arc<AudioPlaceState>]> = (0..count)
        .map(|_| Arc::new(AudioPlaceState::new()))
        .collect();
    let realtime = realtime::Audio::new(
        states.clone(),
        loads_realtime,
        returns_realtime,
        commands_realtime,
        config.voices.per_audio,
    );
    let control = Audio::new(
        loads_control,
        returns_control,
        commands_control,
        states,
        config.queue_length,
    );
    (control, realtime)
}

pub(crate) mod realtime {
    use std::sync::Arc;

    use rtrb::{Consumer, Producer};

    use super::voice::realtime::Voice;
    use super::voice::{Event, Play, VoiceId};
    use super::{AudioBuffer, AudioPlaceState};
    use crate::format::{FramePos, StereoSample};

    #[derive(Debug)]
    pub(crate) struct Audio {
        /// In `create`'s order, so a message's index names the same place
        /// on both sides; never resized.
        places: Box<[AudioPlace]>,
        loads: Consumer<(usize, Option<AudioBuffer>)>,
        /// Never full: the control side sends only while it has room for
        /// every reply.
        returns: Producer<Option<AudioBuffer>>,
        /// Plays and stops, for every place.
        commands: Consumer<Event>,
    }

    impl Audio {
        pub(super) fn new(
            states: Box<[Arc<AudioPlaceState>]>,
            loads: Consumer<(usize, Option<AudioBuffer>)>,
            returns: Producer<Option<AudioBuffer>>,
            commands: Consumer<Event>,
            voices_per_audio: usize,
        ) -> Self {
            let places = states
                .into_iter()
                .map(|state| AudioPlace::new(state, voices_per_audio))
                .collect();
            Self {
                places,
                loads,
                returns,
                commands,
            }
        }

        /// Takes in every load and clear since the last block, replying to
        /// each with what it replaced, then every play and stop, in the
        /// order sent. `replaced` hears each place changed, so voices
        /// reading its old audio can end.
        pub(crate) fn receive(&mut self, mut replaced: impl FnMut(usize)) {
            while let Ok((index, buffer)) = self.loads.pop() {
                let old = self.places[index].replace(buffer);
                self.returns
                    .push(old)
                    .expect("the control side leaves room for every reply");
                replaced(index);
            }
            // After the loads, so a play sent with a load starts on the new
            // audio.
            while let Ok(event) = self.commands.pop() {
                self.handle(event);
            }
        }

        /// One play or stop, from the ring or the sequencer, handed to its
        /// place.
        pub(crate) fn handle(&mut self, event: Event) {
            match event {
                Event::Play(play) => self.places[play.place].play(play),
                Event::Stop(id) => self.places[id.place].stop(id),
            }
        }

        /// Adds every place's sounding voices into `out`, after `receive`.
        /// `scratch` is each voice's working space in turn, as long as
        /// `out` at least.
        pub(crate) fn render(&mut self, out: &mut [StereoSample], scratch: &mut [StereoSample]) {
            for place in self.places.iter_mut() {
                place.render(out, scratch);
            }
        }

        /// `None` while the place is empty.
        pub(crate) fn buffer(&self, place: usize) -> Option<&AudioBuffer> {
            self.places[place].buffer.as_ref()
        }

        /// The frame a voice of `place` plays from.
        pub(crate) fn start(&self, place: usize) -> FramePos {
            self.places[place].state.start()
        }

        /// One past the last frame `place`'s voices play. Set a block before
        /// the audio it was checked against arrives, so it can be past the
        /// buffer held now.
        pub(crate) fn end(&self, place: usize) -> FramePos {
            self.places[place].state.end()
        }

        /// The frame `place`'s voices go back to at the end: its start
        /// while it is looping, `None` while it is not.
        pub(crate) fn loop_start(&self, place: usize) -> Option<FramePos> {
            let state = &self.places[place].state;
            state.looping().then(|| state.start())
        }
    }

    #[derive(Debug)]
    struct AudioPlace {
        buffer: Option<AudioBuffer>,
        state: Arc<AudioPlaceState>,
        /// A free slot holds none; never resized.
        voices: Box<[Option<Voice>]>,
        /// Voices started here so far, each stamped with it as its age.
        started: u64,
    }

    impl AudioPlace {
        fn new(state: Arc<AudioPlaceState>, voice_count: usize) -> Self {
            Self {
                buffer: None,
                state,
                voices: vec![None; voice_count].into_boxed_slice(),
                started: 0,
            }
        }

        /// Hands back what it held rather than dropping it, so it is freed
        /// on the control side.
        fn replace(&mut self, buffer: Option<AudioBuffer>) -> Option<AudioBuffer> {
            std::mem::replace(&mut self.buffer, buffer)
        }

        /// Starts a voice at the place's start as it is now.
        fn play(&mut self, play: Play) {
            // `None` sorts first, so a free slot is taken; with none free
            // the oldest is cut, since a play must sound.
            let slot = self
                .voices
                .iter_mut()
                .min_by_key(|slot| slot.map(|voice| voice.started))
                .expect("an audio has at least one voice");
            let start = self.state.start();
            *slot = Some(Voice::new(
                play.number,
                self.started,
                start,
                play.offset,
                play.velocity,
            ));
            self.started += 1;
        }

        /// Adds each of its sounding voices into `out`. `scratch` is each
        /// voice's working space in turn, as long as `out` at least.
        fn render(&mut self, out: &mut [StereoSample], scratch: &mut [StereoSample]) {
            let Some(buffer) = &self.buffer else {
                // Empty: its voices end.
                self.voices.fill(None);
                return;
            };
            // Once a block, so every voice of the place stops or goes back
            // at the same frame.
            let loop_start = self.state.looping().then(|| self.state.start());
            let end = self.state.end();
            for slot in self.voices.iter_mut() {
                if let Some(voice) = slot
                    && !voice.render(out, scratch, buffer, loop_start, end)
                {
                    *slot = None;
                }
            }
        }

        /// Ends the voice `id` names; nothing once it has ended or been
        /// stolen.
        fn stop(&mut self, id: VoiceId) {
            let playing = self
                .voices
                .iter_mut()
                .find(|slot| slot.is_some_and(|voice| voice.number == id.number));
            if let Some(slot) = playing {
                *slot = None;
            }
        }
    }
}
