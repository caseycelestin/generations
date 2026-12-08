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

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;
    use crate::testing::{float_wav, int_wav};

    #[test]
    fn float_samples_are_read_as_they_are() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 1, &[0.5, -0.25, 1.5]);
        let decoded = decode(&path).unwrap();
        assert_eq!(decoded.samples, vec![0.5, -0.25, 1.5]);
    }

    #[test]
    fn integer_samples_are_scaled_by_their_own_width() {
        let dir = tempdir().unwrap();
        // Half of full scale, then the most negative value, at each width.
        for bits in [8, 16, 24, 32] {
            let lowest = -(1i64 << (bits - 1)) as i32;
            let path = int_wav(&dir, bits, &[-(lowest / 2), lowest, 0]);
            let decoded = decode(&path).unwrap();
            assert_eq!(decoded.samples, vec![0.5, -1.0, 0.0], "{bits} bits");
        }
    }

    #[test]
    fn the_files_rate_and_layout_are_kept() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 44_100, 2, &[0.5, -0.5]);
        let decoded = decode(&path).unwrap();
        assert_eq!(decoded.rate, 44_100);
        assert_eq!(decoded.layout, ChannelLayout::Stereo);
    }

    #[test]
    fn more_than_two_channels_is_refused() {
        let dir = tempdir().unwrap();
        let path = float_wav(&dir, 48_000, 3, &[0.5; 3]);
        let refused = decode(&path).unwrap_err();
        assert!(matches!(
            refused,
            DecodeError::Channels(ChannelLayoutError::BadChannelCount(3))
        ));
    }

    #[test]
    fn a_file_that_is_not_a_wav_is_malformed() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("notes.wav");
        fs::write(&path, "not audio").unwrap();
        let refused = decode(&path).unwrap_err();
        assert!(matches!(refused, DecodeError::Malformed(_)));
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let dir = tempdir().unwrap();
        let refused = decode(&dir.path().join("missing.wav")).unwrap_err();
        assert!(matches!(refused, DecodeError::Io(_)));
    }
}
