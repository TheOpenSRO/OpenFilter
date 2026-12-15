//! A day of the counters, one sample a minute, so a panel can draw what
//! happened while nobody was looking. It is kept in memory only: a restart
//! starts it again.

use std::collections::VecDeque;

use serde::Serialize;

use crate::stats::StatsSnapshot;

/// How many samples are kept: one a minute for a day.
pub(crate) const KEPT: usize = 24 * 60;

/// One minute. The gauges are as they stood when the minute ended; the rest
/// is what happened during it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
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

/// The samples, oldest first.
#[derive(Default)]
pub(crate) struct History {
    samples: VecDeque<Sample>,
    last: Totals,
    minute: Option<u64>,
}

impl History {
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
        self.samples.push_back(Sample {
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
        });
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
}
