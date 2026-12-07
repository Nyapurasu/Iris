//! Recurrence and catch-up for filename index scans. File notifications are independent.

use jiff::civil::{Date, Weekday};
use std::time::{Duration, SystemTime};

/// User-selected scan cadence. Calendar hours are local to the machine running Iris.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanSchedule {
    /// A one-off repair or explicit update can still run.
    #[default]
    Never,
    /// Every day, or every occurrence of a particular weekday, at the chosen hour.
    Calendar {
        /// None means every day.
        weekday: Option<Weekday>,
        /// Hour of the day, from 0 through 23.
        hour: u8,
    },
    /// Time since the last successful scan.
    Interval(Duration),
}

/// Independent file notification and disk scan settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatePolicy {
    /// Follow the file watcher or NTFS change journal.
    pub realtime: bool,
    /// Schedule for disk scans.
    pub schedule: ScanSchedule,
    /// Run one scan when a scheduled time was missed.
    pub catch_up: bool,
}

impl Default for UpdatePolicy {
    fn default() -> Self {
        Self {
            realtime: true,
            schedule: ScanSchedule::Never,
            catch_up: true,
        }
    }
}

impl UpdatePolicy {
    /// Whether this policy needs a watcher or journal follower.
    pub const fn listens(self) -> bool {
        self.realtime
    }
}

impl ScanSchedule {
    fn next_after(
        self,
        after: SystemTime,
        local_date: impl Fn(SystemTime) -> Option<Date>,
        local_hour: impl Fn(Date, u8) -> Option<SystemTime>,
    ) -> Option<SystemTime> {
        match self {
            Self::Never => None,
            Self::Interval(interval) => after.checked_add(interval.max(Duration::from_secs(1))),
            Self::Calendar { weekday, hour } => {
                let mut day = local_date(after)?;
                // A full week plus the current day, including the case where today's slot passed.
                for _ in 0..8 {
                    if weekday.is_none_or(|weekday| day.weekday() == weekday)
                        && let Some(when) = local_hour(day, hour.min(23))
                        && when > after
                    {
                        return Some(when);
                    }
                    day = day.tomorrow().ok()?;
                }
                None
            }
        }
    }

    fn next(self, after: SystemTime) -> Option<SystemTime> {
        self.next_after(after, local::date, local::hour)
    }
}

/// The clock that omits time spent asleep, where provided by the platform.
#[cfg(windows)]
pub(super) fn awake_time() -> Option<Duration> {
    let mut ticks = 0_u64;
    // SAFETY: the output pointer is valid for one u64.
    let ok = unsafe {
        windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&raw mut ticks)
    };
    ok.as_bool()
        .then(|| Duration::from_nanos(ticks.saturating_mul(100)))
}

#[cfg(not(windows))]
pub(super) fn awake_time() -> Option<Duration> {
    None
}

pub(super) struct ScanClock {
    policy: UpdatePolicy,
    anchor: SystemTime,
    last_scan: Option<SystemTime>,
    last_poll: SystemTime,
    next: Option<SystemTime>,
}

impl ScanClock {
    pub(super) fn new(
        policy: UpdatePolicy,
        now: SystemTime,
        last_scan: Option<SystemTime>,
        changed: bool,
    ) -> Self {
        let anchor = last_scan
            .filter(|&last| !changed && last <= now)
            .unwrap_or(now);
        let next = policy.schedule.next(anchor);
        let mut clock = Self {
            policy,
            anchor,
            last_scan,
            last_poll: now,
            next,
        };
        // At startup, an already elapsed slot is missed. A reconfigured schedule takes effect
        // from now and does not apply retroactively.
        if !policy.catch_up && next.is_some_and(|next| next < now) {
            clock.advance(now);
        }
        clock
    }

    fn advance(&mut self, now: SystemTime) {
        self.anchor = now;
        self.next = self.policy.schedule.next(now);
    }

