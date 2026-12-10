//! What generations is, with no window: every front end is built on it.
//!
//! The app opens no audio device. [`create`] hands back the renderer for
//! the caller to drive, from a device or from a test.

mod decode;
mod resample;
#[cfg(test)]
mod testing;
mod track;

use engine::{Control, Renderer};

pub use decode::DecodeError;
pub use resample::ResampleError;
pub use track::{Audio, LoadError, PlayError, ReadError, Track, read};

use track::TrackEntry;

/// The steps in the pattern: 128 bars of 8th notes, 4:16 at 120 BPM.
pub const STEPS: usize = 1024;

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
    tracks: Box<[TrackEntry]>,
}

impl App {
    /// `None` past the last track.
    pub fn track(&mut self, index: usize) -> Option<Track<'_>> {
        let entry = self.tracks.get(index)?;
        Some(Track::new(entry, &mut self.control))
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
    let mut config = engine::Config::default();
    // One pattern of `STEPS` 8th notes: a track for each of the app's
    // tracks, one note to a step.
    let steps = STEPS;
    let tracks = config.audio.count;
    config.patterns = engine::PatternsConfig {
        step_length: engine::TickCount(engine::PPQN as u32 / 2),
        count: 1,
        tracks,
        steps,
        notes_per_step: 1,
        // Every step of every track holding its note.
        notes: tracks * steps,
    };
    // The default sizes have no recorders, so there are no recordings to
    // keep.
    let engine::Created {
        mut control,
        renderer,
        ..
    } = engine::create(config);
    let audio = control.audio();
    let places: Vec<_> = (0..config.audio.count)
        .map(|index| audio.get(index).expect("one place for each track").id())
        .collect();
    // Each pattern track plays the app's track at the same index.
    let mut pattern = control.patterns().get(0).expect("the one pattern");
    for (index, &place) in places.iter().enumerate() {
        let track = pattern
            .track(index)
            .expect("a pattern track for each track");
        track.set_audio(place);
    }
    // Queued once and never changed: the clock's transport alone starts and
    // stops it, from tick 0 after a stop.
    let pattern = pattern.id();
    control.sequencer().queue(pattern);
    let tracks = places.into_iter().map(TrackEntry::new).collect();
    Created {
        app: App { control, tracks },
        renderer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_track_for_each_of_the_engines_places() {
        let Created { mut app, .. } = create();
        let places = engine::Config::default().audio.count;
        assert!(app.track(places - 1).is_some());
        assert!(app.track(places).is_none());
    }
}
