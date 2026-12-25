//! When a schedule is due.

use chrono::{
    DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timing {
    pub on: On,
    /// Such as `07:30`.
    pub time: String,
    pub time_zone: String,
}

#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "every", rename_all = "snake_case", deny_unknown_fields)]
pub enum On {
    Day,
    /// 1 is Monday and 7 is Sunday.
    Week {
        days: Vec<u32>,
    },
    /// The last day of a month that has no such day.
    Month {
        day: u32,
    },
}

impl Timing {
    /// The first moment after `now`.
    pub fn next_after(&self, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
        let zone: Tz = self
            .time_zone
            .parse()
            .map_err(|_| format!("\"{}\" is not a time zone", self.time_zone))?;
        let time = NaiveTime::parse_from_str(&self.time, "%H:%M")
            .map_err(|_| format!("\"{}\" is not a time such as 07:30", self.time))?;
        match &self.on {
            On::Day => {}
            On::Week { days } if days.is_empty() => return Err("choose at least one day".into()),
            On::Week { days } if days.iter().all(|d| (1..=7).contains(d)) => {}
            On::Month { day } if (1..=31).contains(day) => {}
            On::Week { .. } | On::Month { .. } => return Err("there is no such day".into()),
        }
        let today = now.with_timezone(&zone).date_naive();
        (0..70)
            .filter_map(|ahead| today.checked_add_days(Days::new(ahead)))
            .filter(|date| self.on.matches(*date))
            .filter_map(|date| at(zone, date, time))
            .find(|moment| *moment > now)
            .ok_or_else(|| "this never comes round".into())
    }
}

impl On {
    fn matches(&self, date: NaiveDate) -> bool {
        match self {
            On::Day => true,
            On::Week { days } => days.contains(&date.weekday().number_from_monday()),
            On::Month { day } => {
                let is_last = date.succ_opt().is_none_or(|next| next.day() == 1);
                date.day() == *day || (is_last && date.day() < *day)
            }
        }
    }
}

/// A time that the clocks skip moves to when they go on. One that comes twice counts once.
fn at(zone: Tz, date: NaiveDate, time: NaiveTime) -> Option<DateTime<Utc>> {
    let wanted = date.and_time(time);
    (0..=8).find_map(|quarters| {
        match zone.from_local_datetime(&(wanted + TimeDelta::minutes(15 * quarters))) {
            LocalResult::Single(moment) | LocalResult::Ambiguous(moment, _) => {
                Some(moment.with_timezone(&Utc))
            }
            LocalResult::None => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(on: On, time: &str, zone: &str, now: &str) -> String {
        let timing = Timing { on, time: time.into(), time_zone: zone.into() };
        let next = timing.next_after(now.parse().unwrap()).unwrap();
        next.format("%Y-%m-%dT%H:%MZ").to_string()
    }

    #[test]
    fn days_weeks_and_months() {
        let day = || On::Day;
        assert_eq!(next(day(), "07:30", "UTC", "2026-03-05T07:29:59Z"), "2026-03-05T07:30Z");
        // The exact moment has already been used.
        assert_eq!(next(day(), "07:30", "UTC", "2026-03-05T07:30:00Z"), "2026-03-06T07:30Z");
        // It is already the next day in Chennai.
        let kolkata = next(day(), "07:30", "Asia/Kolkata", "2026-03-05T20:00:00Z");
        assert_eq!(kolkata, "2026-03-06T02:00Z");
        let week = || On::Week { days: vec![1, 5] };
        assert_eq!(next(week(), "08:00", "UTC", "2026-03-05T09:00:00Z"), "2026-03-06T08:00Z");
        assert_eq!(next(week(), "08:00", "UTC", "2026-03-06T09:00:00Z"), "2026-03-09T08:00Z");
        let last = || On::Month { day: 31 };
        assert_eq!(next(last(), "08:00", "UTC", "2026-01-31T09:00:00Z"), "2026-02-28T08:00Z");
        assert_eq!(next(last(), "08:00", "UTC", "2028-02-01T09:00:00Z"), "2028-02-29T08:00Z");
        assert_eq!(next(last(), "08:00", "UTC", "2026-04-30T07:00:00Z"), "2026-04-30T08:00Z");
        let thirtieth = On::Month { day: 30 };
        assert_eq!(next(thirtieth, "08:00", "UTC", "2026-03-30T09:00:00Z"), "2026-04-30T08:00Z");
    }

    #[test]
    fn clock_changes() {
        // Berlin skips from 02:00 to 03:00 on March 29, 2026.
        let berlin = |now| next(On::Day, "02:30", "Europe/Berlin", now);
        assert_eq!(berlin("2026-03-28T12:00:00Z"), "2026-03-29T01:00Z");
        assert_eq!(berlin("2026-03-29T01:00:00Z"), "2026-03-30T00:30Z");
        // On October 25 the hour from 02:00 comes twice, and only the first one counts.
        assert_eq!(berlin("2026-10-24T12:00:00Z"), "2026-10-25T00:30Z");
        assert_eq!(berlin("2026-10-25T00:30:00Z"), "2026-10-26T01:30Z");
        // The hour on the wall stays the same all year.
        let morning = |now| next(On::Day, "07:00", "Europe/Berlin", now);
        assert_eq!(morning("2026-01-01T12:00:00Z"), "2026-01-02T06:00Z");
        assert_eq!(morning("2026-07-01T12:00:00Z"), "2026-07-02T05:00Z");
    }

    #[test]
    fn mistakes_are_named() {
        let now = Utc::now();
        for (on, time, zone, message) in [
            (On::Day, "25:00", "UTC", "not a time"),
            (On::Day, "07:00", "Mars/Base", "not a time zone"),
            (On::Week { days: vec![] }, "07:00", "UTC", "at least one day"),
            (On::Week { days: vec![0] }, "07:00", "UTC", "no such day"),
            (On::Month { day: 32 }, "07:00", "UTC", "no such day"),
        ] {
            let timing = Timing { on, time: time.into(), time_zone: zone.into() };
            let error = timing.next_after(now).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }
}
