//! A track: one instrument's clips, and what the engine does for them.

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
    /// Each holds an audio place taken from the app's stock.
    clips: Vec<ClipEntry>,
    /// Set on each clip's place, and on a new clip's at its load.
    level: f32,
    /// The loads this track has taken, ever: the last clip's id.
    loaded: u32,
    /// The clip each step plays and its scheduled play, if it holds a
    /// note.
    steps: [Option<(ClipId, ScheduledId)>; crate::STEPS],
    /// The clips laid on this track's timeline.
    placements: Vec<Placement>,
}

impl TrackEntry {
    pub(crate) fn new() -> Self {
        Self {
            clips: Vec::new(),
            level: 1.0,
            loaded: 0,
            steps: [None; crate::STEPS],
            placements: Vec::new(),
        }
    }
}

/// Names a clip on its track. Never reused on that track, even when the
/// clip's place is, so a deleted clip's id names nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClipId(u32);

/// What the app holds of one clip.
#[derive(Debug)]
pub(crate) struct ClipEntry {
    id: ClipId,
    /// The engine's audio place this clip's audio is loaded into.
    place: AudioPlaceId,
}

impl ClipEntry {
    pub(crate) fn new(id: ClipId, place: AudioPlaceId) -> Self {
        Self { id, place }
    }

    /// What [`Track::clip`] takes to reach this clip.
    pub fn id(&self) -> ClipId {
        self.id
    }
}

/// One clip placed on its track's timeline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placement {
    clip: ClipId,
    at: TickPos,
    /// The play scheduled for it, which removing it cancels.
    scheduled: ScheduledId,
}

/// A borrowed view of one track, not a handle: tracks always exist, so
/// nothing is held or freed.
#[derive(Debug)]
pub struct Track<'a> {
    entry: &'a mut TrackEntry,
    control: &'a mut Control,
    /// The app's stock, which a load takes a place from.
    free_places: &'a mut Vec<AudioPlaceId>,
}

impl<'a> Track<'a> {
    pub(crate) fn new(
        entry: &'a mut TrackEntry,
        control: &'a mut Control,
        free_places: &'a mut Vec<AudioPlaceId>,
    ) -> Self {
        Self {
            entry,
            control,
            free_places,
        }
    }

