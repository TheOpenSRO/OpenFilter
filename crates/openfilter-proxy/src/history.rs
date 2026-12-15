//! The counters over time, so a panel can draw what happened while nobody
//! was looking: a day of them one sample a minute, and thirty days one
//! sample an hour. With a state directory both are kept across a restart;
//! the time the filter was not running is simply missing from them.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::stats::StatsSnapshot;

/// How many minutes are kept: a day of them.
pub(crate) const KEPT: usize = 24 * 60;
/// How many hours are kept: thirty days of them.
pub(crate) const HOURS_KEPT: usize = 24 * 30;
/// Minutes that close between two writes of the history to disk.
const SAVE_EVERY: u32 = 5;

/// One minute, or one hour. Of a minute the gauges (`connections`,
/// `accounts`) are as they stood when it ended; of an hour they are the most
/// any of its minutes ended with. The rest is what happened during it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// When the sample was taken, in Unix seconds.
    pub unix: u64,
    /// Connections open.
    pub connections: u32,
    /// Accounts logged in.
    pub accounts: usize,
    /// Connections let in during the minute.
    pub accepted: u64,
    /// Connections not let in.
    pub rejected: u64,
    /// Refused frames and timeouts.
    pub violations: u64,
    /// Logins the server accepted.
    pub logins: u64,
    /// Logins refused, by the server for a wrong password or by the filter.
    pub login_failures: u64,
    /// Bytes read from clients.
    pub client_bytes: u64,
    /// Bytes read from the server.
    pub server_bytes: u64,
}

/// The counters a sample is the difference of.
#[derive(Clone, Copy, Default)]
struct Totals {
    accepted: u64,
    rejected: u64,
    violations: u64,
    logins: u64,
    login_failures: u64,
    client_bytes: u64,
    server_bytes: u64,
}

impl Totals {
    fn of(s: &StatsSnapshot) -> Totals {
        Totals {
            accepted: s.accepted,
            rejected: s.rejected.values().sum(),
            violations: s.violations.values().sum(),
            logins: s.logins,
            login_failures: s.login_failures + s.login_refusals,
            client_bytes: s.client_bytes,
            server_bytes: s.server_bytes,
        }
    }
}

/// The history as it is written to disk.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Saved {
    minutes: Vec<Sample>,
    hours: Vec<Sample>,
    /// The hour that had not ended.
    hour: Option<Sample>,
}

/// The samples, oldest first.
#[derive(Default)]
pub(crate) struct History {
    samples: VecDeque<Sample>,
    /// The hours that have ended.
    hours: VecDeque<Sample>,
    /// The hour the newest minute is in.
    hour: Option<Sample>,
    last: Totals,
    minute: Option<u64>,
    /// Minutes closed since the history was last handed out to be saved.
    unsaved: u32,
}

impl History {
    /// The history a file held, without what is too old to keep at
    /// `now_unix` or claims to be from after it.
    pub fn restore(saved: Saved, now_unix: u64) -> History {
        let kept = |span: u64| move |s: &Sample| s.unix <= now_unix && now_unix - s.unix < span;
        let mut history = History {
            samples: saved
                .minutes
                .into_iter()
                .filter(kept(KEPT as u64 * 60))
                .collect(),
            hours: saved
                .hours
                .into_iter()
                .filter(kept(HOURS_KEPT as u64 * 3600))
                .collect(),
            hour: saved.hour.filter(kept(HOURS_KEPT as u64 * 3600)),
            ..History::default()
        };
        while history.samples.len() > KEPT {
            history.samples.pop_front();
        }
        while history.hours.len() > HOURS_KEPT {
            history.hours.pop_front();
        }
        history
    }

    /// What to write to disk: `Some` once a few minutes have closed since
    /// the last time (or at once, with `now`), `None` when there is nothing
    /// new enough.
    pub fn take_due(&mut self, now: bool) -> Option<Saved> {
        if self.unsaved == 0 || (!now && self.unsaved < SAVE_EVERY) {
            return None;
        }
        self.unsaved = 0;
        Some(Saved {
            minutes: self.samples.iter().cloned().collect(),
            hours: self.hours.iter().cloned().collect(),
            hour: self.hour.clone(),
        })
    }

    /// Says the last save did not reach the disk: the next one is due.
    pub fn not_saved(&mut self) {
        self.unsaved = self.unsaved.max(SAVE_EVERY);
    }

