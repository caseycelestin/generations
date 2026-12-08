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
        let audio = self.control.audio();
        let mut place = audio
            .get(self.entry.place.index())
            .expect("an id names a place that exists");
        place.play()?;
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
        track.load(&path).unwrap();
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
        track.load(&path).unwrap();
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
        track.load(&float_wav(&dir, 48_000, 1, &[0.5; 2])).unwrap();
        track.load(&float_wav(&dir, 48_000, 1, &[-0.25])).unwrap();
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
        app.track(0).unwrap().load(&first).unwrap();
        let second = float_wav(&dir, 48_000, 1, &[-0.25]);
        app.track(1).unwrap().load(&second).unwrap();
        app.track(1).unwrap().play().unwrap();

        let mut out = vec![0.0; 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![-0.25, -0.25]);
    }

    #[test]
    fn a_refused_load_leaves_the_track_as_it_was() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(&float_wav(&dir, 48_000, 1, &[0.5])).unwrap();

        let refused = track.load(&dir.path().join("missing.wav")).unwrap_err();
        assert!(matches!(refused, LoadError::Decode(DecodeError::Io(_))));
        track.play().unwrap();
        let mut out = vec![0.0; 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.5, 0.5]);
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
            track.load(&path).unwrap();
        }
        let refused = track.load(&path).unwrap_err();
        assert!(matches!(refused, LoadError::QueueFull));
    }
}
