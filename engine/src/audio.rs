mod buffer;
pub(crate) mod events;
mod loading;
mod place;
mod scheduled;

use self::buffer::AudioBuffer;
pub use self::buffer::LoadError;
use self::events::{Event, EventReceiver, EventSender, StartedBy, VoiceError};
pub use self::loading::ClearError;
use self::loading::{LoadReceiver, LoadSender};
pub use self::place::PointError;
use self::place::{AudioPlace, AudioPlaceControl};
pub use self::scheduled::Schedule;
use self::scheduled::{ScheduledControl, ScheduledPlays};
use crate::clock::TickRange;
use crate::format::{ChannelLayout, FrameCount, FramePos, StereoSample};
use crate::time::TickPos;

/// Fixed for the run.
#[derive(Debug, Clone, Copy)]
pub struct AudioConfig {
    /// How many places there are, each holding at most one audio.
    pub count: usize,
    /// Loads and clears sent whose replies the control side has not yet
    /// taken back; in practice, those sent within one block.
    pub load_queue_length: usize,
    /// Plays and stops that can wait between two blocks.
    pub event_queue_length: usize,
    /// Voices each audio place has of its own. Above zero.
    pub voices_per_audio: usize,
    /// Scheduled plays there can be at once, for every place together.
    pub scheduled_count: usize,
}

/// Small sizes for tests and examples: a little loaded audio.
impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            count: 8,
            load_queue_length: 8,
            event_queue_length: 256,
            voices_per_audio: 4,
            scheduled_count: 128,
        }
    }
}

pub(crate) fn create(config: AudioConfig) -> (AudioHandle, Audio) {
    assert!(
        config.voices_per_audio > 0,
        "an audio needs at least one voice"
    );
    let (load_sender, load_receiver) = loading::create(config.load_queue_length);
    let (event_sender, event_receiver) = events::create(config.event_queue_length);
    let (controls, places) = place::create(config.count, config.voices_per_audio);
    let (scheduled_control, scheduled) = scheduled::create(config.scheduled_count);
    let control = AudioHandle::new(load_sender, event_sender, controls, scheduled_control);
    let realtime = Audio::new(load_receiver, event_receiver, places, scheduled);
    (control, realtime)
}

#[derive(Debug)]
pub struct AudioHandle {
    /// Loads and clears, for every place.
    load_sender: LoadSender,
    /// Plays and stops, for every place.
    event_sender: EventSender,
    /// By index, the same on both sides.
    entries: Box<[AudioPlaceControl]>,
    /// Scheduled plays, for every place.
    scheduled: ScheduledControl,
}

impl AudioHandle {
    fn new(
        load_sender: LoadSender,
        event_sender: EventSender,
        entries: Box<[AudioPlaceControl]>,
        scheduled: ScheduledControl,
    ) -> Self {
        Self {
            load_sender,
            event_sender,
            entries,
            scheduled,
        }
    }

    /// `None` past the last place.
    pub fn get(&mut self, index: usize) -> Option<AudioPlaceHandle<'_>> {
        (index < self.entries.len()).then_some(AudioPlaceHandle { audio: self, index })
    }
}

/// Names a place, not what is loaded there, so every copy plays whatever
/// the place holds now. Only [`AudioHandle`] makes one, so it is always in
/// range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AudioPlaceId(usize);

impl AudioPlaceId {
    /// The place's number, to save or show; [`AudioHandle::get`] turns it back.
    pub fn index(self) -> usize {
        self.0
    }
}

/// One play, never reused, so a stale id names no voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId {
    /// The place it plays, so a lookup scans only that place's voices.
    place: usize,
    number: u32,
}

/// One scheduled play, never reused, so a stale id cancels nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScheduledId(u32);

/// The control side's handle to one place, borrowed for as long as it is
/// used: places always exist, so nothing is held or freed.
#[derive(Debug)]
pub struct AudioPlaceHandle<'a> {
    audio: &'a mut AudioHandle,
    index: usize,
}