    /// Adds a closed minute to the hour it is in, closing the hour before.
    fn fold(&mut self, minute: &Sample) {
        // A sample is taken as its minute ends: the one taken on the hour
        // belongs to the hour before.
        let start = minute.unix.saturating_sub(1) / 3600 * 3600;
        if self.hour.as_ref().is_some_and(|h| h.unix != start) {
            if self.hours.len() == HOURS_KEPT {
                self.hours.pop_front();
            }
            self.hours.extend(self.hour.take());
        }
        let hour = self.hour.get_or_insert_with(|| Sample {
            unix: start,
            ..Sample::default()
        });
        hour.connections = hour.connections.max(minute.connections);
        hour.accounts = hour.accounts.max(minute.accounts);
        hour.accepted += minute.accepted;
        hour.rejected += minute.rejected;
        hour.violations += minute.violations;
        hour.logins += minute.logins;
        hour.login_failures += minute.login_failures;
        hour.client_bytes += minute.client_bytes;
        hour.server_bytes += minute.server_bytes;
    }

    /// The most recent `hours` hours, oldest first; the last is the hour
    /// that has not ended, as far as it has got.
    pub fn hours(&self, hours: usize) -> Vec<Sample> {
        let all = self.hours.len() + usize::from(self.hour.is_some());
        self.hours
            .iter()
            .chain(self.hour.iter())
            .skip(all.saturating_sub(hours))
            .cloned()
            .collect()
    }
    /// Looks at the counters at `unix`. The first look of each minute closes
    /// the minute before it as one sample; the others do nothing, so this
    /// may be called as often as is convenient.
    pub fn record(&mut self, unix: u64, stats: &StatsSnapshot) {
        let minute = unix / 60;
        match self.minute {
            None => {
                // Nothing to close yet: count from here.
                self.minute = Some(minute);
                self.last = Totals::of(stats);
                return;
            }
            Some(seen) if minute <= seen => return,
            Some(_) => {}
        }
        self.minute = Some(minute);
        let now = Totals::of(stats);
        let was = self.last;
        self.last = now;
        if self.samples.len() == KEPT {
            self.samples.pop_front();
        }
        let sample = Sample {
            unix: minute * 60,
            connections: stats.connections,
            accounts: stats.accounts,
            accepted: now.accepted.saturating_sub(was.accepted),
            rejected: now.rejected.saturating_sub(was.rejected),
            violations: now.violations.saturating_sub(was.violations),
            logins: now.logins.saturating_sub(was.logins),
            login_failures: now.login_failures.saturating_sub(was.login_failures),
            client_bytes: now.client_bytes.saturating_sub(was.client_bytes),
            server_bytes: now.server_bytes.saturating_sub(was.server_bytes),
        };
        self.fold(&sample);
        self.samples.push_back(sample);
        self.unsaved += 1;
    }

    /// The most recent `minutes` samples, oldest first.
    pub fn recent(&self, minutes: usize) -> Vec<Sample> {
        let skip = self.samples.len().saturating_sub(minutes);
        self.samples.iter().skip(skip).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::Stats;

    fn snapshot(stats: &Stats, connections: u32, accounts: usize) -> StatsSnapshot {
        stats.snapshot(connections, 0, accounts, 0)
    }

    #[test]
    fn a_minute_is_one_sample_of_what_happened_in_it() {
        let stats = Stats::new();
        let mut h = History::default();
        h.record(600, &snapshot(&stats, 0, 0));
        assert!(h.recent(10).is_empty());

        stats
            .accepted
            .fetch_add(5, std::sync::atomic::Ordering::Relaxed);
        stats.client_frame(0x0001, 40);
        stats
            .logins
            .fetch_add(2, std::sync::atomic::Ordering::Relaxed);
        // More looks inside the same minute change nothing.
        h.record(630, &snapshot(&stats, 4, 2));
        h.record(659, &snapshot(&stats, 4, 2));
        assert!(h.recent(10).is_empty());

        h.record(661, &snapshot(&stats, 3, 2));
        let got = h.recent(10);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].unix, 660);
        assert_eq!(got[0].connections, 3);
        assert_eq!(got[0].accounts, 2);
        assert_eq!(got[0].accepted, 5);
        assert_eq!(got[0].logins, 2);
        assert_eq!(got[0].client_bytes, 40);

