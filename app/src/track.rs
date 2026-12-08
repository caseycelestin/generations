//! A track: one audio source, and what the engine does for it.

use std::path::Path;

use engine::{AudioPlaceId, Control, VoiceError};
use thiserror::Error;

use crate::decode::{self, DecodeError};
use crate::resample::{self, ResampleError};

/// What the app holds of one track.
#[derive(Debug)]
pub(crate) struct TrackEntry {
    /// The engine's audio place this track owns: nothing else loads it.
    place: AudioPlaceId,
}

impl TrackEntry {
    pub(crate) fn new(place: AudioPlaceId) -> Self {
        Self { place }
    }
}

/// A borrowed view of one track, not a handle: tracks always exist, so
/// nothing is held or freed.
#[derive(Debug)]
pub struct Track<'a> {
    entry: &'a TrackEntry,
    control: &'a mut Control,
}

impl<'a> Track<'a> {
    pub(crate) fn new(entry: &'a TrackEntry, control: &'a mut Control) -> Self {
        Self { entry, control }
    }

    /// Reads the WAV at `path` as this track's audio, replacing what it
    /// held, from the renderer's next block. Reads and resamples the whole
    /// file before it returns.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(Path::new("kick.wav"))?;
    /// # Ok::<(), app::LoadError>(())
    /// ```
    pub fn load(&mut self, path: &Path) -> Result<(), LoadError> {
        let decoded = decode::decode(path)?;
        let layout = decoded.layout;
        let samples = resample::resample(decoded)?;
        let audio = self.control.audio();
        let mut place = audio
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.load(samples, layout)?;
        Ok(())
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
    /// track.load(Path::new("kick.wav"))?;
    /// track.play()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn play(&mut self) -> Result<(), PlayError> {
        self.control.voices().play(self.entry.place)?;
        Ok(())
    }
}

/// Nothing was loaded; the track is as it was.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Resample(#[from] ResampleError),
    #[error("the file's audio ends part-way through a frame")]
    PartFrame,
    #[error("too many loads are waiting for the renderer")]
    QueueFull,
}

/// The engine hands the samples back in its error; a caller that gave a
/// path has no use for them, so they are dropped.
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
