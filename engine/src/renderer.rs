//! The audio thread: turns what the control side sends into periods of
//! output. An offline bounce runs the same code with no deadline.

use crate::audio::Audio;
use crate::clock::Clock;
use crate::format::{FrameCount, OUTPUT_CHANNELS, StereoSample};
use crate::inputs::InputId;
use crate::inputs::realtime::Inputs;
use crate::math::{add, hard_clip};
use crate::recording::Tap;
use crate::recording::realtime::Recorders;

/// A period of any length is mixed in blocks this long, so scratch never
/// grows.
pub(crate) const BLOCK_LENGTH: FrameCount = FrameCount(64);

/// A stream drops the callback that owns it, so to survive a stream
/// restart the callback must hand the renderer back when dropped.
#[derive(Debug)]
pub struct Renderer {
    inputs: Inputs,
    audio: Audio,
    recorders: Recorders,
    clock: Clock,
    /// One sound's frames for the block, before they join the mix.
    scratch: Box<[StereoSample]>,
}

impl Renderer {
    /// Allocates everything the renderer holds for its life, here, on the
    /// control side.
    pub(crate) fn new(parts: RendererParts) -> Self {
        let RendererParts {
            inputs,
            audio,
            recorders,
            clock,
        } = parts;
        Self {
            inputs,
            audio,
            recorders,
            clock,
            scratch: vec![[0.0; OUTPUT_CHANNELS]; BLOCK_LENGTH.0].into_boxed_slice(),
        }
    }

    /// One period, interleaved stereo, replacing what `out` held: every
    /// playing voice and monitored input, summed and clipped. `capture` is
    /// the input device's frames for the same period, interleaved.
    pub fn render(&mut self, capture: &[f32], out: &mut [f32]) {
        debug_assert_eq!(out.len() % OUTPUT_CHANNELS, 0, "output is not whole frames");
        let frames = out.len() / OUTPUT_CHANNELS;
        // The capture covers the same frames, so its width is what is left;
        // none with no output to cut it by.
        let capture_channels = capture.len().checked_div(frames).unwrap_or(0);
        debug_assert_eq!(
            capture.len(),
            frames * capture_channels,
            "capture and output are not the same frames"
        );
        for (out_block, capture_block) in blocks(out, capture, capture_channels) {
            out_block.fill([0.0; OUTPUT_CHANNELS]);
            let scratch = &mut self.scratch[..out_block.len()];
            let (range, started) = match self.clock.advance(FrameCount(out_block.len())) {
                Some((range, started)) => (Some(range), started),
                None => (None, false),
            };
            self.audio.receive();
            // After the control side's events, so scheduled plays steal
            // last.
            if let Some(range) = range {
                // Before `play_scheduled`, so a play's stop in this block
                // finds its voice.
                if started {
                    self.audio.play_scheduled_start(range);
                }
                self.audio.play_scheduled(range);
            } else {
                // A pause or a stop ends the scheduled plays' voices.
                self.audio.stop_scheduled_voices();
            }
            self.audio.render(out_block, scratch);
            for (index, input) in self.inputs.iter().enumerate() {
                input.render(capture_block, scratch);
                // Here, before the next input overwrites scratch.
                self.recorders
                    .record(Tap::Input(InputId::new(index)), scratch, range);
                if input.monitoring() {
                    add(out_block, scratch);
                }
            }
            hard_clip(out_block);
            self.recorders.record(Tap::MainOut, out_block, range);
        }
    }
}

/// The realtime halves `create` makes, named so none can be passed in
/// another's place.
pub(crate) struct RendererParts {
    pub(crate) inputs: Inputs,
    pub(crate) audio: Audio,
    pub(crate) recorders: Recorders,
    pub(crate) clock: Clock,
}

