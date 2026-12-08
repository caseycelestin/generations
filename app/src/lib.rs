//! What generations is, with no window: every front end is built on it.
//!
//! The app opens no audio device. [`create`] hands back the renderer for
//! the caller to drive, from a device or from a test.

mod decode;
mod resample;
mod track;

use std::path::Path;

use engine::{Control, Renderer};

pub use decode::DecodeError;
pub use resample::ResampleError;
pub use track::{LoadError, Track};

/// What [`create`] makes, each part for the thread that owns it.
#[derive(Debug)]
pub struct Created {
    /// Stays with the front end.
    pub app: App,
    /// Goes to the audio thread.
    pub renderer: Renderer,
}

#[derive(Debug)]
pub struct App {
    control: Control,
    /// One for each of the engine's audio places.
    tracks: Box<[Track]>,
}

impl App {
    /// Reads the WAV at `path` as the track's audio; see [`LoadError`] for
    /// what refuses it.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// app.load(0, Path::new("kick.wav"))?;
    /// # Ok::<(), app::LoadError>(())
    /// ```
    pub fn load(&mut self, track: usize, path: &Path) -> Result<(), LoadError> {
        let track = self
            .tracks
            .get_mut(track)
            .ok_or(LoadError::NoSuchTrack(track))?;
        track.load(&mut self.control, path)
    }
}

/// ```
/// let app::Created { mut renderer, .. } = app::create();
///
/// // Nothing is loaded, so a period is silence.
/// let mut out = [1.0; 512 * 2];
/// renderer.render(&[], &mut out);
/// assert!(out.iter().all(|&sample| sample == 0.0));
/// ```
pub fn create() -> Created {
    let config = engine::Config::default();
    // The default sizes have no recorders, so there are no recordings to
    // keep.
    let engine::Created {
        mut control,
        renderer,
        ..
    } = engine::create(config);
    let audio = control.audio();
    let tracks = (0..config.audio.count)
        .map(|index| {
            let place = audio.get(index).expect("one place for each track");
            Track::new(place.id())
        })
        .collect();
    Created {
        app: App { control, tracks },
        renderer,
    }
}