impl AudioPlaceHandle<'_> {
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
    /// let voice = audio.play()?;
    ///
    /// // Heard from the renderer's next block until it is stopped.
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// audio.stop(voice)?;
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    ///
    /// // Empty again from the next block.
    /// control.audio().get(0).expect("still there").clear()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(&mut self, samples: Vec<f32>, layout: ChannelLayout) -> Result<(), LoadError> {
        let buffer = AudioBuffer::new(samples, layout)?;
        let frames = buffer.frames();
        self.audio
            .load_sender
            .load(self.index, buffer)
            .map_err(|buffer| LoadError::QueueFull(buffer.samples))?;
        self.audio.entries[self.index].reset(frames);
        Ok(())
    }

    /// Empties the place from the renderer's next block.
    pub fn clear(&mut self) -> Result<(), ClearError> {
        self.audio.load_sender.clear(self.index)?;
        self.audio.entries[self.index].reset(FrameCount(0));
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
    /// audio.play()?;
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
        self.audio.entries[self.index].set_start(start)
    }

    /// One past the last frame played, from the renderer's next block, by
    /// sounding voices too; from the start to the audio's length.
    pub fn set_end(&self, end: FramePos) -> Result<(), PointError> {
        self.audio.entries[self.index].set_end(end)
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
    /// audio.play()?;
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
        self.audio.entries[self.index].set_looping(looping);
    }

    /// A gain on every voice of the place, sounding ones too, from the
    /// renderer's next block: 1.0 is the audio as loaded and 0.0 is
    /// silence. A value outside that is held to the nearest end. A load
    /// leaves it as it is.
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
    /// audio.set_level(0.5);
    /// audio.play()?;
    /// // Half as loud: every sample is 0.25.
    /// renderer.render(&[], &mut [0.0; 256 * 2]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_level(&self, level: f32) {
        self.audio.entries[self.index].set_level(level);
    }

    /// Starts a voice of this place from the renderer's next block.
    pub fn play(&mut self) -> Result<VoiceId, VoiceError> {
        self.audio.event_sender.play(self.index)
    }

    /// Does nothing once the voice has ended or been stolen, so a stale id
    /// never stops a newer voice.
    pub fn stop(&mut self, id: VoiceId) -> Result<(), VoiceError> {
        self.audio.event_sender.stop(StartedBy::Control(id.number))
    }

    /// Starts a play of this place at `at`, set up on the returned
    /// [`Schedule`] and put in the pool by [`Schedule::schedule`].
    ///
    /// ```no_run
    /// use engine::{ChannelLayout, PPQN, TickCount, TickPos};
    ///
    /// let engine::Created {
    ///     mut control,
    ///     mut renderer,
    ///     ..
    /// } = engine::create(engine::Config::default());
    /// let mut audio = control.audio().get(0).expect("the default has 8 places");
    /// audio.load(vec![0.5; 4_800], ChannelLayout::Mono)?;
    /// // On the second beat of every bar of 4/4, for one beat.
    /// let bar = TickCount(4 * PPQN as u32);
    /// let beat = TickCount(PPQN as u32);
    /// let id = audio
    ///     .play_at(TickPos(PPQN as u32))
    ///     .loop_every(bar)
    ///     .length(beat)
    ///     .schedule()
    ///     .expect("the pool is empty");
    ///
    /// // Heard while the clock runs, until it is cancelled.
    /// control.clock().start();
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// control.audio().get(0).expect("still there").cancel(id);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn play_at(&mut self, at: TickPos) -> Schedule<'_> {
        Schedule::new(&mut self.audio.scheduled, self.index, at)
    }

    /// Also ends the voices it started, from the renderer's next block.
    /// Does nothing once cancelled, so a stale id never cancels a newer
    /// play.
    pub fn cancel(&mut self, id: ScheduledId) {
        self.audio.scheduled.cancel(id);
        // Best effort: with the ring full, a sounding voice plays on.
        let _ = self.audio.event_sender.stop(StartedBy::Scheduled(id));
    }
}

/// The audio thread's: what [`AudioHandle`] sends to. Used only there.
#[derive(Debug)]
pub(crate) struct Audio {
    /// In `create`'s order, so a message's index names the same place
    /// on both sides; never resized.
    places: Box<[AudioPlace]>,
    /// Loads and clears, for every place.
    load_receiver: LoadReceiver,
    /// Plays and stops, for every place.
    event_receiver: EventReceiver,
    /// Scheduled plays, for every place.
    scheduled: ScheduledPlays,
}

impl Audio {
    fn new(
        load_receiver: LoadReceiver,
        event_receiver: EventReceiver,
        places: Box<[AudioPlace]>,
        scheduled: ScheduledPlays,
    ) -> Self {
        Self {
            places,
            load_receiver,
            event_receiver,
            scheduled,
        }
    }

    /// Takes in every load and clear since the last block, replying to
    /// each with what it replaced, then every play and stop, in the
    /// order sent.
    pub(crate) fn receive(&mut self) {
        self.load_receiver
            .receive(|index, buffer| self.places[index].replace(buffer));
        // After the loads, so a play sent with a load starts on the new
        // audio.
        while let Some(event) = self.event_receiver.pop() {
            self.handle(event);
        }
    }

    /// One play or stop, from the ring.
    pub(crate) fn handle(&mut self, event: Event) {
        route(&mut self.places, event);
    }

    /// Starts a voice for each active scheduled play whose next tick falls
    /// in `range`.
    pub(crate) fn play_scheduled(&mut self, range: TickRange) {
        let places = &mut self.places;
        self.scheduled.due(range, |event| route(places, event));
    }

    /// Ends every voice a scheduled play started, in every place.
    pub(crate) fn stop_scheduled_voices(&mut self) {
        for place in self.places.iter_mut() {
            place.stop_scheduled_voices();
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
}

/// A play to its place, a stop to every place, as its voices may be in any.
fn route(places: &mut [AudioPlace], event: Event) {
    match event {
        Event::Play(play) => places[play.place].handle(event),
        Event::Stop(_) => {
            for place in places.iter_mut() {
                place.handle(event);
            }
        }
    }
}