/// A period cut into blocks, each output block with its capture.
fn blocks<'a>(
    out: &'a mut [f32],
    capture: &'a [f32],
    capture_channels: usize,
) -> impl Iterator<Item = (&'a mut [StereoSample], &'a [f32])> {
    let (frames, _) = out.as_chunks_mut::<{ OUTPUT_CHANNELS }>();
    frames
        .chunks_mut(BLOCK_LENGTH.0)
        .enumerate()
        .map(move |(index, out_block)| {
            let start = index * BLOCK_LENGTH.0 * capture_channels;
            let end = start + out_block.len() * capture_channels;
            (out_block, &capture[start..end])
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioConfig, AudioPlaceId, VoiceId};
    use crate::format::{ChannelLayout, FramePos, SAMPLE_RATE};
    use crate::{Config, Control, Created, create};

    /// A renderer with room for `places` loaded audio of one voice each,
    /// made by `create` so it keeps up with what the renderer holds.
    fn renderer(places: usize) -> (Control, Renderer) {
        let Created {
            control, renderer, ..
        } = create(Config {
            audio: AudioConfig {
                count: places,
                voices_per_audio: 1,
                ..AudioConfig::default()
            },
            ..Config::default()
        });
        (control, renderer)
    }

    /// Loads mono `samples` into `place`, then plays them.
    fn play(control: &mut Control, place: usize, samples: &[f32]) -> (AudioPlaceId, VoiceId) {
        let mut place = control.audio().get(place).unwrap();
        place.load(samples.to_vec(), ChannelLayout::Mono).unwrap();
        let voice = place.play().unwrap();
        (place.id(), voice)
    }

    #[test]
    fn voices_are_summed() {
        let (mut control, mut renderer) = renderer(2);
        let _quiet = play(&mut control, 0, &[0.25; 8]);
        let _loud = play(&mut control, 1, &[0.5; 8]);
        let mut out = vec![0.0; 8 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.75; 8 * 2]);
    }

    #[test]
    fn the_sum_is_clipped() {
        let (mut control, mut renderer) = renderer(2);
        let _first = play(&mut control, 0, &[0.75; 4]);
        let _second = play(&mut control, 1, &[0.75; 4]);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![1.0; 4 * 2]);
    }

    #[test]
    fn a_period_longer_than_a_block_plays_on_without_a_gap() {
        let frames = BLOCK_LENGTH.0 * 2 + 10;
        let ramp: Vec<f32> = (0..frames).map(|i| i as f32 / 1000.0).collect();
        let (mut control, mut renderer) = renderer(1);
        let _voice = play(&mut control, 0, &ramp);
        let mut out = vec![0.0; frames * 2];
        renderer.render(&[], &mut out);
        let heard: Vec<f32> = out.chunks(2).map(|frame| frame[0]).collect();
        assert_eq!(heard, ramp);
    }

    #[test]
    fn periods_shorter_than_a_block_play_on_without_a_gap() {
        let (mut control, mut renderer) = renderer(1);
        let _voice = play(&mut control, 0, &[0.1, 0.2, 0.3, 0.4]);
        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);
        renderer.render(&[], &mut out);
        assert_eq!(out, vec![0.3, 0.3, 0.4, 0.4]);
    }

    #[test]
    fn a_voice_that_plays_out_falls_silent() {
        let (mut control, mut renderer) = renderer(1);
        let _voice = play(&mut control, 0, &[0.5; 4]);
        let mut out = vec![0.0; 8 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(out[..4 * 2], [0.5; 4 * 2]);
        assert_eq!(out[4 * 2..], [0.0; 4 * 2]);
    }

    #[test]
    fn a_stopped_voice_falls_silent() {
        let (mut control, mut renderer) = renderer(1);
        let (_place, voice) = play(&mut control, 0, &[0.5; SAMPLE_RATE as usize]);
        renderer.render(&[], &mut [0.0; 4 * 2]);
        let mut place = control.audio().get(0).unwrap();
        place.stop(voice).unwrap();
        // 10 ms, twice its declick ramp.
        let mut out = vec![0.0; SAMPLE_RATE as usize / 100 * 2];
        renderer.render(&[], &mut out);
        assert!(out[0] > 0.0);
        assert_eq!(out[out.len() - 4 * 2..], [0.0; 4 * 2]);
    }

    #[test]
    fn a_play_with_every_voice_busy_starts_again_from_the_top() {
        let (mut control, mut renderer) = renderer(1);
        let (place, _first) = play(&mut control, 0, &[0.1, 0.2, 0.3, 0.4]);
        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);

        let mut place = control.audio().get(place.index()).unwrap();
        place.play().unwrap();
        renderer.render(&[], &mut out);

        assert_eq!(out, vec![0.1, 0.1, 0.2, 0.2]);
    }

    /// Loads mono `samples` into place 0 and sets it looping, then plays
    /// them. After the load, which turns looping off.
    fn play_looping(control: &mut Control, samples: &[f32]) -> VoiceId {
        let mut place = control.audio().get(0).unwrap();
        place.load(samples.to_vec(), ChannelLayout::Mono).unwrap();
        place.set_looping(true);
        place.play().unwrap()
    }

    /// The left side of each frame.
    fn left(out: &[f32]) -> Vec<f32> {
        out.chunks(2).map(|frame| frame[0]).collect()
    }

    #[test]
    fn a_voice_of_a_looping_place_goes_round() {
        let (mut control, mut renderer) = renderer(1);
        let _voice = play_looping(&mut control, &[0.1, 0.2, 0.3]);
        let mut out = vec![0.0; 8 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(left(&out), [0.1, 0.2, 0.3, 0.1, 0.2, 0.3, 0.1, 0.2]);
    }

    #[test]
    fn a_looping_voice_goes_round_across_blocks_without_a_gap() {
        let length = BLOCK_LENGTH.0 + 7;
        let ramp: Vec<f32> = (0..length).map(|i| i as f32 / 1000.0).collect();
        let (mut control, mut renderer) = renderer(1);
        let _voice = play_looping(&mut control, &ramp);
        let mut out = vec![0.0; length * 3 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(left(&out), ramp.repeat(3));
    }

    #[test]
    fn a_looping_voice_goes_round_between_the_start_and_the_end() {
        let (mut control, mut renderer) = renderer(1);
        let mut place = control.audio().get(0).unwrap();
        place
            .load(vec![0.1, 0.2, 0.3, 0.4], ChannelLayout::Mono)
            .unwrap();
        place.set_end(FramePos(3)).unwrap();
        place.set_start(FramePos(1)).unwrap();
        place.set_looping(true);
        place.play().unwrap();
        let mut out = vec![0.0; 5 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(left(&out), [0.2, 0.3, 0.2, 0.3, 0.2]);
    }

    #[test]
    fn looping_turned_off_lets_the_voice_play_out_to_the_end() {
        let (mut control, mut renderer) = renderer(1);
        let _voice = play_looping(&mut control, &[0.1, 0.2, 0.3]);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);

        control.audio().get(0).unwrap().set_looping(false);
        renderer.render(&[], &mut out);

        assert_eq!(left(&out), [0.2, 0.3, 0.0, 0.0]);
    }

    #[test]
    fn looping_turned_on_keeps_a_sounding_voice_going() {
        let (mut control, mut renderer) = renderer(1);
        let _voice = play(&mut control, 0, &[0.1, 0.2, 0.3]);
        let mut out = vec![0.0; 2 * 2];
        renderer.render(&[], &mut out);

        control.audio().get(0).unwrap().set_looping(true);
        renderer.render(&[], &mut out);

        assert_eq!(left(&out), [0.3, 0.1]);
    }

    #[test]
    fn a_stopped_looping_voice_falls_silent() {
        let (mut control, mut renderer) = renderer(1);
        let voice = play_looping(&mut control, &[0.5; 4]);
        renderer.render(&[], &mut [0.0; 6 * 2]);
        let mut place = control.audio().get(0).unwrap();
        place.stop(voice).unwrap();
        // 10 ms, twice its declick ramp.
        let mut out = vec![0.0; SAMPLE_RATE as usize / 100 * 2];
        renderer.render(&[], &mut out);
        assert!(out[0] > 0.0);
        assert_eq!(out[out.len() - 4 * 2..], [0.0; 4 * 2]);
    }

    #[test]
    fn a_load_turns_looping_off() {
        let (mut control, mut renderer) = renderer(1);
        let _old = play_looping(&mut control, &[0.5; 2]);
        let _new = play(&mut control, 0, &[0.1, 0.2]);
        let mut out = vec![0.0; 4 * 2];
        renderer.render(&[], &mut out);
        assert_eq!(left(&out), [0.1, 0.2, 0.0, 0.0]);
    }

    #[test]
    fn blocks_cut_the_capture_at_the_same_frames_as_the_output() {
        let frames = BLOCK_LENGTH.0 + 3;
        let mut out = vec![0.0; frames * 2];
        let capture: Vec<f32> = (0..frames * 3).map(|i| i as f32).collect();
        let cut: Vec<(usize, Vec<f32>)> = blocks(&mut out, &capture, 3)
            .map(|(out_block, capture_block)| (out_block.len(), capture_block.to_vec()))
            .collect();
        let split = BLOCK_LENGTH.0 * 3;
        assert_eq!(
            cut,
            [
                (BLOCK_LENGTH.0, capture[..split].to_vec()),
                (3, capture[split..].to_vec()),
            ]
        );
    }

    #[test]
    fn without_capture_channels_every_block_has_an_empty_capture() {
        let mut out = vec![0.0; (BLOCK_LENGTH.0 + 3) * 2];
        let cut: Vec<(usize, usize)> = blocks(&mut out, &[], 0)
            .map(|(out_block, capture_block)| (out_block.len(), capture_block.len()))
            .collect();
        assert_eq!(cut, [(BLOCK_LENGTH.0, 0), (3, 0)]);
    }
}
