//! Musical time: positions and lengths on the grid of ticks, as `format`
//! has them in frames. The clock turns one into the other.

use std::ops::{Add, Div, Mul};

/// Ticks per quarter note. 960 splits into triplets and quintuplets, and a
/// tick (about 0.5 ms at 120 BPM) is finer than a press can be heard to land.
pub const PPQN: u64 = 960;

/// A place on the grid of `PPQN` ticks, named ahead for the clock to pass;
/// whole, since nothing is scheduled between ticks. A `u32`, so the type
/// alone keeps it in range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickPos(pub u32);

impl TickPos {
    /// About 26 days in at 120 BPM, 3 at [`MAX_BPM`](crate::MAX_BPM).
    pub const MAX: Self = Self(u32::MAX);

    /// As `/`, but a part of `count` left over counts as one more.
    pub fn div_ceil(self, count: TickCount) -> u32 {
        self.0.div_ceil(count.0)
    }

    /// The ticks from `earlier` to this; `None` if `earlier` is after it.
    pub fn checked_sub(self, earlier: TickPos) -> Option<TickCount> {
        self.0.checked_sub(earlier.0).map(TickCount)
    }

    /// `None` past `TickPos::MAX`.
    pub fn checked_add(self, count: TickCount) -> Option<Self> {
        self.0.checked_add(count.0).map(Self)
    }

    /// Stops at `TickPos::MAX`.
    pub fn saturating_add(self, count: TickCount) -> Self {
        Self(self.0.saturating_add(count.0))
    }
}

/// A whole number of ticks on the grid, such as a step's length.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TickCount(pub u32);

impl TickCount {
    /// As `/`, but a part of `count` left over counts as one more.
    pub fn div_ceil(self, count: TickCount) -> u32 {
        self.0.div_ceil(count.0)
    }

    /// Stops at `u32::MAX` ticks.
    pub fn saturating_mul(self, times: u32) -> Self {
        Self(self.0.saturating_mul(times))
    }
}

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