    /// Makes `audio` a new clip on this track, in a place taken from the
    /// app's stock, from the renderer's next block. Returns at once:
    /// [`read`] did the slow part.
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
        let Some(&free) = self.free_places.last() else {
            return Err(LoadError::NoFreePlace);
        };
        let audio_handle = self.control.audio();
        let mut place = audio_handle
            .get(free.index())
            .expect("an id names a place that exists");
        place.load(audio.samples, audio.layout)?;
        place.set_level(self.entry.level);
        // Taken only once the engine has the audio, so a refused load
        // leaves the stock as it was.
        self.free_places.pop();
        self.entry.loaded = self.entry.loaded.wrapping_add(1);
        let id = ClipId(self.entry.loaded);
        self.entry.clips.push(ClipEntry::new(id, free));
        Ok(())
    }

    /// The ids of this track's clips, in the order they were loaded.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// track.load(app::read(Path::new("snare.wav"))?)?;
    /// // Collected, so the track is free to play them.
    /// let clips: Vec<_> = track.list_clips().collect();
    /// for id in clips {
    ///     track.clip(id).expect("listed just now").play()?;
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn list_clips(&self) -> impl Iterator<Item = ClipId> {
        self.entry.clips.iter().map(ClipEntry::id)
    }

    /// `None` if no clip on this track has `id`, as for a deleted one.
    pub fn clip(&mut self, id: ClipId) -> Option<Clip<'_>> {
        let entry = self.entry.clips.iter().find(|clip| clip.id == id)?;
        Some(Clip::new(entry, self.control))
    }

    /// Takes the clip off this track, emptying its place from the
    /// renderer's next block. An id not on this track, as for a clip
    /// already deleted, deletes nothing. The steps that played it are
    /// cleared, its placements taken off the timeline, and its place goes
    /// back for the next load.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// track.delete_clip(kick)?;
    /// assert!(track.clip(kick).is_none());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn delete_clip(&mut self, id: ClipId) -> Result<(), DeleteError> {
        let Some(index) = self.entry.clips.iter().position(|clip| clip.id == id) else {
            return Ok(());
        };
        let clip = &self.entry.clips[index];
        let audio = self.control.audio();
        let mut place = audio
            .get(clip.place.index())
            .expect("an id names a place that exists");
        place.clear()?;
        for step in &mut self.entry.steps {
            let Some((_, scheduled)) = step.take_if(|(clip, _)| *clip == id) else {
                continue;
            };
            place.cancel(scheduled);
        }
        for placement in self
            .entry
            .placements
            .extract_if(.., |placement| placement.clip == id)
        {
            place.cancel(placement.scheduled);
        }
        self.free_places.push(clip.place);
        self.entry.clips.remove(index);
        Ok(())
    }

    /// How loud this track's clips are, sounding voices too, from the
    /// renderer's next block: 1.0 is the file as loaded and 0.0 is
    /// silence. A value outside that is held to the nearest end.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// track.set_level(0.5);
    /// // Half as loud.
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// track.clip(kick).expect("on the track").play()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_level(&mut self, level: f32) {
        self.entry.level = level;
        let audio = self.control.audio();
        for clip in &self.entry.clips {
            let place = audio
                .get(clip.place.index())
                .expect("an id names a place that exists");
            place.set_level(level);
        }
    }

    /// The clip `step` of this track plays, if it holds a note; `None` too
    /// past the last step.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// track.set_step(0, kick);
    /// assert_eq!(track.step(0), Some(kick));
    /// assert_eq!(track.step(1), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn step(&self, step: usize) -> Option<ClipId> {
        let (clip, _) = self.entry.steps.get(step).copied().flatten()?;
        Some(clip)
    }

    /// Puts a note at full velocity on `step` of this track, playing
    /// `clip` each time the clock passes it in the looped bar; one already
    /// there stays, and a clip not on this track puts nothing. Steps count
    /// from 0 to [`STEPS`](crate::STEPS); one past the last panics.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// // A kick on every beat of the bar.
    /// for step in [0, 2, 4, 6] {
    ///     track.set_step(step, kick);
    /// }
    /// track.clear_step(6);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn set_step(&mut self, step: usize, clip: ClipId) {
        if self.entry.steps[step].is_some() {
            return;
        }
        let Some(clip) = self.entry.clips.iter().find(|entry| entry.id == clip) else {
            return;
        };
        let at = TickPos(step as u32 * crate::STEP_LENGTH.0);
        let mut place = self
            .control
            .audio()
            .get(clip.place.index())
            .expect("an id names a place that exists");
        let id = place
            .schedule(at, NonZeroU8::MAX, Some(crate::BAR))
            .expect("create sizes the pool to hold a note on every step");
        self.entry.steps[step] = Some((clip.id, id));
    }

    /// Takes the note off `step`, if one is there. Past the last step
    /// there is nothing to take.
    pub fn clear_step(&mut self, step: usize) {
        let Some((clip, id)) = self.entry.steps.get_mut(step).and_then(Option::take) else {
            return;
        };
        let clip = self
            .entry
            .clips
            .iter()
            .find(|entry| entry.id == clip)
            .expect("a step's clip is on its track");
        let mut place = self
            .control
            .audio()
            .get(clip.place.index())
            .expect("an id names a place that exists");
        place.cancel(id);
    }

    /// Lays `clip` on this track's timeline at `at`: it plays once, from
    /// its start, when the clock reaches `at`. One placement starts at a
    /// tick, since a track plays one clip at a time.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// // On the downbeat of the second bar.
    /// track.place(kick, engine::TickPos(4 * engine::PPQN as u32))?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn place(&mut self, clip: ClipId, at: TickPos) -> Result<(), PlaceError> {
        if self
            .entry
            .placements
            .iter()
            .any(|placement| placement.at == at)
        {
            return Err(PlaceError::Taken);
        }
        let Some(entry) = self.entry.clips.iter().find(|entry| entry.id == clip) else {
            return Err(PlaceError::NoClip);
        };
        let mut place = self
            .control
            .audio()
            .get(entry.place.index())
            .expect("an id names a place that exists");
        let scheduled = place
            .schedule(at, NonZeroU8::MAX, None)
            .ok_or(PlaceError::Full)?;
        self.entry.placements.push(Placement {
            clip,
            at,
            scheduled,
        });
        Ok(())
    }

    /// Takes the placement starting at `at` off the timeline, if one is
    /// there.
    pub fn remove_placement(&mut self, at: TickPos) {
        let Some(index) = self
            .entry
            .placements
            .iter()
            .position(|placement| placement.at == at)
        else {
            return;
        };
        let placement = self.entry.placements.remove(index);
        let clip = self
            .entry
            .clips
            .iter()
            .find(|entry| entry.id == placement.clip)
            .expect("a placement's clip is on its track");
        let mut place = self
            .control
            .audio()
            .get(clip.place.index())
            .expect("an id names a place that exists");
        place.cancel(placement.scheduled);
    }
}

