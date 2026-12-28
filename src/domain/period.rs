//! Rolling civil dates, anchored to one exclusive UTC cutoff.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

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

#[derive(Clone)]
pub(crate) struct Calendar {
    pub(crate) cutoff_ms: i64,
    pub(crate) start: [Date; 3],
    pub(crate) end: Date,
    pub(crate) zone: TimeZone,
}

impl Calendar {
    pub(crate) fn new(now: Timestamp, zone: TimeZone) -> Self {
        let end = zone.to_datetime(now).date();
        let week = end.saturating_sub(6.days());

        Self {
            cutoff_ms: now.as_millisecond(),
            start: [end, week, end.first_of_month()],
            end,
            zone,
        }
    }

    /// Convert with the offset at the event, including both sides of a clock change.
    pub(crate) fn membership(&self, at_ms: i64) -> [bool; 3] {
        let Ok(at) = Timestamp::from_millisecond(at_ms) else {
            return [false; 3];
        };

        let date = self.zone.to_datetime(at).date();
        self.start
            .map(|start| at_ms < self.cutoff_ms && start <= date && date <= self.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instant(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn exclusive_end_and_local_leap_day() {
        let zone = TimeZone::get("Asia/Tokyo").unwrap();
        let cal = Calendar::new("2024-02-29T15:00:00Z".parse().unwrap(), zone);

        assert_eq!(cal.end, "2024-03-01".parse::<Date>().unwrap());
        assert_eq!(cal.start[1], "2024-02-24".parse::<Date>().unwrap());
        assert_eq!(cal.membership(cal.cutoff_ms), [false; 3]);
        assert_eq!(cal.membership(cal.cutoff_ms - 1), [false, true, false]);
        assert_eq!(cal.membership(instant("2024-02-23T14:59:59Z")), [false; 3]);
    }

    #[test]
    fn both_repeated_hours_and_short_day_are_civil_days() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let fall = Calendar::new("2026-11-02T04:59:59Z".parse().unwrap(), zone.clone());
        let spring = Calendar::new("2026-03-09T03:59:59Z".parse().unwrap(), zone);

        for hour in ["04", "05", "06"] {
            let when = instant(&format!("2026-11-01T{hour}:30:00Z"));
            assert_eq!(fall.membership(when), [true; 3]);
        }
        assert!(!spring.membership(instant("2026-03-08T04:59:59Z"))[0]);
        assert!(spring.membership(instant("2026-03-08T05:00:00Z"))[0]);
    }

    #[test]
    fn a_zone_change_can_cross_a_month_at_the_same_instant() {
        let now = "2026-05-01T01:00:00Z".parse().unwrap();
        let utc = Calendar::new(now, TimeZone::UTC);
        let local = Calendar::new(now, TimeZone::get("America/Los_Angeles").unwrap());
        let sample = instant("2026-04-30T20:00:00Z");

        assert_eq!(utc.membership(sample), [false, true, false]);
        assert_eq!(local.membership(sample), [true; 3]);
    }
}
