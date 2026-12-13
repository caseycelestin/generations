//! A real-time audio engine for music: it plays, mixes, records and
//! sequences audio, with the code that controls it. There is no `Engine`
//! type: [`create`] returns one part for each thread that owns it.
//!
//! # Architecture
//!
//! ```text
//! control          Control, the door to one renderer
//! format           the one fixed format: 48 kHz f32, mono or stereo, in
//!                  RAM and on the render path alike
//! time             musical time in whole ticks, at `PPQN` to a quarter
//!                  note; only the clock measures in fractions of one
//! audio, inputs,   one file per feature: its shared state, its views,
//! recording        and its real-time part; voices belong to audio places
//! renderer, math   the audio thread
//! (the caller)     owns the audio device and hands it the renderer to
//!                  drive, and the samples it loads. The crate has no
//!                  audio dependency; examples/device/ is one caller's
//!                  code, over cpal
//! ```
//!
//! # Threads
//!
//! Code runs on control threads, where it may lock and allocate, unless it
//! is in the renderer, in a `mod realtime`, or a type whose doc says it is
//! the audio thread's. Those run on the audio thread, which has a
//! deadline: they never allocate, free, lock, block or make system calls.
//! A helper they call says so where it is defined.
//!
//! The two sides cross in four ways, each with one job:
//!
//! - A start ring carries what only a ring can, such as loaded samples,
//!   when a place's use begins. It is sized to the places, so a push never
//!   fails.
//! - Atomics in a state carry everything else, both ways: flags where the
//!   latest value wins, numbers that only grow, counters, and a request
//!   the audio thread takes back with a swap.
//! - A stream ring, made at `create`, carries audio that keeps flowing.
//! - `render`'s arguments carry what the device hands over each period.
//!
//! Places are made at `create` and both sides keep a clone of each, so
//! nothing the renderer holds is freed there; a place is reused only once
//! the clones made at `create` are all that is left. Nothing comes home.
//!
//! # Where to start
//!
//! [`create`] for what a caller does;
//! `examples/` for the engine on a device;
//! `README.md` for what shapes it.

mod audio;
mod clock;
mod control;
mod format;
mod inputs;
mod math;
mod pattern;
mod recording;
mod renderer;
mod sequencer;
mod time;

pub use audio::events::VoiceError;
pub use audio::{
    AudioConfig, AudioHandle, AudioPlaceHandle, AudioPlaceId, ClearError, LoadError,
    LoopLengthError, PointError, ScheduledPlayHandle, VoiceId,
};
pub use clock::{ClockHandle, MAX_BPM, MIN_BPM};
pub use control::Control;
pub use format::{
    ChannelLayout, ChannelLayoutError, FrameCount, FramePos, OUTPUT_CHANNELS, SAMPLE_RATE,
};
pub use inputs::{Input, InputChannels, Inputs, InputsConfig, MAX_INPUTS};
pub use pattern::{Cell, NoteError, Pattern, PatternId, Patterns, PatternsConfig, Track};
pub use recording::{Chunk, Recorder, Recorders, RecordersConfig, Recordings, Tap};
pub use renderer::Renderer;
pub use sequencer::Sequencer;
pub use time::{PPQN, TickCount, TickPos};

use renderer::RendererParts;

/// Everything [`create`] sizes, fixed for the run, grouped by feature.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub inputs: InputsConfig,
    pub audio: AudioConfig,
    pub recorders: RecordersConfig,
    pub patterns: PatternsConfig,
}

/// Small sizes for tests and examples: no recorders, and a little loaded
/// audio. A real program sets what it needs.
impl Default for Config {
    fn default() -> Self {
        Self {
            inputs: InputsConfig::default(),
            audio: AudioConfig::default(),
            recorders: RecordersConfig::default(),
            patterns: PatternsConfig::default(),
        }
    }
}

/// What [`create`] makes, each part for the thread that owns it.
#[derive(Debug)]
pub struct Created {
    /// Stays on the control side.
    pub control: Control,
    /// Goes to the audio thread.
    pub renderer: Renderer,
    /// Goes wherever recordings are taken: a thread of its own, or the
    /// control side's.
    pub recordings: Recordings,
}

