//! A track: one audio source, and what the engine does for it.

use std::num::NonZeroU8;
use std::path::Path;

use engine::{AudioPlaceId, ChannelLayout, Control, ScheduledId, TickPos, VoiceError};
use thiserror::Error;

use crate::decode::{self, DecodeError};
use crate::resample::{self, ResampleError};

/// A file's audio, ready for a track: at the engine's rate.
#[derive(Debug)]
pub struct Audio {
    /// Interleaved.
    samples: Vec<f32>,
    layout: ChannelLayout,
}

/// Reads the WAV at `path`, whole, and brings it to the engine's rate. The
/// slow part of loading a track: it needs no app, so it can run on any
/// thread.
///
/// ```no_run
/// use std::path::Path;
/// use std::thread;
///
/// let reading = thread::spawn(|| app::read(Path::new("kick.wav")));
/// let audio = reading.join().expect("the read does not panic")?;
/// # Ok::<(), app::ReadError>(())
/// ```
pub fn read(path: &Path) -> Result<Audio, ReadError> {
    let decoded = decode::decode(path)?;
    let layout = decoded.layout;
    let samples = resample::resample(decoded)?;
    Ok(Audio { samples, layout })
}

#[derive(Debug, Error)]
pub enum ReadError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Resample(#[from] ResampleError),
}

/// What the app holds of one track.
#[derive(Debug)]
pub(crate) struct TrackEntry {
    /// The engine's audio place this track owns: nothing else loads it.
    place: AudioPlaceId,
    /// The scheduled play on each step, if it holds a note.
    steps: [Option<ScheduledId>; crate::STEPS],
}

impl TrackEntry {
    pub(crate) fn new(place: AudioPlaceId) -> Self {
        Self {
            place,
            steps: [None; crate::STEPS],
        }
    }
}

/// A borrowed view of one track, not a handle: tracks always exist, so
/// nothing is held or freed.
#[derive(Debug)]
pub struct Track<'a> {
    entry: &'a mut TrackEntry,
    control: &'a mut Control,
}

impl<'a> Track<'a> {
    pub(crate) fn new(entry: &'a mut TrackEntry, control: &'a mut Control) -> Self {
        Self { entry, control }
    }

    /// Makes `audio` this track's, replacing what it held, from the
    /// renderer's next block. Returns at once: [`read`] did the slow part.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let audio = app::read(Path::new("kick.wav"))?;
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(audio)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(&mut self, audio: Audio) -> Result<(), LoadError> {
        let audio_handle = self.control.audio();
        let mut place = audio_handle
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.load(audio.samples, audio.layout)?;
        Ok(())
    }

    /// How loud this track is, sounding voices too, from the renderer's
    /// next block: 1.0 is the file as loaded and 0.0 is silence. A value
    /// outside that is held to the nearest end. A load leaves it as it is.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// track.set_level(0.5);
    /// // Half as loud.
    /// track.play()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_level(&mut self, level: f32) {
        let audio = self.control.audio();
        let place = audio
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.set_level(level);
    }

    /// Starts a voice on this track's audio from the renderer's next
    /// block, over any already sounding. Nothing holds the voice: it plays
    /// to its end. An empty track plays nothing.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// track.play()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn play(&mut self) -> Result<(), PlayError> {
        let audio = self.control.audio();
        let mut place = audio
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.play()?;
        Ok(())
    }

    /// Puts a note at full velocity on `step` of this track, played each
    /// time the clock passes it in the looped bar; one already there
    /// stays. Steps count from 0 to [`STEPS`](crate::STEPS); one past the
    /// last panics.
    ///
    /// ```no_run
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// // A note on every beat of the first bar.
    /// for step in [0, 2, 4, 6] {
    ///     track.set_step(step);
    /// }
    /// track.clear_step(6);
    /// ```
    pub fn set_step(&mut self, step: usize) {
        if self.entry.steps[step].is_some() {
            return;
        }
        let at = TickPos(step as u32 * crate::STEP_LENGTH.0);
        let mut place = self
            .control
            .audio()
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        let id = place
            .schedule(at, NonZeroU8::MAX, Some(crate::BAR))
            .expect("create sizes the pool to hold a note on every step");
        self.entry.steps[step] = Some(id);
    }

    /// Takes the note off `step`, if one is there. Past the last step
    /// there is nothing to take.
    pub fn clear_step(&mut self, step: usize) {
        let Some(id) = self.entry.steps.get_mut(step).and_then(Option::take) else {
            return;
        };
        let mut place = self
            .control
            .audio()
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.cancel(id);
    }
}

/// Nothing was loaded; the track is as it was.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("the file's audio ends part-way through a frame")]
    PartFrame,
    #[error("too many loads are waiting for the renderer")]
    QueueFull,
}

/// The engine hands the samples back in its error; they are dropped, since
/// the file can be read again.
impl From<engine::LoadError> for LoadError {
    fn from(e: engine::LoadError) -> Self {
        match e {
            engine::LoadError::PartFrame(_) => Self::PartFrame,
            engine::LoadError::QueueFull(_) => Self::QueueFull,
        }
    }
}

/// Nothing was played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PlayError {
    #[error("more plays are waiting than the renderer can take")]
    QueueFull,
}

