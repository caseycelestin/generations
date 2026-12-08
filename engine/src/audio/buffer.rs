//! The audio a place holds: its samples and their layout.

use thiserror::Error;

use crate::format::{ChannelLayout, FrameCount};

#[derive(Debug)]
pub(super) struct AudioBuffer {
    pub(super) samples: Vec<f32>,
    pub(super) layout: ChannelLayout,
}

impl AudioBuffer {
    /// Whole frames only; refused samples come back in the error.
    pub(super) fn new(samples: Vec<f32>, layout: ChannelLayout) -> Result<Self, LoadError> {
        if !samples.len().is_multiple_of(layout.count()) {
            return Err(LoadError::PartFrame(samples));
        }
        Ok(Self { samples, layout })
    }

    /// How long it is.
    pub(super) fn frames(&self) -> FrameCount {
        FrameCount(self.samples.len() / self.layout.count())
    }
}

/// Nothing was loaded; the samples come back in it.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("the samples end part-way through a frame")]
    PartFrame(Vec<f32>),
    #[error("too many loads and clears are waiting for the renderer")]
    QueueFull(Vec<f32>),
}

impl LoadError {
    pub fn into_samples(self) -> Vec<f32> {
        match self {
            Self::PartFrame(samples) | Self::QueueFull(samples) => samples,
        }
    }
}
