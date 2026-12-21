//! Where a voice is in its audio, and the reading from there. Audio thread
//! only.

use crate::audio::buffer::AudioBuffer;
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

    /// Writes `buffer` from where it is over the front of `out`, up to the
    /// buffer's end. Returns how many frames it wrote; the rest of `out` is
    /// untouched.
    pub(super) fn render(&mut self, out: &mut [StereoSample], buffer: &AudioBuffer) -> FrameCount {
        let channels = buffer.layout.count();
        // None left from a position past the end.
        let left = buffer.frames().0.saturating_sub(self.position.0);
        if left == 0 {
            return FrameCount(0);
        }
        let count = out.len().min(left);
        let first = self.position.0 * channels;
        let samples = &buffer.samples[first..first + count * channels];
        write(&mut out[..count], samples, buffer.layout);
        self.position = FramePos(self.position.0 + count);
        FrameCount(count)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(samples: &[f32]) -> AudioBuffer {
        AudioBuffer::new(samples.to_vec(), ChannelLayout::Mono).unwrap()
    }

    /// The left side of each frame.
    fn left(out: &[StereoSample]) -> Vec<f32> {
        out.iter().map(|frame| frame[0]).collect()
    }

    #[test]
    fn mono_is_written_to_both_sides() {
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer);
        assert_eq!(count, FrameCount(2));
        assert_eq!(out, [[0.1, 0.1], [0.2, 0.2]]);
    }

    #[test]
    fn stereo_keeps_its_sides() {
        let buffer = AudioBuffer::new(vec![0.1, 0.2, 0.3, 0.4], ChannelLayout::Stereo).unwrap();
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer);
        assert_eq!(count, FrameCount(2));
        assert_eq!(out, [[0.1, 0.2], [0.3, 0.4]]);
    }

    #[test]
    fn it_reads_from_where_it_was_made() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(2));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer);
        assert_eq!(left(&out), [0.3, 0.4]);
    }

    #[test]
    fn the_next_render_carries_on() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer);
        playhead.render(&mut out, &buffer);
        assert_eq!(left(&out), [0.3, 0.4]);
    }

    #[test]
    fn it_stops_at_the_end_and_leaves_the_rest_untouched() {
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[9.0; 2]; 4];
        let count = playhead.render(&mut out, &buffer);
        assert_eq!(count, FrameCount(2));
        assert_eq!(left(&out), [0.1, 0.2, 9.0, 9.0]);
    }

    #[test]
    fn at_the_end_it_writes_nothing() {
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer);
        let count = playhead.render(&mut out, &buffer);
        assert_eq!(count, FrameCount(0));
    }

    #[test]
    fn past_the_end_it_writes_nothing() {
        // As a voice caught up past its audio's end starts.
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(5));
        let mut out = [[9.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer);
        assert_eq!(count, FrameCount(0));
        assert_eq!(left(&out), [9.0, 9.0]);
    }
}
