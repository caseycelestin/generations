//! Musical time: positions and lengths on the grid of ticks, as `format`
//! has them in frames. The clock turns one into the other.

use std::ops::{Add, Div, Mul, Sub};

/// Ticks per quarter note. 960 splits into triplets and quintuplets, and a
/// tick (about 0.5 ms at 120 BPM) is finer than a press can be heard to land.
pub const PPQN: u64 = 960;

/// Fractional, since a block rarely begins on a whole tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct ClockPos(pub f64);

/// A place on the grid of `PPQN` ticks, named ahead for the clock to pass;
/// whole, since nothing is scheduled between ticks. A `u32`, so the type
/// alone keeps it in range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickPos(pub u32);

impl TickPos {
    /// About 26 days in at 120 BPM, 3 at `MAX_BPM`.
    pub const MAX: Self = Self(u32::MAX);

    /// As `/`, but a part of `count` left over counts as one more.
    pub fn div_ceil(self, count: TickCount) -> u32 {
        self.0.div_ceil(count.0)
    }
}

/// A whole number of ticks on the grid, such as a step's length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickCount(pub u32);

/// Past `TickPos::MAX`: as with `u32`, panics in debug builds and wraps in
/// release.
impl Add<TickCount> for TickPos {
    type Output = Self;

    fn add(self, count: TickCount) -> Self {
        Self(self.0 + count.0)
    }
}

/// How many whole `count`s fit from tick 0 to this moment. A zero `count`
/// panics, as with `u32`.
impl Div<TickCount> for TickPos {
    type Output = u32;

    fn div(self, count: TickCount) -> u32 {
        self.0 / count.0
    }
}

/// Past `u32::MAX` ticks: as with `u32`, panics in debug builds and wraps
/// in release.
impl Mul<u32> for TickCount {
    type Output = Self;

    fn mul(self, times: u32) -> Self {
        Self(self.0 * times)
    }
}

impl From<TickPos> for ClockPos {
    fn from(tick: TickPos) -> Self {
        Self(f64::from(tick.0))
    }
}

/// Fractional, since a block rarely covers a whole number of ticks.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct ClockDuration(pub f64);

impl From<TickCount> for ClockDuration {
    fn from(count: TickCount) -> Self {
        Self(f64::from(count.0))
    }
}

impl Add<ClockDuration> for ClockPos {
    type Output = Self;

    fn add(self, length: ClockDuration) -> Self {
        Self(self.0 + length.0)
    }
}

impl Sub for ClockPos {
    type Output = ClockDuration;

    fn sub(self, earlier: Self) -> ClockDuration {
        ClockDuration(self.0 - earlier.0)
    }
}

impl Mul<usize> for ClockDuration {
    type Output = Self;

    fn mul(self, count: usize) -> Self {
        Self(self.0 * count as f64)
    }
}

/// How many of `other` fit in `self`.
impl Div for ClockDuration {
    type Output = f64;

    fn div(self, other: Self) -> f64 {
        self.0 / other.0
    }
}
