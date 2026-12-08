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
