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

/// The steps of a track: one bar of 8th notes, looped.
pub const STEPS: usize = 8;

/// An 8th note.
const STEP_LENGTH: engine::TickCount = engine::TickCount(engine::PPQN as u32 / 2);

/// The bar the steps loop over.
const BAR: engine::TickCount = engine::TickCount(STEP_LENGTH.0 * STEPS as u32);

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

    /// The step the clock is on, counted from 0 and back to 0 past the
    /// last, as the bar loops; 0 from a stop, and held while paused.
    ///
    /// ```
    /// let app::Created { app, mut renderer } = app::create();
    /// app.clock().start();
    /// renderer.render(&[], &mut [0.0; 512 * 2]);
    /// assert_eq!(app.playing_step(), 0);
    /// ```
    pub fn playing_step(&self) -> usize {
        let steps_from_zero = self.clock().position() / STEP_LENGTH;
        steps_from_zero as usize % STEPS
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
    // Room for every step of every track to hold its note.
    config.audio.scheduled_count = config.audio.count * STEPS;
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

    /// A one-frame file on track 0 with a note on steps 0 and 1, at 120
    /// BPM: an 8th note is 12,000 frames.
    fn two_steps() -> (App, engine::Renderer, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::testing::float_wav(&dir, 48_000, 1, &[0.5]);
        let Created { mut app, renderer } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        let clip = track.list_clips().last().unwrap();
        track.set_step(0, clip);
        track.set_step(1, clip);
        app.clock().set_tempo(120.0);
        (app, renderer, dir)
    }

    /// The frames of `out` that sound.
    fn sounding(out: &[f32]) -> Vec<usize> {
        let frames = out.chunks(2).enumerate();
        frames
            .filter(|(_, frame)| frame[0] != 0.0)
            .map(|(index, _)| index)
            .collect()
    }

    #[test]
    fn a_started_clock_plays_each_step_on_its_8th_note() {
        let (app, mut renderer, _dir) = two_steps();
        app.clock().start();

        let mut out = vec![0.0; 12_001 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(sounding(&out), vec![0, 12_000]);
    }

    #[test]
    fn a_clock_that_is_not_started_plays_no_steps() {
        let (_app, mut renderer, _dir) = two_steps();

        let mut out = vec![0.0; 12_001 * 2];
        renderer.render(&[], &mut out);
        assert!(sounding(&out).is_empty());
    }

    #[test]
    fn a_stopped_clock_starts_again_from_step_0() {
        let (app, mut renderer, _dir) = two_steps();
        let clock = app.clock();
        clock.start();
        renderer.render(&[], &mut vec![0.0; 6_000 * 2]);
        clock.stop();
        renderer.render(&[], &mut [0.0; 2]);
        clock.start();

        let mut out = vec![0.0; 12_001 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(sounding(&out), vec![0, 12_000]);
    }

    #[test]
    fn the_playing_step_goes_back_to_0_past_the_last() {
        let Created { app, mut renderer } = create();
        let clock = app.clock();
        clock.set_tempo(120.0);
        clock.start();
        // At 120 BPM an 8th note is 12,000 frames, so the second block
        // starts on the last step and the third on the bar after.
        renderer.render(&[], &mut vec![0.0; 7 * 12_000 * 2]);
        renderer.render(&[], &mut vec![0.0; 12_000 * 2]);
        assert_eq!(app.playing_step(), STEPS - 1);
        renderer.render(&[], &mut [0.0; 2]);
        assert_eq!(app.playing_step(), 0);
    }
}