    /// Leave a due slot pending while busy. A scan in progress can satisfy it by publishing
    /// its completion first. Missed slots are collapsed into one update.
    pub(super) fn poll(
        &mut self,
        now: SystemTime,
        last_scan: Option<SystemTime>,
        gap: Duration,
        ready: bool,
    ) -> bool {
        if self.last_scan != last_scan {
            self.last_scan = last_scan;
            self.advance(last_scan.filter(|last| *last <= now).unwrap_or(now));
        } else if now < self.last_poll {
            self.advance(now);
        } else if matches!(self.policy.schedule, ScanSchedule::Calendar { .. }) {
            // Re-evaluate wall-clock schedules on the worker so a time-zone change takes effect.
            self.next = self.policy.schedule.next(self.anchor);
        }
        let missed = now
            .duration_since(self.last_poll)
            .is_ok_and(|elapsed| elapsed > gap)
            && self.next.is_some_and(|next| next < now);
        self.last_poll = now;
        if missed && !self.policy.catch_up {
            self.advance(now);
            return false;
        }
        if ready && self.next.is_some_and(|next| next <= now) {
            self.advance(now);
            return true;
        }
        false
    }
}

#[cfg(windows)]
mod local {
    use super::{Date, SystemTime};
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
        TzSpecificLocalTimeToSystemTimeEx,
    };

    pub(super) fn date(when: SystemTime) -> Option<Date> {
        let ticks = crate::time::filetime_from_system_time(when)?;
        let file = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut utc = SYSTEMTIME::default();
        // SAFETY: the FILETIME input is initialized and the UTC output is writable.
        unsafe { FileTimeToSystemTime(&raw const file, &raw mut utc) }.ok()?;
        let local = local_clock(utc)?;
        Date::new(
            local.wYear.try_into().ok()?,
            local.wMonth.try_into().ok()?,
            local.wDay.try_into().ok()?,
        )
        .ok()
    }

    fn local_clock(utc: SYSTEMTIME) -> Option<SYSTEMTIME> {
        let mut local = SYSTEMTIME::default();
        // SAFETY: UTC input and writable local output. NULL selects the system time zone.
        unsafe { SystemTimeToTzSpecificLocalTimeEx(None, &raw const utc, &raw mut local) }.ok()?;
        Some(local)
    }

    pub(super) fn hour(day: Date, hour: u8) -> Option<SystemTime> {
        // Move a nonexistent spring-forward slot to the first available hour that day.
        (hour..24).find_map(|hour| exact_hour(day, hour))
    }

    fn exact_hour(day: Date, hour: u8) -> Option<SystemTime> {
        let local = SYSTEMTIME {
            wYear: day.year().try_into().ok()?,
            wMonth: day.month().try_into().ok()?,
            wDay: day.day().try_into().ok()?,
            wHour: u16::from(hour),
            ..SYSTEMTIME::default()
        };
        let mut utc = SYSTEMTIME::default();
        // SAFETY: local input and writable UTC output. NULL selects the system time zone.
        unsafe { TzSpecificLocalTimeToSystemTimeEx(None, &raw const local, &raw mut utc) }.ok()?;
        let actual = local_clock(utc)?;
        if (actual.wYear, actual.wMonth, actual.wDay, actual.wHour)
            != (local.wYear, local.wMonth, local.wDay, local.wHour)
        {
            return None;
        }
        let mut file = FILETIME::default();
        // SAFETY: UTC input and writable FILETIME output.
        unsafe { SystemTimeToFileTime(&raw const utc, &raw mut file) }.ok()?;
        crate::time::system_time_from_filetime(
            (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime),
        )
    }
}

#[cfg(not(windows))]
mod local {
    use super::{Date, SystemTime};
    use jiff::{Timestamp, tz::TimeZone};

    pub(super) fn date(at: SystemTime) -> Option<Date> {
        Some(
            Timestamp::try_from(at)
                .ok()?
                .to_zoned(TimeZone::system())
                .date(),
        )
    }

