//! What generations is, with no window: every front end is built on it.
//!
//! The app opens no audio device. [`create`] hands back the renderer for
//! the caller to drive, from a device or from a test.

mod decode;
mod resample;
#[cfg(test)]
mod testing;
mod track;

use engine::{AudioPlaceId, Control, Renderer};

pub use decode::DecodeError;
pub use resample::ResampleError;
pub use track::{
    Audio, Clip, ClipId, DeleteError, LoadError, PlaceError, PlayError, ReadError, Track, read,
};

use track::TrackEntry;

/// The tracks, each one instrument.
pub const TRACKS: usize = 8;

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
    /// [`TRACKS`] of them.
    tracks: Box<[TrackEntry]>,
    /// The engine's audio places no clip holds: a load takes one, and
    /// removing a clip gives it back.
    free_places: Vec<AudioPlaceId>,
}

impl App {
    /// `None` past the last track.
    pub fn track(&mut self, index: usize) -> Option<Track<'_>> {
        let entry = self.tracks.get_mut(index)?;
        Some(Track::new(entry, &mut self.control, &mut self.free_places))
    }

    /// The transport: start, pause, stop and the tempo, each heard from
    /// the renderer's next block.
    pub fn clock(&self) -> &engine::ClockHandle {
        self.control.clock()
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
    // No clip is loaded yet, so every place is free.
    let free_places = (0..config.audio.count)
        .map(|index| audio.get(index).expect("an index below the count").id())
        .collect();
    let tracks = (0..TRACKS).map(|_| TrackEntry::new()).collect();
    Created {
        app: App {
            control,
            tracks,
            free_places,
        },
        renderer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_tracks_up_to_the_count() {
        let Created { mut app, .. } = create();
        assert!(app.track(TRACKS - 1).is_some());
        assert!(app.track(TRACKS).is_none());
    }
}