        // The next minute counts only what is new.
        stats
            .accepted
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        stats
            .login_failures
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        stats
            .login_refusals
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        h.record(725, &snapshot(&stats, 1, 1));
        let got = h.recent(10);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].accepted, 1);
        assert_eq!(got[1].logins, 0);
        assert_eq!(got[1].login_failures, 2);
        assert_eq!(got[1].client_bytes, 0);
        // A clock that steps back adds nothing.
        h.record(100, &snapshot(&stats, 1, 1));
        assert_eq!(h.recent(10).len(), 2);
        assert_eq!(h.recent(1)[0].unix, 720);
    }

    #[test]
    fn keeps_one_day() {
        let stats = Stats::new();
        let mut h = History::default();
        for minute in 0..(KEPT as u64 + 30) {
            h.record(minute * 60, &snapshot(&stats, 0, 0));
        }
        let all = h.recent(usize::MAX);
        assert_eq!(all.len(), KEPT);
        assert_eq!(all[0].unix, 30 * 60);
        assert_eq!(all[KEPT - 1].unix, (KEPT as u64 + 29) * 60);
    }

    #[test]
    fn hours_add_up_their_minutes_and_keep_the_peak() {
        let stats = Stats::new();
        let mut h = History::default();
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        h.record(0, &snapshot(&stats, 0, 0));
        // Two hours and a half: each minute lets one connection in, and the
        // number online peaks in the middle of each hour.
        for minute in 1..=150u64 {
            stats.accepted.fetch_add(1, relaxed);
            stats.client_bytes.fetch_add(10, relaxed);
            let online = if minute % 60 == 30 { 9 } else { 2 };
            h.record(minute * 60, &snapshot(&stats, online, online as usize - 1));
        }
        let hours = h.hours(usize::MAX);
        assert_eq!(hours.len(), 3);
        assert_eq!(
            hours.iter().map(|s| s.unix).collect::<Vec<_>>(),
            [0, 3600, 7200]
        );
        // The sample taken on the hour closes the hour before it.
        assert_eq!(hours[0].accepted, 60);
        assert_eq!(hours[1].accepted, 60);
        assert_eq!(hours[1].client_bytes, 600);
        assert_eq!(hours[0].connections, 9);
        assert_eq!(hours[0].accounts, 8);
        // The hour that has not ended, as far as it has got.
        assert_eq!(hours[2].accepted, 30);
        assert_eq!(h.hours(1)[0].unix, 7200);
        assert_eq!(h.hours(2).len(), 2);
    }

    #[test]
    fn keeps_thirty_days_of_hours() {
        let stats = Stats::new();
        let mut h = History::default();
        for hour in 0..(HOURS_KEPT as u64 + 5) {
            // One look a minute would do the same; two an hour is enough to
            // close each hour.
            h.record(hour * 3600 + 60, &snapshot(&stats, 0, 0));
            h.record(hour * 3600 + 120, &snapshot(&stats, 0, 0));
        }
        let hours = h.hours(usize::MAX);
        assert_eq!(hours.len(), HOURS_KEPT + 1);
        assert_eq!(hours[HOURS_KEPT].unix, (HOURS_KEPT as u64 + 4) * 3600);
    }

    #[test]
    fn is_saved_every_few_minutes_and_restored_without_what_is_too_old() {
        let stats = Stats::new();
        let mut h = History::default();
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        let start = 40 * 86_400;
        h.record(start, &snapshot(&stats, 0, 0));
        assert!(h.take_due(true).is_none(), "nothing to save yet");
        for minute in 1..=4u64 {
            stats.accepted.fetch_add(2, relaxed);
            h.record(start + minute * 60, &snapshot(&stats, 3, 1));
        }
        assert!(h.take_due(false).is_none(), "not due yet");
        h.record(start + 300, &snapshot(&stats, 3, 1));
        let saved = h.take_due(false).expect("due after five minutes");
        assert!(h.take_due(false).is_none());
        assert!(h.take_due(true).is_none());
        // A write that failed is due again.
        h.not_saved();
        assert!(h.take_due(false).is_some());
        // Stopping saves whatever there is.
        h.record(start + 360, &snapshot(&stats, 3, 1));
        assert!(h.take_due(true).is_some());

        // Through the file and back.
        let text = serde_json::to_string(&saved).unwrap();
        let back = History::restore(serde_json::from_str(&text).unwrap(), start + 400);
        assert_eq!(back.recent(usize::MAX), h.recent(usize::MAX)[..5].to_vec());
        assert_eq!(back.hours(usize::MAX)[0].accepted, 8);
        // After a restart the counters start again from nothing: the first
        // look only sets where to count from, and the next minute is whole.
        let fresh = Stats::new();
        let mut back = back;
        back.record(start + 400, &snapshot(&fresh, 0, 0));
        fresh.accepted.fetch_add(7, relaxed);
        back.record(start + 460, &snapshot(&fresh, 1, 0));
        let all = back.recent(usize::MAX);
        assert_eq!(all.len(), 6);
        assert_eq!(all[5].accepted, 7);
        assert_eq!(back.hours(usize::MAX)[0].accepted, 15);

        // A day later the minutes are too old and the hour is not; a file
        // from the future is not believed.
        let saved = || serde_json::from_str::<Saved>(&text).unwrap();
        let later = History::restore(saved(), start + 2 * 86_400);
        assert!(later.recent(usize::MAX).is_empty());
        assert_eq!(later.hours(usize::MAX).len(), 1);
        let much_later = History::restore(saved(), start + 31 * 86_400);
        assert!(much_later.hours(usize::MAX).is_empty());
        let earlier = History::restore(saved(), start - 86_400);
        assert!(earlier.recent(usize::MAX).is_empty());
        assert!(earlier.hours(usize::MAX).is_empty());
    }
}
