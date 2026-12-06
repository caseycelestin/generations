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
    /// `end` or the buffer's end if that is sooner, going back to
    /// `loop_start` from there if there is one. Returns how many frames it
    /// wrote; the rest of `out` is untouched.
    pub(super) fn render(
        &mut self,
        out: &mut [StereoSample],
        buffer: &AudioBuffer,
        loop_start: Option<FramePos>,
        end: FramePos,
    ) -> FrameCount {
        let channels = buffer.layout.count();
        let frames = (buffer.samples.len() / channels).min(end.0);
        // Nothing to go around, and no frame to make progress on.
        if loop_start.is_some_and(|start| start.0 >= frames) {
            return FrameCount(0);
        }
        let mut written = 0;
        // More than once a block when the region is shorter than one.
        while written < out.len() {
            // Also a position past the end: the points can be a block
            // ahead of the buffer.
            if self.position.0 >= frames {
                let Some(start) = loop_start else {
                    break;
                };
                self.position = start;
            }
            let count = (out.len() - written).min(frames - self.position.0);
            let first = self.position.0 * channels;
            let samples = &buffer.samples[first..first + count * channels];
            write(&mut out[written..written + count], samples, buffer.layout);
            written += count;
            self.position = FramePos(self.position.0 + count);
        }
        FrameCount(written)
    }
}

/// Interleaved `samples` in `layout` as stereo frames over `out`.
fn write(out: &mut [StereoSample], samples: &[f32], layout: ChannelLayout) {
    match layout {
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
}
