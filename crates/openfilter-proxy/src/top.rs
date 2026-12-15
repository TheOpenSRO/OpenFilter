//! The addresses the filter has had the most trouble with lately: how often
//! each was turned away at the door, had a frame refused or a timeout, or
//! got a login wrong. It answers "who is this?" when the refusals on the
//! overview climb. Kept in memory only: a restart starts it again.

use std::collections::HashMap;
use std::net::IpAddr;

use serde::Serialize;

/// The most addresses remembered at once.
pub(crate) const MAX_ADDRESSES: usize = 4_096;
/// Seconds an address is remembered after it was last counted: a day.
pub(crate) const FORGET_AFTER_SECS: u64 = 86_400;
/// Seconds between two clear-outs made because the table is full.
const CLEAR_OUT_EVERY_SECS: u64 = 10;

/// What is counted against an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// A connection not let in.
    Rejected,
    /// A refused frame or a timeout.
    Violation,
    /// A login the server or the filter refused.
    LoginFailure,
}

/// One address and what was counted against it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Troubled {
    /// The address.
    pub ip: IpAddr,
    /// Connections not let in.
    pub rejected: u64,
    /// Refused frames and timeouts.
    pub violations: u64,
    /// Logins refused: a wrong password, or a rule of the filter's.
    pub login_failures: u64,
    /// All three together.
    pub total: u64,
    /// When it was first counted, in Unix seconds.
    pub first_unix: u64,
    /// When it was last counted.
    pub last_unix: u64,
}

#[derive(Clone, Copy, Default)]
struct Counts {
    rejected: u64,
    violations: u64,
    login_failures: u64,
    first_unix: u64,
    last_unix: u64,
}

/// The table. It never holds more than [`MAX_ADDRESSES`]: when it is full,
/// the addresses not counted in the last hour are forgotten, and if that
/// makes no room a new address is not entered until it does (DECIDED: under
/// a flood from very many addresses the table says who was first, not who
/// is worst, and costs nothing more per connection).
#[derive(Default)]
pub(crate) struct Troubles {
    by_ip: HashMap<IpAddr, Counts>,
    cleared_unix: u64,
}

impl Troubles {
    /// Counts one against `ip` at `now_unix`.
    pub fn count(&mut self, ip: IpAddr, what: Trouble, now_unix: u64) {
        if !self.by_ip.contains_key(&ip) && self.by_ip.len() >= MAX_ADDRESSES {
            if now_unix.saturating_sub(self.cleared_unix) < CLEAR_OUT_EVERY_SECS {
                return;
            }
            self.cleared_unix = now_unix;
            self.by_ip
                .retain(|_, c| now_unix.saturating_sub(c.last_unix) < 3600);
            if self.by_ip.len() >= MAX_ADDRESSES {
                return;
            }
        }
        let counts = self.by_ip.entry(ip).or_insert(Counts {
            first_unix: now_unix,
            ..Counts::default()
        });
        counts.last_unix = now_unix;
        match what {
            Trouble::Rejected => counts.rejected += 1,
            Trouble::Violation => counts.violations += 1,
            Trouble::LoginFailure => counts.login_failures += 1,
        }
    }

    /// Forgets the addresses not counted for a day.
    pub fn sweep(&mut self, now_unix: u64) {
        self.by_ip
            .retain(|_, c| now_unix.saturating_sub(c.last_unix) < FORGET_AFTER_SECS);
    }

    /// The `limit` addresses with the most counted against them, the worst
    /// first.
    pub fn worst(&self, limit: usize) -> Vec<Troubled> {
        let mut all: Vec<Troubled> = self
            .by_ip
            .iter()
            .map(|(ip, c)| Troubled {
                ip: *ip,
                rejected: c.rejected,
                violations: c.violations,
                login_failures: c.login_failures,
                total: c.rejected + c.violations + c.login_failures,
                first_unix: c.first_unix,
                last_unix: c.last_unix,
            })
            .collect();
        all.sort_by(|a, b| {
            b.total
                .cmp(&a.total)
                .then_with(|| b.last_unix.cmp(&a.last_unix))
                .then_with(|| a.ip.cmp(&b.ip))
        });
        all.truncate(limit);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip(n: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0xC633_6400 + n))
    }

    #[test]
    fn lists_the_worst_first_and_forgets_after_a_day() {
        let mut t = Troubles::default();
        for _ in 0..5 {
            t.count(ip(1), Trouble::Rejected, 100);
        }
        t.count(ip(1), Trouble::LoginFailure, 160);
        t.count(ip(2), Trouble::Violation, 200);
        t.count(ip(3), Trouble::Violation, 150);
        let worst = t.worst(10);
        assert_eq!(
            worst.iter().map(|w| w.ip).collect::<Vec<_>>(),
            [ip(1), ip(2), ip(3)]
        );
        assert_eq!(worst[0].rejected, 5);
        assert_eq!(worst[0].login_failures, 1);
        assert_eq!(worst[0].total, 6);
        assert_eq!(worst[0].first_unix, 100);
        assert_eq!(worst[0].last_unix, 160);
        assert_eq!(t.worst(1).len(), 1);

        t.sweep(150 + FORGET_AFTER_SECS);
        assert_eq!(
            t.worst(10).iter().map(|w| w.ip).collect::<Vec<_>>(),
            [ip(1), ip(2)]
        );
        t.sweep(10 * FORGET_AFTER_SECS);
        assert!(t.worst(10).is_empty());
    }

    #[test]
    fn never_holds_more_than_its_limit() {
        let mut t = Troubles::default();
        let n = MAX_ADDRESSES as u32;
        for i in 0..n {
            t.count(ip(i), Trouble::Rejected, 1_000);
        }
        // Full of addresses seen just now: a new one is not entered, one
        // already there is still counted.
        t.count(ip(n), Trouble::Rejected, 1_005);
        t.count(ip(0), Trouble::Rejected, 1_005);
        assert_eq!(t.by_ip.len(), MAX_ADDRESSES);
        assert!(!t.by_ip.contains_key(&ip(n)));
        assert_eq!(t.worst(1)[0].ip, ip(0));
        // An hour on, the stale ones make room.
        t.count(ip(n), Trouble::Rejected, 1_000 + 3_600);
        assert_eq!(t.by_ip.len(), 2);
        assert!(t.by_ip.contains_key(&ip(n)));
        assert!(t.by_ip.contains_key(&ip(0)));
    }
}
