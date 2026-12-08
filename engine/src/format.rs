//! The one sample format everything runs at, so nothing between the file
//! and the device converts or checks. Audio is mono or stereo; a raw channel
//! count exists only where a file hands one over, and becomes a layout there
//! or is refused.

use std::ops::{Add, AddAssign, Sub};

use thiserror::Error;

/// In Hz.
pub const SAMPLE_RATE: u32 = 48_000;

/// Always stereo.
pub const OUTPUT_CHANNELS: usize = 2;

pub(crate) type StereoSample = [f32; OUTPUT_CHANNELS];

/// A `usize` so it indexes buffers; on a 32-bit target a running count
/// wraps after about 25 hours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameCount(pub usize);

impl FrameCount {
    pub(crate) fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

impl AddAssign for FrameCount {
    fn add_assign(&mut self, other: Self) {
        self.0 += other.0;
    }
}

/// A point in frames, counted from a start each use names, such as a
/// block's first frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FramePos(pub usize);

impl Add<FrameCount> for FramePos {
    type Output = Self;

    fn add(self, count: FrameCount) -> Self {
        Self(self.0 + count.0)
    }
}

/// `earlier` must not be after `self`: as with `usize`, that panics in debug
/// builds and wraps in release.
impl Sub for FramePos {
    type Output = FrameCount;

    fn sub(self, earlier: Self) -> FrameCount {
        FrameCount(self.0 - earlier.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ChannelLayoutError {
    #[error("channel count {0} is neither mono nor stereo")]
    BadChannelCount(u16),
}

/// Mono is heard on both sides. Interleaved stereo is left then right
/// everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelLayout {
    Mono,
    Stereo,
}

impl ChannelLayout {
    pub fn count(self) -> usize {
        match self {
            ChannelLayout::Mono => 1,
            ChannelLayout::Stereo => 2,
        }
    }
}

impl TryFrom<u16> for ChannelLayout {
    type Error = ChannelLayoutError;

    fn try_from(channels: u16) -> Result<Self, ChannelLayoutError> {
        match channels {
            1 => Ok(ChannelLayout::Mono),
            2 => Ok(ChannelLayout::Stereo),
            _ => Err(ChannelLayoutError::BadChannelCount(channels)),
        }
    }
}

impl From<ChannelLayout> for u16 {
    fn from(layout: ChannelLayout) -> u16 {
        match layout {
            ChannelLayout::Mono => 1,
            ChannelLayout::Stereo => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelLayout::{Mono, Stereo};
    use super::*;

    #[test]
    fn a_channel_count_is_a_layout_or_refused() {
        assert_eq!(ChannelLayout::try_from(1), Ok(Mono));
        assert_eq!(ChannelLayout::try_from(2), Ok(Stereo));
        assert_eq!(
            ChannelLayout::try_from(0),
            Err(ChannelLayoutError::BadChannelCount(0))
        );
        assert_eq!(
            ChannelLayout::try_from(3),
            Err(ChannelLayoutError::BadChannelCount(3))
        );
        assert_eq!(u16::from(Stereo), 2);
    }
}