impl From<VoiceError> for PlayError {
    fn from(e: VoiceError) -> Self {
        match e {
            VoiceError::QueueFull => Self::QueueFull,
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::testing::float_wav;
    use crate::{Created, create};

    #[test]
    fn a_loaded_track_plays_its_file() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5, -0.25]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.play().unwrap();

        let mut out = vec![0.0; 3 * 2];
        renderer.render(&[], &mut out);
        // Mono on both sides, then nothing.
        assert_eq!(out, vec![0.5, 0.5, -0.25, -0.25, 0.0, 0.0]);
    }

    #[test]
    fn a_file_at_another_rate_plays_for_the_same_time() {
        let dir = tempdir().unwrap();
        // A tenth of a second at twice the engine's rate.
        let path = float_wav(&dir, 96_000, 1, &[0.5; 9_600]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.play().unwrap();

        let mut out = vec![0.0; 6_000 * 2];
        renderer.render(&[], &mut out);
        let (sounding, after) = out.split_at(4_800 * 2);
        assert!((sounding[2_400 * 2] - 0.5).abs() < 0.001);
        assert!(after.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn an_empty_track_plays_nothing() {
        let Created {
            mut app,
            mut renderer,
        } = create();
        app.track(0).unwrap().play().unwrap();

        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_load_replaces_what_the_track_held() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[0.5; 2])).unwrap())
            .unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[-0.25])).unwrap())
            .unwrap();
        track.play().unwrap();

        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![-0.25, -0.25, 0.0, 0.0]);
    }

    #[test]
    fn each_track_holds_its_own_audio() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let first = float_wav(&dir, 48_000, 1, &[0.5]);
        app.track(0).unwrap().load(read(&first).unwrap()).unwrap();
        let second = float_wav(&dir, 48_000, 1, &[-0.25]);
        app.track(1).unwrap().load(read(&second).unwrap()).unwrap();
        app.track(1).unwrap().play().unwrap();

        let mut out = vec![0.0; 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![-0.25, -0.25]);
    }

    #[test]
    fn a_file_that_is_not_there_is_not_read() {
        let dir = tempdir().unwrap();
        let refused = read(&dir.path().join("missing.wav")).unwrap_err();
        assert!(matches!(refused, ReadError::Decode(DecodeError::Io(_))));
    }

    #[test]
    fn a_level_scales_what_the_track_plays() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5, -0.25]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.set_level(0.5);
        track.play().unwrap();

        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.25, 0.25, -0.125, -0.125]);
    }

    #[test]
    fn more_loads_than_the_renderer_has_taken_are_refused() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        // The renderer never runs, so no load is answered.
        let Created { mut app, .. } = create();
        let mut track = app.track(0).unwrap();
        let waiting = engine::Config::default().audio.load_queue_length;
        for _ in 0..waiting {
            track.load(read(&path).unwrap()).unwrap();
        }
        let refused = track.load(read(&path).unwrap()).unwrap_err();
        assert!(matches!(refused, LoadError::QueueFull));
    }

    /// The frames of `out` that sound, from a clock started at 120 BPM:
    /// an 8th-note step is 12,000 frames.
    fn played(app: &mut crate::App, renderer: &mut engine::Renderer, frames: usize) -> Vec<usize> {
        app.clock().set_tempo(120.0);
        app.clock().start();
        let mut out = vec![0.0; frames * 2];
        renderer.render(&[], &mut out);
        let frames = out.chunks(2).enumerate();
        frames
            .filter(|(_, frame)| frame[0] != 0.0)
            .map(|(index, _)| index)
            .collect()
    }

    #[test]
    fn a_set_step_plays_the_tracks_audio_on_that_step() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.set_step(2);

        assert_eq!(played(&mut app, &mut renderer, 24_001), vec![24_000]);
    }

    #[test]
    fn a_cleared_step_plays_nothing() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.set_step(0);
        track.set_step(1);
        track.clear_step(0);

        assert_eq!(played(&mut app, &mut renderer, 12_001), vec![12_000]);
    }

    #[test]
    fn a_step_set_twice_plays_once() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        track.set_step(0);
        track.set_step(0);

        let mut out = vec![0.0; 2];
        app.clock().start();
        renderer.render(&[], &mut out);
        // Full velocity, so a second note would double it.
        assert_eq!(out, vec![0.5, 0.5]);
    }

    #[test]
    fn each_tracks_steps_play_its_own_audio() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let first = float_wav(&dir, 48_000, 1, &[0.5]);
        app.track(0).unwrap().load(read(&first).unwrap()).unwrap();
        let second = float_wav(&dir, 48_000, 1, &[-0.25]);
        let mut track = app.track(1).unwrap();
        track.load(read(&second).unwrap()).unwrap();
        track.set_step(0);

        let mut out = vec![0.0; 2];
        app.clock().start();
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![-0.25, -0.25]);
    }

    #[test]
    fn clearing_a_step_past_the_last_does_nothing() {
        let Created { mut app, .. } = create();
        app.track(0).unwrap().clear_step(crate::STEPS);
    }

    #[test]
    #[should_panic]
    fn setting_a_step_past_the_last_panics() {
        let Created { mut app, .. } = create();
        app.track(0).unwrap().set_step(crate::STEPS);
    }
}
