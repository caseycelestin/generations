mod playhead;

use std::num::NonZeroU8;

use self::playhead::Playhead;
use crate::audio::buffer::AudioBuffer;
use crate::audio::events::StartedBy;
use crate::format::{FrameCount, FramePos, StereoSample};
use crate::math::add;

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
            velocity,
        }
    }

    /// Adds this block of it into `out`, up to the settings' end or the
    /// buffer's end if that is sooner, going back to their loop start
    /// from there if there is one, scaled by their level; false once it
    /// has ended. `scratch` is its working space, as long as `out` at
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
        let out = &mut out[wait..];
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
        add(out, block);
        // Short of the block, its audio ran out.
        count.0 == out.len()
    }
}
