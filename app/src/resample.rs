//! Bringing decoded audio to the engine's rate.

use engine::SAMPLE_RATE;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler, ResamplerConstructionError};
use thiserror::Error;

use crate::decode::Decoded;

/// Frames the resampler works on per pass: speed and memory only, not the
/// result.
const CHUNK_LENGTH: usize = 1024;

/// The samples at the engine's rate, in the layout they came in. Audio
/// already at the rate is handed back untouched.
pub(crate) fn resample(decoded: Decoded) -> Result<Vec<f32>, ResampleError> {
    let Decoded {
        rate,
        layout,
        samples,
    } = decoded;
    if rate == SAMPLE_RATE {
        return Ok(samples);
    }
    let channels = layout.count();
    let frames = samples.len() / channels;
    // Synchronous, as the ratio of two fixed rates is exact, and over the
    // whole clip in one call, so the resampler's own delay is trimmed and
    // the result starts where the clip starts.
    let mut resampler = Fft::<f32>::new(
        rate as usize,
        SAMPLE_RATE as usize,
        CHUNK_LENGTH,
        channels,
        FixedSync::Input,
    )
    .map_err(|source| ResampleError::Rate { rate, source })?;
    // The worst case; what came out is shorter.
    let out_frames = resampler.process_all_needed_output_len(frames);
    let mut out = vec![0.0; out_frames * channels];
    let produced = {
        let input = InterleavedSlice::new(&samples[..], channels, frames)
            .expect("the frame count came from the slice's length");
        let mut output = InterleavedSlice::new_mut(&mut out[..], channels, out_frames)
            .expect("allocated for exactly this many frames");
        let (_, produced) = resampler.process_all_into_buffer(&input, &mut output, frames, None)?;
        produced
    };
    out.truncate(produced * channels);
    Ok(out)
}

#[derive(Debug, Error)]
pub enum ResampleError {
    #[error("cannot resample from {rate} Hz to {SAMPLE_RATE} Hz: {source}")]
    Rate {
        rate: u32,
        source: ResamplerConstructionError,
    },
    #[error(transparent)]
    Resample(#[from] rubato::ResampleError),
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use engine::ChannelLayout;

    use super::*;

    /// One second of a sine at `pitch` Hz, mono, at `rate`.
    fn tone(pitch: f32, rate: u32) -> Decoded {
        let samples = (0..rate)
            .map(|i| (TAU * pitch * i as f32 / rate as f32).sin())
            .collect();
        Decoded {
            rate,
            layout: ChannelLayout::Mono,
            samples,
        }
    }

    #[test]
    fn audio_at_the_engines_rate_is_handed_back_untouched() {
        let decoded = Decoded {
            rate: SAMPLE_RATE,
            layout: ChannelLayout::Mono,
            samples: vec![0.5, -0.25],
        };
        let before = decoded.samples.as_ptr();
        let samples = resample(decoded).unwrap();
        assert_eq!(samples, vec![0.5, -0.25]);
        // The same allocation: nothing was copied.
        assert_eq!(samples.as_ptr(), before);
    }

    #[test]
    fn another_rate_keeps_the_length_in_time() {
        for rate in [22_050, 44_100, 96_000] {
            let samples = resample(tone(440.0, rate)).unwrap();
            let second = SAMPLE_RATE as usize;
            assert!(samples.len().abs_diff(second) <= 1, "{rate} Hz");
        }
    }

    #[test]
    fn a_tone_keeps_its_pitch() {
        for rate in [22_050, 44_100, 96_000] {
            let samples = resample(tone(440.0, rate)).unwrap();
            // Upward zero crossings in one second: the pitch in Hz.
            let crossings = samples
                .windows(2)
                .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
                .count();
            assert!(crossings.abs_diff(440) <= 1, "{rate} Hz: {crossings}");
        }
    }

    #[test]
    fn stereo_stays_left_then_right() {
        // A second with a steady level on each side.
        let frames = 96_000;
        let decoded = Decoded {
            rate: 96_000,
            layout: ChannelLayout::Stereo,
            samples: [0.5, -0.25].repeat(frames),
        };
        let samples = resample(decoded).unwrap();
        // The middle, away from the ringing at each end.
        let middle = &samples[samples.len() / 2 - 100..samples.len() / 2 + 100];
        for frame in middle.as_chunks::<2>().0 {
            assert!((frame[0] - 0.5).abs() < 0.001, "left {}", frame[0]);
            assert!((frame[1] + 0.25).abs() < 0.001, "right {}", frame[1]);
        }
    }
}
