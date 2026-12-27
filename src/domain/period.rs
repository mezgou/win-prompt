//! Local reporting periods in display order.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Period {
    #[default]
    Today,
    SevenDays,
    ThisMonth,
}

impl Period {
    pub(crate) const ALL: [Self; 3] = [Self::Today, Self::SevenDays, Self::ThisMonth];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}
