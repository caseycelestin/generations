mod playhead;

use std::num::NonZeroU8;

use self::playhead::Playhead;
use crate::audio::buffer::AudioBuffer;
use crate::audio::events::{Event, StartedBy};
use crate::format::{FrameCount, FramePos, SAMPLE_RATE, StereoSample};
use crate::math::add;

/// How long a stopped voice ramps down to silence, so it ends without a
/// click: 5 ms, short enough not to be heard as a fade.
const DECLICK: FrameCount = FrameCount(SAMPLE_RATE as usize / 200);

/// A place's settings as its place read them for one block, the same for
/// every voice of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlaceSettings {
    /// Where a voice at the end goes back to; `None` ends it there.
    pub(super) loop_start: Option<FramePos>,
    /// One past the last frame a voice plays.
    pub(super) end: FramePos,
    /// A gain on every voice.
    pub(super) level: f32,
}

/// A place's voices, on the audio thread only.
#[derive(Debug)]
pub(super) struct Voices {
    /// A free slot holds none; never resized.
    pub(super) slots: Box<[Option<Voice>]>,
    /// Voices started here so far, each stamped with it as its age.
    started: u64,
}

impl Voices {
    pub(super) fn new(count: usize) -> Self {
        Self {
            slots: vec![None; count].into_boxed_slice(),
            started: 0,
        }
    }

    /// A play starts a voice at `start`, the place's start as it is now;
    /// a stop ends every voice it names, nothing once those have ended or
    /// been stolen.
    pub(super) fn handle(&mut self, event: Event, start: FramePos) {
        match event {
            Event::Play(play) => {
                // `None` sorts first, so a free slot is taken; with none
                // free the oldest is cut, since a play must sound.
                let slot = self
                    .slots
                    .iter_mut()
                    .min_by_key(|slot| slot.map(|voice| voice.started))
                    .expect("an audio has at least one voice");
                *slot = Some(Voice::new(
                    play.started_by,
                    self.started,
                    start,
                    play.offset,
                    play.velocity,
                ));
                self.started += 1;
            }
            Event::Stop(stop) => {
                for voice in self.slots.iter_mut().flatten() {
                    // One already fading keeps its ramp, so it never comes
                    // back up.
                    if voice.started_by == stop.started_by && voice.fade.is_none() {
                        voice.stop = Some(stop.offset - FramePos(0));
                    }
                }
            }
        }
    }
}

/// A sounding voice, on the audio thread only; a free slot holds none.
#[derive(Debug, Clone, Copy)]
pub(super) struct Voice {
    /// Which a stop must match.
    pub(super) started_by: StartedBy,
    /// From the renderer's own count, so the lowest is the oldest to
    /// steal.
    pub(super) started: u64,
    playhead: Playhead,
    /// Frames of the next block to stay silent for before it sounds; 0
    /// once it has.
    wait: FrameCount,
    /// Frames into the next block where its declick ramp starts; `None`
    /// plays on.
    stop: Option<FrameCount>,
    /// Frames of the declick ramp still to play once past its stop; `None`
    /// before the stop.
    fade: Option<FrameCount>,
    /// Whether it has written a frame yet; one stopped before it has needs
    /// no ramp.
    sounded: bool,
    velocity: NonZeroU8,
}

impl Voice {
    /// Sounds from `start` in its audio, `offset` frames into the next
    /// block.
    pub(super) fn new(
        started_by: StartedBy,
        started: u64,
        start: FramePos,
        offset: FramePos,
        velocity: NonZeroU8,
    ) -> Self {
        Self {
            started_by,
            started,
            playhead: Playhead::new(start),
            wait: offset - FramePos(0),
            stop: None,
            fade: None,
            sounded: false,
            velocity,
        }
    }

    /// Adds this block of it into `out`, up to its stop, the settings' end
    /// or the buffer's end, whichever is soonest, going back to their loop
    /// start from the end if there is one, scaled by their level; false
    /// once it has ended. `scratch` is its working space, as long as `out` at
    /// least.
    pub(super) fn render(
        &mut self,
        out: &mut [StereoSample],
        scratch: &mut [StereoSample],
        buffer: &AudioBuffer,
        settings: PlaceSettings,
    ) -> bool {
        // An offset is inside its block; clamped anyway, so a bad one
        // never panics here.
        let wait = self.wait.0.min(out.len());
        let stop = self.stop.map_or(out.len(), |stop| stop.0.min(out.len()));
        // Past its stop it plays on through what is left of its ramp; one
        // stopped before it has sounded has no click to ramp and ends silent.
        let left = match self.stop {
            Some(_) if self.sounded || stop > wait => self.fade.unwrap_or(DECLICK).0,
            _ => 0,
        };
        let end = (stop + left).min(out.len()).max(wait);
        let out = &mut out[wait..end];
        self.wait = FrameCount(0);
        let count = self.playhead.render(
            &mut scratch[..out.len()],
            buffer,
            settings.loop_start,
            settings.end,
        );
        let block = &mut scratch[..count.0];
        // Linear for now, so the top velocity is the place's level.
        let gain = f32::from(self.velocity.get()) / f32::from(u8::MAX) * settings.level;
        for sample in block.as_flattened_mut() {
            *sample *= gain;
        }
        let ramp = block.iter_mut().skip(stop.saturating_sub(wait));
        for (played, frame) in ramp.enumerate() {
            let ramp = (left - played) as f32 / DECLICK.0 as f32;
            for sample in frame {
                *sample *= ramp;
            }
        }
        add(out, block);
        self.sounded |= count.0 > 0;
        if self.stop.is_some() {
            // The ramp goes on from the next block's first frame.
            self.fade = Some(FrameCount(left - end.saturating_sub(stop.max(wait))));
            self.stop = Some(FrameCount(0));
        }
        // Short of the block, its audio ran out; a stop ends it once its
        // ramp has.
        count.0 == out.len() && self.fade != Some(FrameCount(0))
    }
}