    pub(super) fn hour(day: Date, hour: u8) -> Option<SystemTime> {
        let zoned = day
            .at(hour.try_into().ok()?, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .ok()?;
        Some(zoned.timestamp().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::{Timestamp, tz::TimeZone};

    fn at(text: &str) -> SystemTime {
        text.parse::<Timestamp>().unwrap().into()
    }

    fn calendar(weekday: Option<Weekday>) -> ScanSchedule {
        ScanSchedule::Calendar { weekday, hour: 3 }
    }

    fn next(schedule: ScanSchedule, when: &str) -> Option<SystemTime> {
        schedule.next_after(
            at(when),
            |when| {
                Some(
                    Timestamp::try_from(when)
                        .ok()?
                        .to_zoned(TimeZone::UTC)
                        .date(),
                )
            },
            |day, hour| {
                let local = day
                    .at(hour.try_into().ok()?, 0, 0, 0)
                    .to_zoned(TimeZone::UTC)
                    .ok()?;
                Some(local.timestamp().into())
            },
        )
    }

    #[test]
    fn calendar_and_interval_next_occurrences() {
        assert_eq!(
            next(calendar(None), "2028-02-28T23:59:00Z"),
            Some(at("2028-02-29T03:00:00Z"))
        );
        assert_eq!(
            next(calendar(None), "2028-02-29T03:00:00Z"),
            Some(at("2028-03-01T03:00:00Z"))
        );
        assert_eq!(
            next(calendar(None), "2026-12-31T06:00:00Z"),
            Some(at("2027-01-01T03:00:00Z"))
        );
        let sunday = calendar(Some(Weekday::Sunday));
        assert_eq!(
            next(sunday, "2026-12-06T02:00:00Z"),
            Some(at("2026-12-06T03:00:00Z"))
        );
        assert_eq!(
            next(sunday, "2026-12-06T03:00:00Z"),
            Some(at("2026-12-13T03:00:00Z"))
        );
        assert_eq!(
            next(
                ScanSchedule::Interval(Duration::from_mins(30)),
                "2026-12-31T23:45:00Z"
            ),
            Some(at("2027-01-01T00:15:00Z"))
        );
        assert_eq!(next(ScanSchedule::Never, "2026-12-31T23:45:00Z"), None);
    }

    #[test]
    fn catch_up_once_after_startup_or_resume_and_leave_busy_slots_pending() {
        let start = at("2026-12-06T00:00:00Z");
        let wake = start + Duration::from_hours(9);
        let gap = Duration::from_secs(60);
        let scheme = |catch_up| UpdatePolicy {
            realtime: true,
            schedule: ScanSchedule::Interval(Duration::from_hours(1)),
            catch_up,
        };
        for catch_up in [false, true] {
            let mut startup = ScanClock::new(scheme(catch_up), wake, Some(start), false);
            assert!(!startup.poll(wake, Some(start), gap, false));
            assert_eq!(startup.poll(wake, Some(start), gap, true), catch_up);
            assert!(!startup.poll(wake, Some(start), gap, true));
            let mut resume = ScanClock::new(scheme(catch_up), start, Some(start), false);
            assert_eq!(resume.poll(wake, Some(start), gap, true), catch_up);
            assert!(!resume.poll(wake, Some(start), gap, true));
            let normal = wake + Duration::from_hours(1);
            assert!(!resume.poll(normal - Duration::from_secs(20), Some(start), gap, false));
            // The earlier poll represented another suspension. This is a separate ordinary slot.
            let mut normal_clock = ScanClock::new(
                scheme(catch_up),
                normal - Duration::from_secs(20),
                Some(wake),
                false,
            );
            assert!(!normal_clock.poll(normal, Some(wake), gap, false));
            assert!(normal_clock.poll(normal, Some(wake), gap, true));
            assert!(!normal_clock.poll(normal, Some(normal), gap, true));
        }
        let mut changed = ScanClock::new(scheme(true), wake, Some(start), true);
        assert!(!changed.poll(wake, Some(start), gap, true));
    }
}