/// Sizes everything from `config`, fixed for the run.
///
/// # Panics
///
/// If `config.inputs.count` is above [`MAX_INPUTS`], `config.audio.voices_per_audio`
/// is zero, or `config.patterns` has a step length or a step count not
/// above zero, or more notes than 65,535.
pub fn create(config: Config) -> Created {
    let Config {
        inputs,
        audio,
        recorders,
        patterns,
    } = config;
    let (recorders_control, recorders_realtime, recordings) = recording::create(recorders);
    let (inputs_control, inputs_realtime) = inputs::create(inputs);
    let (audio_control, audio_realtime) = audio::create(audio);
    let (clock_control, clock_realtime) = clock::create();
    let (patterns_control, patterns_realtime) = pattern::create(patterns);
    let (sequencer_control, sequencer_realtime) = sequencer::create(patterns_realtime);
    Created {
        control: Control::new(
            inputs_control,
            audio_control,
            recorders_control,
            clock_control,
            patterns_control,
            sequencer_control,
        ),
        renderer: Renderer::new(RendererParts {
            inputs: inputs_realtime,
            audio: audio_realtime,
            recorders: recorders_realtime,
            clock: clock_realtime,
            sequencer: sequencer_realtime,
        }),
        recordings,
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU8;

    use super::*;
    use crate::format::ChannelLayout;

    fn mono(channel: u32) -> InputChannels {
        InputChannels {
            left: channel,
            right: channel,
        }
    }

    fn stereo(left: u32, right: u32) -> InputChannels {
        InputChannels { left, right }
    }

    /// Loads mono `samples` into `place`, for a voice or a track to name.
    fn load(control: &mut Control, place: usize, samples: Vec<f32>) -> AudioPlaceId {
        let mut place = control.audio().get(place).unwrap();
        place.load(samples, ChannelLayout::Mono).unwrap();
        place.id()
    }

    fn play(control: &mut Control, place: AudioPlaceId) -> VoiceId {
        let mut place = control.audio().get(place.index()).unwrap();
        place.play().unwrap()
    }

    fn stop(control: &mut Control, place: AudioPlaceId, voice: VoiceId) {
        let mut place = control.audio().get(place.index()).unwrap();
        place.stop(voice).unwrap();
    }

    /// Every audio place with `count` voices of its own.
    fn voices_each(count: usize) -> Config {
        Config {
            audio: AudioConfig {
                voices_per_audio: count,
                ..AudioConfig::default()
            },
            ..Config::default()
        }
    }

    #[test]
    fn a_loaded_audio_plays_to_its_end() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 2]);
        play(&mut control, place);
        let mut out = vec![0.0; 3 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.5, 0.5, 0.5, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn a_stopped_voice_falls_silent() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 64]);
        let voice = play(&mut control, place);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        stop(&mut control, place, voice);
        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_stop_sent_with_its_play_means_it_never_sounds() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 64]);
        let voice = play(&mut control, place);
        stop(&mut control, place, voice);

        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_stale_id_stops_nothing() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(voices_each(1));
        let place = load(&mut control, 0, vec![0.5; 64]);
        let first = play(&mut control, place);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        // The only voice is cut for the second, so the first's id is stale.
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        stop(&mut control, place, first);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.5; 4 * 2], "the second plays on");
    }

    #[test]
    fn a_play_takes_a_free_voice_before_cutting_one() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(voices_each(2));
        let place = load(&mut control, 0, vec![0.25; 64]);
        let first = play(&mut control, place);
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        stop(&mut control, place, first);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        play(&mut control, place);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.5; 4 * 2], "the second and third together");
    }

    #[test]
    fn a_play_with_every_voice_busy_cuts_the_oldest() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(voices_each(1));
        let place = load(&mut control, 0, vec![0.1, 0.2, 0.3, 0.4]);
        play(&mut control, place);
        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);

        play(&mut control, place);
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn a_cleared_place_falls_silent() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 64]);
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        control.audio().get(0).unwrap().clear().unwrap();
        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_replaced_place_ends_its_voices() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 64]);
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 8 * 2]);

        // Shorter than the playhead, which would panic were it kept.
        load(&mut control, 0, vec![0.25; 4]);
        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_play_sent_with_a_load_plays_the_new_audio() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 64]);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        load(&mut control, 0, vec![0.25; 64]);
        play(&mut control, place);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.25; 4 * 2]);
    }

    #[test]
    fn a_voice_plays_from_its_places_start_to_its_end() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.1, 0.2, 0.3, 0.4]);
        let audio = control.audio().get(0).unwrap();
        audio.set_end(FramePos(3)).unwrap();
        audio.set_start(FramePos(1)).unwrap();

        play(&mut control, place);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.2, 0.2, 0.3, 0.3, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_start_at_the_end_plays_nothing() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.5; 4]);
        control
            .audio()
            .get(0)
            .unwrap()
            .set_start(FramePos(4))
            .unwrap();

        play(&mut control, place);
        let mut out = vec![0.5; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_moved_end_is_heard_on_a_sounding_voice() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let place = load(&mut control, 0, vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 2 * 2]);

        control
            .audio()
            .get(0)
            .unwrap()
            .set_end(FramePos(3))
            .unwrap();
        let mut out = vec![0.0; 3 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.3, 0.3, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_moved_start_waits_for_the_next_play() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(voices_each(1));
        let place = load(&mut control, 0, vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
        play(&mut control, place);
        renderer.render(&[], &mut [0.0; 2]);

        control
            .audio()
            .get(0)
            .unwrap()
            .set_start(FramePos(4))
            .unwrap();
        let mut sounding = vec![0.0; 2];
        renderer.render(&[], &mut sounding);
        // The only voice is cut for the next play, which starts at the new
        // start.
        play(&mut control, place);
        let mut next = vec![0.0; 2];
        renderer.render(&[], &mut next);

        assert_eq!(sounding, vec![0.2, 0.2]);
        assert_eq!(next, vec![0.5, 0.5]);
    }

    #[test]
    fn a_load_sets_the_points_back_to_the_whole_audio() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        load(&mut control, 0, vec![0.5; 4]);
        let audio = control.audio().get(0).unwrap();
        audio.set_end(FramePos(2)).unwrap();
        audio.set_start(FramePos(1)).unwrap();

        let place = load(&mut control, 0, vec![0.25; 4]);
        play(&mut control, place);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.25; 4 * 2]);
    }

    #[test]
    fn a_start_past_the_end_is_refused_from_either_side() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config::default());
        load(&mut control, 0, vec![0.5; 4]);
        let audio = control.audio().get(0).unwrap();
        audio.set_end(FramePos(3)).unwrap();
        audio.set_start(FramePos(2)).unwrap();

        assert_eq!(audio.set_start(FramePos(4)), Err(PointError::StartPastEnd));
        assert_eq!(audio.set_end(FramePos(1)), Err(PointError::StartPastEnd));
    }

    #[test]
    fn an_end_past_the_audio_is_refused() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config::default());
        load(&mut control, 0, vec![0.5; 4]);
        let audio = control.audio().get(0).unwrap();

        assert_eq!(audio.set_end(FramePos(5)), Err(PointError::PastAudio));
        assert_eq!(audio.set_end(FramePos(4)), Ok(()));
    }

    #[test]
    fn an_empty_place_takes_no_points() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config::default());
        let audio = control.audio().get(0).unwrap();
        assert_eq!(audio.set_end(FramePos(1)), Err(PointError::PastAudio));
        assert_eq!(audio.set_start(FramePos(1)), Err(PointError::StartPastEnd));

        // The same once it is emptied.
        load(&mut control, 0, vec![0.5; 4]);
        let mut audio = control.audio().get(0).unwrap();
        audio.clear().unwrap();
        assert_eq!(audio.set_end(FramePos(1)), Err(PointError::PastAudio));
        assert_eq!(audio.set_start(FramePos(1)), Err(PointError::StartPastEnd));
    }

    #[test]
    fn a_pattern_loops_each_note_on_its_frame() {
        // At the clock's 120 BPM a tick is 25 frames, so a step is 100.
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            patterns: PatternsConfig {
                step_length: TickCount(4),
                ..PatternsConfig::default()
            },
            ..Config::default()
        });
        let click = load(&mut control, 0, vec![0.5]);
        let mut pattern = control.patterns().get(0).unwrap();
        let place = pattern.id();
        let mut track = pattern.track(0).unwrap();
        track.set_audio(click);
        for step in [0, 1, 15] {
            track.cell(step, 0).unwrap().set(NonZeroU8::MAX).unwrap();
        }
        control.sequencer().queue(place);
        control.clock().start();

        let mut out = vec![0.0; 1700 * 2];
        renderer.render(&[], &mut out);

        // The second pass starts at frame 1600, step 0 again.
        let heard: Vec<usize> = out
            .chunks(2)
            .enumerate()
            .filter(|(_, frame)| frame[0] != 0.0)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(heard, [0, 100, 1500, 1600]);
    }

    #[test]
    fn a_change_waits_for_the_end_of_the_pass() {
        // At the clock's 120 BPM a tick is 25 frames, so a step is 100 and
        // a pass 1600.
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            patterns: PatternsConfig {
                step_length: TickCount(4),
                ..PatternsConfig::default()
            },
            ..Config::default()
        });
        let click = load(&mut control, 0, vec![0.5]);
        // A clicks on step 0, B on step 8, so each is told apart by when.
        let [a, b] = [(0, 0), (1, 8)].map(|(index, step)| {
            let mut pattern = control.patterns().get(index).unwrap();
            let place = pattern.id();
            let mut track = pattern.track(0).unwrap();
            track.set_audio(click);
            track.cell(step, 0).unwrap().set(NonZeroU8::MAX).unwrap();
            place
        });
        let mut heard = Vec::new();
        let mut rendered = 0;
        let mut render = |frames: usize| {
            let mut out = vec![0.0; frames * 2];
            renderer.render(&[], &mut out);
            let clicks = out
                .chunks(2)
                .enumerate()
                .filter(|(_, frame)| frame[0] != 0.0);
            heard.extend(clicks.map(|(index, _)| rendered + index));
            rendered += frames;
        };

        control.sequencer().queue(a);
        control.clock().start();
        render(800);
        // Had B started at once, its step 8 would be heard at 800.
        control.sequencer().queue(b);
        render(1200);
        // B's step 8 at 2400 is still heard; its next, at 4000, is not.
        control.sequencer().stop_at_end();
        render(2100);

        assert_eq!(heard, [0, 2400]);
    }

    /// Queues pattern 0 with a note on its first step that plays `place`,
    /// and starts the clock.
    fn sequence(control: &mut Control, place: AudioPlaceId) {
        let mut pattern = control.patterns().get(0).unwrap();
        let id = pattern.id();
        let mut track = pattern.track(0).unwrap();
        track.set_audio(place);
        track.cell(0, 0).unwrap().set(NonZeroU8::MAX).unwrap();
        control.sequencer().queue(id);
        control.clock().start();
    }

    #[test]
    fn a_pause_ends_the_patterns_notes_but_not_a_played_voice() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let note = load(&mut control, 0, vec![0.5; 64]);
        let pad = load(&mut control, 1, vec![0.25; 64]);
        sequence(&mut control, note);
        play(&mut control, pad);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.75; 4 * 2]);

        control.clock().pause();
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.25; 4 * 2]);
    }

    #[test]
    fn a_stop_ends_the_patterns_notes() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config::default());
        let note = load(&mut control, 0, vec![0.5; 64]);
        sequence(&mut control, note);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.5; 4 * 2]);

        control.clock().stop();
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 4 * 2]);
    }

    #[test]
    fn a_cut_note_does_not_sound_again_on_the_next_start() {
        // At the clock's 120 BPM a tick is 25 frames, so a step is 100.
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            patterns: PatternsConfig {
                step_length: TickCount(4),
                ..PatternsConfig::default()
            },
            ..Config::default()
        });
        let note = load(&mut control, 0, vec![0.5; 1000]);
        sequence(&mut control, note);
        let mut out = vec![0.0; 50 * 2];
        renderer.render(&[], &mut out);

        control.clock().pause();
        renderer.render(&[], &mut out);
        // The rest of step 0, before step 1, which holds no note.
        control.clock().start();
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.0; 50 * 2]);
    }

    #[test]
    fn there_is_no_place_past_the_last() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config {
            audio: AudioConfig {
                count: 1,
                ..AudioConfig::default()
            },
            ..Config::default()
        });
        assert!(control.audio().get(0).is_some());
        assert!(control.audio().get(1).is_none());
    }

    #[test]
    fn an_id_turns_back_into_its_place() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config::default());
        let id = control.audio().get(3).unwrap().id();
        assert_eq!(id.index(), 3);
        assert_eq!(control.audio().get(id.index()).unwrap().id(), id);
    }

    #[test]
    fn load_refuses_part_of_a_frame_and_hands_the_samples_back() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config::default());
        let error = control
            .audio()
            .get(0)
            .unwrap()
            .load(vec![0.5; 3], ChannelLayout::Stereo)
            .unwrap_err();
        assert!(matches!(error, LoadError::PartFrame(_)));
        assert_eq!(error.into_samples(), vec![0.5; 3]);
    }

    fn queue_of(queue_length: usize) -> Config {
        Config {
            audio: AudioConfig {
                load_queue_length: queue_length,
                ..AudioConfig::default()
            },
            ..Config::default()
        }
    }

    #[test]
    fn a_full_queue_refuses_a_load_and_hands_the_samples_back() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(queue_of(1));
        load(&mut control, 0, vec![0.5; 2]);
        let error = control
            .audio()
            .get(1)
            .unwrap()
            .load(vec![0.25; 2], ChannelLayout::Mono)
            .unwrap_err();
        assert!(matches!(error, LoadError::QueueFull(_)));
        assert_eq!(error.into_samples(), vec![0.25; 2]);
    }

    #[test]
    fn a_full_queue_refuses_a_clear() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(queue_of(1));
        load(&mut control, 0, vec![0.5; 2]);
        let error = control.audio().get(0).unwrap().clear().unwrap_err();
        assert_eq!(error, ClearError::QueueFull);
    }

    #[test]
    fn once_the_renderer_answers_the_queue_has_room_again() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(queue_of(1));
        load(&mut control, 0, vec![0.5; 2]);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        let mut place = control.audio().get(0).unwrap();
        assert!(place.load(vec![0.25; 2], ChannelLayout::Mono).is_ok());
    }

    #[test]
    fn clearing_an_empty_place_is_still_answered() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(queue_of(1));
        control.audio().get(0).unwrap().clear().unwrap();
        renderer.render(&[], &mut [0.0; 4 * 2]);
        assert!(control.audio().get(0).unwrap().clear().is_ok());
    }

    #[test]
    fn answers_from_several_blocks_are_all_taken_back() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(queue_of(2));
        load(&mut control, 0, vec![0.5; 2]);
        load(&mut control, 1, vec![0.5; 2]);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        // Both answers come back before either load is refused.
        load(&mut control, 0, vec![0.25; 2]);
        load(&mut control, 1, vec![0.25; 2]);
    }

    #[test]
    fn there_is_no_input_past_the_last() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            ..Config::default()
        });
        assert!(control.inputs().get(0).is_some());
        assert!(control.inputs().get(1).is_none());
    }

    #[test]
    fn an_input_with_no_capture_is_silent() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            ..Config::default()
        });
        let input = control.inputs().get(0).unwrap();
        input.set_channels(mono(0));
        input.set_monitoring(true);
        let mut out = [1.0; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, [0.0; 4 * 2]);
    }

    #[test]
    fn a_channel_past_the_device_is_silent() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            ..Config::default()
        });
        let input = control.inputs().get(0).unwrap();
        input.set_monitoring(true);
        // One frame of a two-channel device.
        let capture = [0.25, 0.5];
        let mut out = [0.0; 2];
        for channels in [stereo(0, 2), mono(u32::MAX)] {
            input.set_channels(channels);
            renderer.render(&capture, &mut out);
            assert_eq!(out, [0.0; 2]);
        }
        input.set_channels(mono(1));
        renderer.render(&capture, &mut out);
        assert_eq!(out, [0.5; 2]);
    }

    #[test]
    fn inputs_switch_from_two_stereo_to_four_mono_on_one_device() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 4 },
            ..Config::default()
        });
        // Powers of two, so every sum is exact.
        let capture = [1.0 / 16.0, 1.0 / 8.0, 1.0 / 4.0, 1.0 / 2.0];
        let inputs = control.inputs();
        for index in 0..4 {
            inputs.get(index).unwrap().set_monitoring(true);
        }
        inputs.get(0).unwrap().set_channels(stereo(0, 1));
        inputs.get(1).unwrap().set_channels(stereo(2, 3));
        let mut out = [0.0; 2];
        renderer.render(&capture, &mut out);
        assert_eq!(out, [5.0 / 16.0, 10.0 / 16.0]);

        for channel in 0..4 {
            inputs
                .get(channel)
                .unwrap()
                .set_channels(mono(channel as u32));
        }
        renderer.render(&capture, &mut out);
        assert_eq!(out, [15.0 / 16.0; 2]);
    }

    #[test]
    fn a_cleared_input_is_silent() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            ..Config::default()
        });
        let input = control.inputs().get(0).unwrap();
        input.set_channels(mono(0));
        input.set_monitoring(true);
        let mut out = [0.0; 4 * 2];
        renderer.render(&[0.5; 4], &mut out);
        assert_eq!(out, [0.5; 4 * 2]);

        input.clear_channels();
        renderer.render(&[0.5; 4], &mut out);
        assert_eq!(out, [0.0; 4 * 2]);
    }

    #[test]
    fn an_input_is_heard_only_once_monitored() {
        let Created {
            mut control,
            mut renderer,
            ..
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            ..Config::default()
        });
        let input = control.inputs().get(0).unwrap();
        input.set_channels(mono(0));
        let mut out = [0.0; 4 * 2];
        renderer.render(&[0.5; 4], &mut out);
        assert_eq!(out, [0.0; 4 * 2]);

        input.set_monitoring(true);
        renderer.render(&[0.5; 4], &mut out);

        assert_eq!(out, [0.5; 4 * 2]);
    }

    #[test]
    fn there_is_no_recorder_past_the_last() {
        let Created {
            mut control,
            renderer: _renderer,
            ..
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                ..RecordersConfig::default()
            },
            ..Config::default()
        });
        assert!(control.recorders().get(0).is_some());
        assert!(control.recorders().get(1).is_none());
    }

    #[test]
    fn nothing_is_recorded_until_asked() {
        let Created {
            mut renderer,
            mut recordings,
            ..
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        renderer.render(&[], &mut [0.0; 4 * 2]);
        assert_eq!(recordings.drain().count(), 0);
    }

    #[test]
    fn each_recorder_takes_only_its_tap() {
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            recorders: RecordersConfig {
                count: 2,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        // Not monitored, so the input is recorded but the main out is silent.
        let input = control.inputs().get(0).unwrap();
        input.set_channels(mono(0));
        let place = input.id();
        let recorders = control.recorders();
        recorders.get(0).unwrap().record(Tap::Input(place));
        recorders.get(1).unwrap().record(Tap::MainOut);
        renderer.render(&[0.5; 4], &mut [0.0; 4 * 2]);

        let chunks: Vec<Chunk> = recordings.drain().collect();
        assert_eq!(chunks.len(), 2);
        let input = chunks.iter().find(|chunk| chunk.recorder == 0).unwrap();
        let main_out = chunks.iter().find(|chunk| chunk.recorder == 1).unwrap();
        assert_eq!(input.audio(), [[0.5; 2]; 4]);
        assert_eq!(main_out.audio(), [[0.0; 2]; 4]);
    }

    #[test]
    fn a_stopped_recorder_records_nothing_more() {
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        let recorder = control.recorders().get(0).unwrap();
        recorder.record(Tap::MainOut);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        recorder.stop();
        renderer.render(&[], &mut [0.0; 4 * 2]);

        let frames: usize = recordings.drain().map(|chunk| chunk.audio().len()).sum();
        assert_eq!(frames, 4);
    }

    #[test]
    fn a_take_at_a_tick_starts_on_the_frame_it_falls_on() {
        // At the clock's 120 BPM a tick is 25 frames, so tick 2 is frame 50,
        // inside the first block.
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            inputs: InputsConfig { count: 1 },
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(256),
            },
            ..Config::default()
        });
        let input = control.inputs().get(0).unwrap();
        input.set_channels(mono(0));
        let place = input.id();
        let recorder = control.recorders().get(0).unwrap();
        recorder.record_at(Tap::Input(place), TickPos(2));
        control.clock().start();
        // Each captured frame holds its own index.
        let capture: Vec<f32> = (0..100).map(|frame| frame as f32).collect();
        renderer.render(&capture, &mut [0.0; 100 * 2]);

        let recorded: Vec<f32> = recordings
            .drain()
            .flat_map(|chunk| {
                chunk
                    .audio()
                    .iter()
                    .map(|frame| frame[0])
                    .collect::<Vec<_>>()
            })
            .collect();
        let expected: Vec<f32> = (50..100).map(|frame| frame as f32).collect();
        assert_eq!(recorded, expected);
    }

    #[test]
    fn a_take_at_a_tick_already_passed_starts_at_once() {
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        control.clock().start();
        renderer.render(&[], &mut [0.0; 100 * 2]);
        control
            .recorders()
            .get(0)
            .unwrap()
            .record_at(Tap::MainOut, TickPos(1));
        renderer.render(&[], &mut [0.0; 4 * 2]);

        let frames: usize = recordings.drain().map(|chunk| chunk.audio().len()).sum();
        assert_eq!(frames, 4);
    }

    #[test]
    fn a_take_at_a_tick_waits_for_the_clock() {
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        control
            .recorders()
            .get(0)
            .unwrap()
            .record_at(Tap::MainOut, TickPos(0));
        renderer.render(&[], &mut [0.0; 4 * 2]);
        assert_eq!(recordings.drain().count(), 0);

        control.clock().start();
        renderer.render(&[], &mut [0.0; 4 * 2]);

        let frames: usize = recordings.drain().map(|chunk| chunk.audio().len()).sum();
        assert_eq!(frames, 4);
    }

    #[test]
    fn record_after_record_at_starts_at_once() {
        // The clock is not running, so the take at a tick would still wait.
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        let recorder = control.recorders().get(0).unwrap();
        recorder.record_at(Tap::MainOut, TickPos(1000));
        recorder.record(Tap::MainOut);
        renderer.render(&[], &mut [0.0; 4 * 2]);

        let frames: usize = recordings.drain().map(|chunk| chunk.audio().len()).sum();
        assert_eq!(frames, 4);
    }

    #[test]
    fn frames_a_full_ring_drops_are_counted_on_the_next_chunk_in() {
        // Room for one chunk.
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        control.recorders().get(0).unwrap().record(Tap::MainOut);
        for _ in 0..3 {
            renderer.render(&[], &mut [0.0; 4 * 2]);
        }
        let first: Vec<Chunk> = recordings.drain().collect();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].lost, FrameCount(0));

        renderer.render(&[], &mut [0.0; 4 * 2]);
        let next: Vec<Chunk> = recordings.drain().collect();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].lost, FrameCount(8));
        assert_eq!(next[0].audio().len(), 4);
    }

    #[test]
    fn frames_lost_at_a_takes_end_come_on_a_chunk_of_no_audio() {
        // Room for one chunk.
        let Created {
            mut control,
            mut renderer,
            mut recordings,
        } = create(Config {
            recorders: RecordersConfig {
                count: 1,
                queue_length: FrameCount(64),
            },
            ..Config::default()
        });
        let recorder = control.recorders().get(0).unwrap();
        recorder.record(Tap::MainOut);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        recorder.stop();
        renderer.render(&[], &mut [0.0; 4 * 2]);
        assert_eq!(recordings.drain().count(), 1);

        renderer.render(&[], &mut [0.0; 4 * 2]);
        let end: Vec<Chunk> = recordings.drain().collect();
        assert_eq!(end.len(), 1);
        assert_eq!(end[0].lost, FrameCount(4));
        assert!(end[0].audio().is_empty());
    }
}
