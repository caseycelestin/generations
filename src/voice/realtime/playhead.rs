//! Where a voice is in its audio, and the reading from there. Audio thread
//! only.

use crate::audio::AudioBuffer;
use crate::format::{ChannelLayout, FrameCount, FramePos, StereoSample};

#[derive(Debug, Clone, Copy)]
pub(super) struct Playhead {
    /// The next frame to be read.
    position: FramePos,
}

impl Playhead {
    pub(super) fn new(position: FramePos) -> Self {
        Self { position }
    }

    /// Writes `buffer` from where it is over the front of `out`, up to
    /// `end` or the buffer's end if that is sooner. Returns how many frames
    /// it wrote; the rest of `out` is untouched.
    pub(super) fn render(
        &mut self,
        out: &mut [StereoSample],
        buffer: &AudioBuffer,
        end: FramePos,
    ) -> FrameCount {
        let channels = buffer.layout.count();
        let frames = (buffer.samples.len() / channels).min(end.0);
        // The points can be a block ahead of the buffer, so a position past
        // it writes nothing rather than slicing backwards.
        if self.position.0 >= frames {
            return FrameCount(0);
        }
        let block_end = (self.position.0 + out.len()).min(frames);
        let samples = &buffer.samples[self.position.0 * channels..block_end * channels];
        match buffer.layout {
            // The same on both sides.
            ChannelLayout::Mono => {
                for (frame, &sample) in out.iter_mut().zip(samples) {
                    *frame = [sample, sample];
                }
            }
            ChannelLayout::Stereo => {
                let (pairs, _) = samples.as_chunks::<2>();
                for (frame, pair) in out.iter_mut().zip(pairs) {
                    *frame = *pair;
                }
            }
        }
        let count = block_end - self.position.0;
        self.position = FramePos(block_end);
        FrameCount(count)
    }
}
