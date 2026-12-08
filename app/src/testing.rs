//! WAV files for tests, written into a directory the test owns.

use std::path::PathBuf;

use hound::{SampleFormat, WavSpec, WavWriter};
use tempfile::TempDir;

/// 32-bit float, interleaved.
pub(crate) fn float_wav(dir: &TempDir, rate: u32, channels: u16, samples: &[f32]) -> PathBuf {
    let spec = WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let path = dir.path().join("float.wav");
    let mut writer = WavWriter::create(&path, spec).unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    path
}

/// Integer PCM, `bits` wide, mono at the engine's rate.
pub(crate) fn int_wav(dir: &TempDir, bits: u16, samples: &[i32]) -> PathBuf {
    let spec = WavSpec {
        channels: 1,
        sample_rate: engine::SAMPLE_RATE,
        bits_per_sample: bits,
        sample_format: SampleFormat::Int,
    };
    let path = dir.path().join(format!("int{bits}.wav"));
    let mut writer = WavWriter::create(&path, spec).unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    path
}
