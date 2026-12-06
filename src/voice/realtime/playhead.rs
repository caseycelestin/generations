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
        let count = playhead.render(&mut out, &buffer, None, FramePos(2));
        assert_eq!(count, FrameCount(2));
        assert_eq!(out, [[0.1, 0.1], [0.2, 0.2]]);
    }

    #[test]
    fn stereo_keeps_its_sides() {
        let buffer = AudioBuffer::new(vec![0.1, 0.2, 0.3, 0.4], ChannelLayout::Stereo).unwrap();
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer, None, FramePos(2));
        assert_eq!(count, FrameCount(2));
        assert_eq!(out, [[0.1, 0.2], [0.3, 0.4]]);
    }

    #[test]
    fn it_reads_from_where_it_was_made() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(2));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer, None, FramePos(4));
        assert_eq!(left(&out), [0.3, 0.4]);
    }

    #[test]
    fn the_next_render_carries_on() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer, None, FramePos(4));
        playhead.render(&mut out, &buffer, None, FramePos(4));
        assert_eq!(left(&out), [0.3, 0.4]);
    }

    #[test]
    fn it_stops_at_the_end_and_leaves_the_rest_untouched() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[9.0; 2]; 4];
        let count = playhead.render(&mut out, &buffer, None, FramePos(2));
        assert_eq!(count, FrameCount(2));
        assert_eq!(left(&out), [0.1, 0.2, 9.0, 9.0]);
    }

    #[test]
    fn an_end_past_the_buffer_stops_at_the_buffers_end() {
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 4];
        let count = playhead.render(&mut out, &buffer, None, FramePos(8));
        assert_eq!(count, FrameCount(2));
    }

    #[test]
    fn at_the_end_it_writes_nothing() {
        let buffer = mono(&[0.1, 0.2]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer, None, FramePos(2));
        let count = playhead.render(&mut out, &buffer, None, FramePos(2));
        assert_eq!(count, FrameCount(0));
    }

    #[test]
    fn with_a_loop_start_it_goes_back_there_at_the_end() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 6];
        let count = playhead.render(&mut out, &buffer, Some(FramePos(1)), FramePos(3));
        assert_eq!(count, FrameCount(6));
        assert_eq!(left(&out), [0.1, 0.2, 0.3, 0.2, 0.3, 0.2]);
    }

    #[test]
    fn going_back_carries_over_to_the_next_render() {
        let buffer = mono(&[0.1, 0.2, 0.3]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer, Some(FramePos(0)), FramePos(3));
        playhead.render(&mut out, &buffer, Some(FramePos(0)), FramePos(3));
        assert_eq!(left(&out), [0.3, 0.1]);
    }

    #[test]
    fn a_loop_start_taken_away_lets_it_play_out_to_the_end() {
        let buffer = mono(&[0.1, 0.2, 0.3]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 4];
        playhead.render(&mut out, &buffer, Some(FramePos(0)), FramePos(3));
        let count = playhead.render(&mut out, &buffer, None, FramePos(3));
        assert_eq!(count, FrameCount(2));
        assert_eq!(left(&out[..2]), [0.2, 0.3]);
    }

    #[test]
    fn a_moved_loop_start_is_where_it_goes_back_to_next() {
        let buffer = mono(&[0.1, 0.2, 0.3]);
        let mut playhead = Playhead::new(FramePos(0));
        let mut out = [[0.0; 2]; 2];
        playhead.render(&mut out, &buffer, Some(FramePos(0)), FramePos(3));
        playhead.render(&mut out, &buffer, Some(FramePos(1)), FramePos(3));
        assert_eq!(left(&out), [0.3, 0.2]);
    }

    #[test]
    fn past_a_moved_end_it_writes_nothing_without_a_loop_start() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(3));
        let mut out = [[0.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer, None, FramePos(2));
        assert_eq!(count, FrameCount(0));
    }

    #[test]
    fn past_a_moved_end_it_goes_back_to_the_loop_start() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(3));
        let mut out = [[0.0; 2]; 3];
        let count = playhead.render(&mut out, &buffer, Some(FramePos(0)), FramePos(2));
        assert_eq!(count, FrameCount(3));
        assert_eq!(left(&out), [0.1, 0.2, 0.1]);
    }

    #[test]
    fn a_loop_start_at_the_end_writes_nothing() {
        let buffer = mono(&[0.1, 0.2, 0.3, 0.4]);
        let mut playhead = Playhead::new(FramePos(2));
        let mut out = [[0.0; 2]; 2];
        let count = playhead.render(&mut out, &buffer, Some(FramePos(2)), FramePos(2));
        assert_eq!(count, FrameCount(0));
    }
}