/// Nothing was placed; the track is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PlaceError {
    #[error("no clip on this track has that id")]
    NoClip,
    #[error("a placement already starts at that tick")]
    Taken,
    #[error("every scheduled play is taken")]
    Full,
}

/// Nothing was loaded; the track is as it was.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("the file's audio ends part-way through a frame")]
    PartFrame,
    #[error("too many loads are waiting for the renderer")]
    QueueFull,
    #[error("every audio place holds a clip")]
    NoFreePlace,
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

/// Nothing was deleted; the track is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DeleteError {
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull,
}

impl From<engine::ClearError> for DeleteError {
    fn from(e: engine::ClearError) -> Self {
        match e {
            engine::ClearError::QueueFull => Self::QueueFull,
        }
    }
}

/// A borrowed view of one clip on a track.
#[derive(Debug)]
pub struct Clip<'a> {
    entry: &'a ClipEntry,
    control: &'a mut Control,
}

impl<'a> Clip<'a> {
    pub(crate) fn new(entry: &'a ClipEntry, control: &'a mut Control) -> Self {
        Self { entry, control }
    }

    /// Starts a voice on this clip's audio from the renderer's next block,
    /// over any already sounding. Nothing holds the voice: it plays to its
    /// end.
    ///
    /// ```no_run
    /// use std::path::Path;
    ///
    /// let app::Created { mut app, .. } = app::create();
    /// let mut track = app.track(0).expect("the first of 8 tracks");
    /// track.load(app::read(Path::new("kick.wav"))?)?;
    /// let kick = track.list_clips().last().expect("the clip just loaded");
    /// let mut clip = track.clip(kick).expect("on the track");
    /// clip.play()?;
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

    /// The clip `track` loaded last.
    fn last_clip(track: &Track) -> ClipId {
        track.list_clips().last().expect("a clip was loaded")
    }

