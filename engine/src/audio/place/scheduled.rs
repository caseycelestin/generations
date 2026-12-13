use crate::audio::events::Event;
use crate::clock::TickRange;

/// The audio thread's side of one scheduled-play slot.
#[derive(Debug)]
pub(super) struct ScheduledPlay {}

impl ScheduledPlay {
    /// Its plays that fall in `range`: none, one, or more than one for a
    /// loop shorter than the range.
    pub(super) fn events(&self, range: TickRange) -> impl Iterator<Item = Event> {
        todo!();
        #[allow(unreachable_code)]
        std::iter::empty()
    }
}
