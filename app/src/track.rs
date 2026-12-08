//! A track: one audio source, and what the engine does for it.

use std::path::Path;

use engine::{AudioPlaceId, Control};
use thiserror::Error;

use crate::decode::{self, DecodeError};
use crate::resample::{self, ResampleError};

/// One audio source. It owns one of the engine's audio places and is the
/// only thing that loads it.
#[derive(Debug)]
pub struct Track {
    place: AudioPlaceId,
}

impl Track {
    pub(crate) fn new(place: AudioPlaceId) -> Self {
        Self { place }
    }

    /// Reads the WAV at `path` as this track's audio, replacing what it
    /// held, from the renderer's next block. Reads and resamples the whole
    /// file before it returns.
    pub(crate) fn load(&mut self, control: &mut Control, path: &Path) -> Result<(), LoadError> {
        let decoded = decode::decode(path)?;
        let layout = decoded.layout;
        let samples = resample::resample(decoded)?;
        let audio = control.audio();
        let mut place = audio
            .get(self.place.index())
            .expect("an id names a place that exists");
        place.load(samples, layout)?;
        Ok(())
    }
}

/// Nothing was loaded; the track is as it was.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("there is no track {0}")]
    NoSuchTrack(usize),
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
