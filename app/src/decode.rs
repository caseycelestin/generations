//! Reading an audio file into samples, at the file's own rate. The one
//! format read is WAV: integer PCM up to 32 bits, or 32-bit float.

use std::io;
use std::path::Path;

use engine::{ChannelLayout, ChannelLayoutError};
use hound::{SampleFormat, WavReader};
use thiserror::Error;

/// A file's audio as it was found: not yet at the engine's rate.
#[derive(Debug)]
pub(crate) struct Decoded {
    /// In Hz.
    pub(crate) rate: u32,
    pub(crate) layout: ChannelLayout,
    /// Interleaved.
    pub(crate) samples: Vec<f32>,
}

/// Refused before any audio is read, unless the file itself is cut short.
pub(crate) fn decode(path: &Path) -> Result<Decoded, DecodeError> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let layout = ChannelLayout::try_from(spec.channels)?;
    let samples = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Float, 32) => reader.samples::<f32>().collect::<Result<_, _>>()?,
        (SampleFormat::Int, bits @ 1..=32) => {
            // By the file's own width, so every width lands on the same
            // range; exact up to 24 bits.
            let scale = (1u64 << (bits - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|sample| sample.map(|value| value as f32 / scale))
                .collect::<Result<_, _>>()?
        }
        (format, bits) => {
            let reason = format!("{bits}-bit {format:?} samples are not supported");
            return Err(DecodeError::Malformed(reason));
        }
    };
    Ok(Decoded {
        rate: spec.sample_rate,
        layout,
        samples,
    })
}

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("reading the file: {0}")]
    Io(#[source] io::Error),
    /// Another format, a broken file, or a sample width not read.
    #[error("not a WAV this reads: {0}")]
    Malformed(String),
    #[error(transparent)]
    Channels(#[from] ChannelLayoutError),
}

impl From<hound::Error> for DecodeError {
    fn from(e: hound::Error) -> Self {
        match e {
            hound::Error::IoError(source) => Self::Io(source),
            other => Self::Malformed(other.to_string()),
        }
    }
}