    #[test]
    fn a_loaded_clip_plays_its_file() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5, -0.25]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        let clip = last_clip(&track);
        track.clip(clip).unwrap().play().unwrap();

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
        let clip = last_clip(&track);
        track.clip(clip).unwrap().play().unwrap();

        let mut out = vec![0.0; 6_000 * 2];
        renderer.render(&[], &mut out);
        let (sounding, after) = out.split_at(4_800 * 2);
        assert!((sounding[2_400 * 2] - 0.5).abs() < 0.001);
        assert!(after.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn a_new_track_has_no_clips() {
        let Created { mut app, .. } = create();
        assert_eq!(app.track(0).unwrap().list_clips().count(), 0);
    }

    #[test]
    fn a_load_adds_a_clip_beside_those_there() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[0.5])).unwrap())
            .unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[-0.25])).unwrap())
            .unwrap();
        let clips: Vec<_> = track.list_clips().collect();
        assert_eq!(clips.len(), 2);
        track.clip(clips[0]).unwrap().play().unwrap();

        let mut out = vec![0.0; 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.5, 0.5]);
    }

    #[test]
    fn each_track_holds_its_own_clips() {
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
        assert_eq!(track.list_clips().count(), 1);
        let clip = last_clip(&track);
        track.clip(clip).unwrap().play().unwrap();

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
        let clip = last_clip(&track);
        track.clip(clip).unwrap().play().unwrap();

        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.25, 0.25, -0.125, -0.125]);
    }

    #[test]
    fn a_clip_loaded_after_a_level_is_set_plays_at_it() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.set_level(0.5);
        track.load(read(&path).unwrap()).unwrap();
        let clip = last_clip(&track);
        track.clip(clip).unwrap().play().unwrap();

        let mut out = vec![0.0; 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.25, 0.25]);
    }

    #[test]
    fn a_load_with_every_place_taken_is_refused() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let places = engine::Config::default().audio.count;
        let mut track = app.track(0).unwrap();
        for _ in 0..places {
            track.load(read(&path).unwrap()).unwrap();
            // Taken, so the load queue never fills.
            renderer.render(&[], &mut [0.0; 2]);
        }
        let refused = track.load(read(&path).unwrap()).unwrap_err();
        assert!(matches!(refused, LoadError::NoFreePlace));
        assert_eq!(track.list_clips().count(), places);
    }

    #[test]
    fn a_deleted_clips_place_takes_the_next_load() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let places = engine::Config::default().audio.count;
        let mut track = app.track(0).unwrap();
        for _ in 0..places {
            track.load(read(&path).unwrap()).unwrap();
            renderer.render(&[], &mut [0.0; 2]);
        }
        let first = track.list_clips().next().unwrap();
        track.delete_clip(first).unwrap();
        renderer.render(&[], &mut [0.0; 2]);

        track.load(read(&path).unwrap()).unwrap();
        assert!(track.clip(first).is_none());
        assert_eq!(track.list_clips().count(), places);
    }

    #[test]
    fn deleting_a_clip_not_on_the_track_does_nothing() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created { mut app, .. } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        let clip = last_clip(&track);
        track.delete_clip(clip).unwrap();
        track.delete_clip(clip).unwrap();
        assert_eq!(track.list_clips().count(), 0);
    }

    #[test]
    fn a_delete_the_renderer_has_no_room_for_is_refused() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        // The renderer never runs, so the loads fill the queue.
        let Created { mut app, .. } = create();
        let mut track = app.track(0).unwrap();
        let waiting = engine::Config::default().audio.load_queue_length;
        for _ in 0..waiting {
            track.load(read(&path).unwrap()).unwrap();
        }
        let clip = last_clip(&track);
        let refused = track.delete_clip(clip).unwrap_err();
        assert_eq!(refused, DeleteError::QueueFull);
        assert!(track.clip(clip).is_some());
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
    fn a_set_step_plays_its_clip_on_that_step() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        let clip = last_clip(&track);
        track.set_step(2, clip);
        assert_eq!(track.step(2), Some(clip));

        assert_eq!(played(&mut app, &mut renderer, 24_001), vec![24_000]);
    }

    #[test]
    fn steps_play_the_clip_each_was_set_with() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[0.5])).unwrap())
            .unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[-0.25])).unwrap())
            .unwrap();
        let clips: Vec<_> = track.list_clips().collect();
        track.set_step(0, clips[1]);
        track.set_step(1, clips[0]);

        app.clock().set_tempo(120.0);
        app.clock().start();
        let mut out = vec![0.0; 12_001 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out[0], -0.25);
        assert_eq!(out[12_000 * 2], 0.5);
    }

    #[test]
    fn a_step_set_with_a_clip_not_on_the_track_holds_nothing() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created { mut app, .. } = create();
        let mut other = app.track(1).unwrap();
        other.load(read(&path).unwrap()).unwrap();
        let elsewhere = last_clip(&other);
        let mut track = app.track(0).unwrap();
        track.set_step(0, elsewhere);
        assert_eq!(track.step(0), None);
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
        let clip = last_clip(&track);
        track.set_step(0, clip);
        track.set_step(1, clip);
        track.clear_step(0);
        assert_eq!(track.step(0), None);

        assert_eq!(played(&mut app, &mut renderer, 12_001), vec![12_000]);
    }

    #[test]
    fn a_deleted_clips_steps_are_cleared() {
        let dir = tempdir().unwrap();
        let Created {
            mut app,
            mut renderer,
        } = create();
        let mut track = app.track(0).unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[0.5])).unwrap())
            .unwrap();
        track
            .load(read(&float_wav(&dir, 48_000, 1, &[-0.25])).unwrap())
            .unwrap();
        let clips: Vec<_> = track.list_clips().collect();
        track.set_step(0, clips[0]);
        track.set_step(1, clips[1]);
        track.delete_clip(clips[0]).unwrap();
        assert_eq!(track.step(0), None);
        assert_eq!(track.step(1), Some(clips[1]));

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
        let clip = last_clip(&track);
        track.set_step(0, clip);
        track.set_step(0, clip);

        let mut out = vec![0.0; 2];
        app.clock().start();
        renderer.render(&[], &mut out);
        // Full velocity, so a second note would double it.
        assert_eq!(out, vec![0.5, 0.5]);
    }

    #[test]
    fn each_tracks_steps_play_its_own_clips() {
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
        let clip = last_clip(&track);
        track.set_step(0, clip);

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
    fn reading_a_step_past_the_last_finds_nothing() {
        let Created { mut app, .. } = create();
        assert_eq!(app.track(0).unwrap().step(crate::STEPS), None);
    }

    #[test]
    #[should_panic]
    fn setting_a_step_past_the_last_panics() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5]);
        let Created { mut app, .. } = create();
        let mut track = app.track(0).unwrap();
        track.load(read(&path).unwrap()).unwrap();
        let clip = last_clip(&track);
        track.set_step(crate::STEPS, clip);
    }
}
