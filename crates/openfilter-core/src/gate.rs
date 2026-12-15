//! The gate: whether a connection is let in at all.

use std::collections::HashMap;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::bucket::{Rate, TokenBucket};
use crate::net::{any_contains, canonical, Cidr, CidrSet};

/// The gate's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct GateConfig {
    /// The most connections open at once, all addresses together.
    pub max_connections: u32,
    /// The most connections open at once from one address (0: no limit).
    pub max_per_ip: u32,
    /// Addresses many players share (a net cafe, a school, a carrier's
    /// gateway): held to `shared_max_per_ip` instead of `max_per_ip`.
    pub shared: Vec<Cidr>,
    /// The most connections open at once from one shared address (0: no
    /// limit).
    pub shared_max_per_ip: u32,
    /// How often one address may open a connection.
    pub connect_rate: Option<Rate>,
    /// Addresses the per-address limits, the connect rate, the deny list and
    /// bans do not apply to: the operator's own, a monitoring host. They
    /// still count toward `max_connections`.
    pub allow: Vec<Cidr>,
    /// Addresses that are never let in.
    pub deny: Vec<Cidr>,
    /// More addresses that are never let in: the operator's block lists,
    /// which may be long.
    pub deny_lists: CidrSet,
}

impl Default for GateConfig {
    fn default() -> Self {
        GateConfig {
            max_connections: 10_000,
            max_per_ip: 0,
            shared: Vec::new(),
            shared_max_per_ip: 0,
            connect_rate: None,
            allow: Vec::new(),
            deny: Vec::new(),
            deny_lists: CidrSet::default(),
        }
    }
}

impl GateConfig {
    /// Why these settings cannot be used (`Ok` when they can).
    pub fn validate(&self) -> Result<(), String> {
        if self.max_connections == 0 {
            return Err("max_connections must be at least 1".to_string());
        }
        // Everybody shared is a typing error: it would lift the limits.
        if self.shared.iter().any(|c| c.prefix() == 0) {
            return Err("shared: a /0 range is every address".to_string());
        }
        if let Some(rate) = &self.connect_rate {
            rate.validate().map_err(|e| format!("connect rate: {e}"))?;
        }
        Ok(())
    }
}

/// One ban: an address or a range that is not let in, until it expires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ban {
    /// Who is banned.
    pub target: Cidr,
    /// Why, as the operator or the rule wrote it.
    pub reason: String,
    /// Who placed it: an operator's token name, or `auto` for a rule.
    pub by: String,
    /// When it was placed, in Unix seconds.
    pub created_unix: u64,
    /// When it ends, in Unix seconds (`None`: until lifted).
    pub expires_unix: Option<u64>,
}

impl Ban {
    /// Whether the ban has run out at `now_unix`.
    pub fn expired(&self, now_unix: u64) -> bool {
        self.expires_unix.is_some_and(|t| now_unix >= t)
    }
}

/// Why a connection was not let in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reject {
    /// The address is on the deny list.
    Denied,
    /// The address is banned.
    Banned,
    /// `max_connections` are already open.
    Full,
    /// The address already has `max_per_ip` connections open.
    TooManyFromAddress,
    /// The address is opening connections faster than the connect rate.
    ConnectRate,
}

impl Reject {
    /// The reason's name as events and counters spell it.
    pub fn as_str(&self) -> &'static str {
        match self {
            Reject::Denied => "denied",
            Reject::Banned => "banned",
            Reject::Full => "full",
            Reject::TooManyFromAddress => "too_many_from_address",
            Reject::ConnectRate => "connect_rate",
        }
    }

    /// Every reason, for counters.
    pub const ALL: [Reject; 5] = [
        Reject::Denied,
        Reject::Banned,
        Reject::Full,
        Reject::TooManyFromAddress,
        Reject::ConnectRate,
    ];
}

/// Decides admissions and keeps what they depend on: the open connections
/// per address, the connect-rate buckets and the bans.
#[derive(Debug)]
pub struct Gatekeeper {
    cfg: GateConfig,
    total: u32,
    per_ip: HashMap<IpAddr, u32>,
    connect: HashMap<IpAddr, TokenBucket>,
    bans: HashMap<Cidr, Ban>,
    /// How many of `bans` are ranges: a lookup scans them only when there
    /// are some.
    range_bans: usize,
}

impl Gatekeeper {
    /// A gate with no connections and no bans.
    pub fn new(cfg: GateConfig) -> Self {
        Gatekeeper {
            cfg,
            total: 0,
            per_ip: HashMap::new(),
            connect: HashMap::new(),
            bans: HashMap::new(),
            range_bans: 0,
        }
    }

    /// Replaces the settings (a reload). Open connections stay open.
    pub fn set_config(&mut self, cfg: GateConfig) {
        if cfg.connect_rate.is_none() {
            self.connect.clear();
        }
        self.cfg = cfg;
    }

    /// The settings in force.
    pub fn config(&self) -> &GateConfig {
        &self.cfg
    }

    /// Lets a connection from `ip` in, or says why not. A connection let in
    /// is counted until [`Gatekeeper::release`] is called for it.
    pub fn admit(&mut self, ip: IpAddr, now_ms: u64, now_unix: u64) -> Result<(), Reject> {
        let ip = canonical(ip);
        let trusted = any_contains(&self.cfg.allow, ip);
        if !trusted {
            if any_contains(&self.cfg.deny, ip) || self.cfg.deny_lists.contains(ip) {
                return Err(Reject::Denied);
            }
            if self.ban_for(ip, now_unix).is_some() {
                return Err(Reject::Banned);
            }
        }
        if self.total >= self.cfg.max_connections {
            return Err(Reject::Full);
        }
        if !trusted {
            let open = self.per_ip.get(&ip).copied().unwrap_or(0);
            let limit = if any_contains(&self.cfg.shared, ip) {
                self.cfg.shared_max_per_ip
            } else {
                self.cfg.max_per_ip
            };
            if limit > 0 && open >= limit {
                return Err(Reject::TooManyFromAddress);
            }
            // Last, so that an attempt refused for another reason spends
            // nothing: the rate is about connections the filter would open.
            if let Some(rate) = &self.cfg.connect_rate {
                let bucket = self
                    .connect
                    .entry(ip)
                    .or_insert_with(|| TokenBucket::new(rate, now_ms));
                if !bucket.try_take(rate, now_ms, 1.0) {
                    return Err(Reject::ConnectRate);
                }
            }
        }
        self.total += 1;
        *self.per_ip.entry(ip).or_insert(0) += 1;
        Ok(())
    }

    /// A connection that was let in has closed.
    pub fn release(&mut self, ip: IpAddr) {
        let ip = canonical(ip);
        if let Some(open) = self.per_ip.get_mut(&ip) {
            *open -= 1;
            if *open == 0 {
                self.per_ip.remove(&ip);
            }
            self.total = self.total.saturating_sub(1);
        }
    }

    /// Connections open now.
    pub fn connections(&self) -> u32 {
        self.total
    }

    /// Connections open now from `ip`.
    pub fn connections_from(&self, ip: IpAddr) -> u32 {
        self.per_ip.get(&canonical(ip)).copied().unwrap_or(0)
    }

    /// Addresses with at least one connection open.
    pub fn addresses(&self) -> usize {
        self.per_ip.len()
    }

    /// The ban that holds `ip` at `now_unix`, if one does.
    pub fn ban_for(&self, ip: IpAddr, now_unix: u64) -> Option<&Ban> {
        let ip = canonical(ip);
        if let Some(ban) = self.bans.get(&Cidr::host(ip)) {
            if !ban.expired(now_unix) {
                return Some(ban);
            }
        }
        if self.range_bans > 0 {
            return self
                .bans
                .values()
                .find(|b| !b.target.is_host() && !b.expired(now_unix) && b.target.contains(ip));
        }
        None
    }

    /// Places a ban, replacing one on the same target. Returns the ban it
    /// replaced.
    pub fn ban(&mut self, ban: Ban) -> Option<Ban> {
        let is_range = !ban.target.is_host();
        let old = self.bans.insert(ban.target, ban);
        if old.is_none() && is_range {
            self.range_bans += 1;
        }
        old
    }

    /// Lifts the ban on exactly `target`. Returns it if there was one.
    pub fn unban(&mut self, target: &Cidr) -> Option<Ban> {
        let old = self.bans.remove(target);
        if old.is_some() && !target.is_host() {
            self.range_bans -= 1;
        }
        old
    }

    /// Every ban that still holds at `now_unix`, oldest first.
    pub fn bans(&self, now_unix: u64) -> Vec<Ban> {
        let mut out: Vec<Ban> = self
            .bans
            .values()
            .filter(|b| !b.expired(now_unix))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.created_unix
                .cmp(&b.created_unix)
                .then_with(|| a.target.to_string().cmp(&b.target.to_string()))
        });
        out
    }

    /// Housekeeping, to be called now and then: forgets the bans that have
    /// run out (they are returned) and the connect-rate buckets that are full
    /// again.
    pub fn sweep(&mut self, now_ms: u64, now_unix: u64) -> Vec<Ban> {
        let expired: Vec<Cidr> = self
            .bans
            .values()
            .filter(|b| b.expired(now_unix))
            .map(|b| b.target)
            .collect();
        let mut gone = Vec::with_capacity(expired.len());
        for target in expired {
            if let Some(ban) = self.unban(&target) {
                gone.push(ban);
            }
        }
        match self.cfg.connect_rate {
            Some(rate) => self
                .connect
                .retain(|_, bucket| !bucket.is_full(&rate, now_ms)),
            None => self.connect.clear(),
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn ban(target: &str, expires_unix: Option<u64>) -> Ban {
        Ban {
            target: target.parse().unwrap(),
            reason: "test".into(),
            by: "admin".into(),
            created_unix: 100,
            expires_unix,
        }
    }

    #[test]
    fn a_block_list_keeps_its_addresses_out_but_not_the_trusted() {
        let mut g = Gatekeeper::new(GateConfig {
            allow: vec!["203.0.113.9".parse().unwrap()],
            deny_lists: CidrSet::new(&["203.0.113.0/24".parse().unwrap()]),
            ..GateConfig::default()
        });
        assert_eq!(g.admit(ip("203.0.113.1"), 0, 0), Err(Reject::Denied));
        assert_eq!(g.admit(ip("::ffff:203.0.113.1"), 0, 0), Err(Reject::Denied));
        assert_eq!(g.admit(ip("203.0.113.9"), 0, 0), Ok(()));
        assert_eq!(g.admit(ip("203.0.114.1"), 0, 0), Ok(()));
    }

    #[test]
    fn a_shared_address_has_its_own_limit() {
        let mut g = Gatekeeper::new(GateConfig {
            max_per_ip: 1,
            shared: vec!["198.51.100.0/28".parse().unwrap()],
            shared_max_per_ip: 3,
            ..GateConfig::default()
        });
        for _ in 0..3 {
            assert_eq!(g.admit(ip("198.51.100.7"), 0, 0), Ok(()));
        }
        assert_eq!(
            g.admit(ip("198.51.100.7"), 0, 0),
            Err(Reject::TooManyFromAddress)
        );
        // Counted per address, not for the whole range.
        assert_eq!(g.admit(ip("198.51.100.8"), 0, 0), Ok(()));
        assert_eq!(g.admit(ip("203.0.113.1"), 0, 0), Ok(()));
        assert_eq!(
            g.admit(ip("203.0.113.1"), 0, 0),
            Err(Reject::TooManyFromAddress)
        );
        // 0 is no limit for the shared, whatever the others' is.
        g.set_config(GateConfig {
            max_per_ip: 1,
            shared: vec!["198.51.100.0/28".parse().unwrap()],
            ..GateConfig::default()
        });
        assert_eq!(g.admit(ip("198.51.100.7"), 0, 0), Ok(()));
    }

    #[test]
    fn lets_connections_in_and_counts_them() {
        let mut g = Gatekeeper::new(GateConfig::default());
        assert_eq!(g.admit(ip("203.0.113.1"), 0, 0), Ok(()));
        assert_eq!(g.admit(ip("203.0.113.1"), 0, 0), Ok(()));
        assert_eq!(g.admit(ip("203.0.113.2"), 0, 0), Ok(()));
        assert_eq!(g.connections(), 3);
        assert_eq!(g.connections_from(ip("203.0.113.1")), 2);
        assert_eq!(g.addresses(), 2);
        g.release(ip("203.0.113.1"));
        g.release(ip("203.0.113.1"));
        assert_eq!(g.connections(), 1);
        assert_eq!(g.connections_from(ip("203.0.113.1")), 0);
        assert_eq!(g.addresses(), 1);
    }

    #[test]
    fn a_release_nobody_asked_for_changes_nothing() {
        let mut g = Gatekeeper::new(GateConfig::default());
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        g.release(ip("203.0.113.9"));
        assert_eq!(g.connections(), 1);
        g.release(ip("203.0.113.1"));
        g.release(ip("203.0.113.1"));
        assert_eq!(g.connections(), 0);
    }

    #[test]
    fn holds_the_total() {
        let mut g = Gatekeeper::new(GateConfig {
            max_connections: 2,
            ..GateConfig::default()
        });
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        g.admit(ip("203.0.113.2"), 0, 0).unwrap();
        assert_eq!(g.admit(ip("203.0.113.3"), 0, 0), Err(Reject::Full));
        g.release(ip("203.0.113.1"));
        assert_eq!(g.admit(ip("203.0.113.3"), 0, 0), Ok(()));
    }

    #[test]
    fn holds_each_address_to_its_limit() {
        let mut g = Gatekeeper::new(GateConfig {
            max_per_ip: 2,
            ..GateConfig::default()
        });
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        assert_eq!(
            g.admit(ip("203.0.113.1"), 0, 0),
            Err(Reject::TooManyFromAddress)
        );
        // The same address in IPv4-mapped form is the same address.
        assert_eq!(
            g.admit(ip("::ffff:203.0.113.1"), 0, 0),
            Err(Reject::TooManyFromAddress)
        );
        assert_eq!(g.admit(ip("203.0.113.2"), 0, 0), Ok(()));
        g.release(ip("::ffff:203.0.113.1"));
        assert_eq!(g.admit(ip("203.0.113.1"), 0, 0), Ok(()));
    }

    #[test]
    fn limits_how_fast_an_address_connects() {
        let mut g = Gatekeeper::new(GateConfig {
            connect_rate: Some(Rate {
                burst: 2,
                per_second: 1.0,
            }),
            ..GateConfig::default()
        });
        let a = ip("203.0.113.1");
        assert_eq!(g.admit(a, 0, 0), Ok(()));
        assert_eq!(g.admit(a, 0, 0), Ok(()));
        assert_eq!(g.admit(a, 0, 0), Err(Reject::ConnectRate));
        // Closing connections gives nothing back: it is a rate.
        g.release(a);
        g.release(a);
        assert_eq!(g.admit(a, 500, 0), Err(Reject::ConnectRate));
        assert_eq!(g.admit(a, 1_000, 1), Ok(()));
        // Another address has its own bucket.
        assert_eq!(g.admit(ip("203.0.113.2"), 0, 0), Ok(()));
    }

    #[test]
    fn a_refusal_for_another_reason_spends_no_connect_token() {
        let mut g = Gatekeeper::new(GateConfig {
            max_per_ip: 1,
            connect_rate: Some(Rate {
                burst: 2,
                per_second: 0.001,
            }),
            ..GateConfig::default()
        });
        let a = ip("203.0.113.1");
        g.admit(a, 0, 0).unwrap();
        for _ in 0..10 {
            assert_eq!(g.admit(a, 0, 0), Err(Reject::TooManyFromAddress));
        }
        g.release(a);
        assert_eq!(g.admit(a, 0, 0), Ok(()), "the second token was still there");
    }

    #[test]
    fn the_deny_list_and_the_allow_list() {
        let mut g = Gatekeeper::new(GateConfig {
            max_per_ip: 1,
            allow: vec!["203.0.113.10".parse().unwrap()],
            deny: vec!["203.0.113.0/24".parse().unwrap()],
            ..GateConfig::default()
        });
        assert_eq!(g.admit(ip("203.0.113.5"), 0, 0), Err(Reject::Denied));
        // An allowed address is let in although its range is denied, is not
        // held to the per-address limit, and is not stopped by a ban.
        g.ban(ban("203.0.113.10", None));
        for _ in 0..5 {
            assert_eq!(g.admit(ip("203.0.113.10"), 0, 0), Ok(()));
        }
        assert_eq!(g.admit(ip("198.51.100.1"), 0, 0), Ok(()));
    }

    #[test]
    fn an_allowed_address_still_counts_toward_the_total() {
        let mut g = Gatekeeper::new(GateConfig {
            max_connections: 1,
            allow: vec!["203.0.113.10".parse().unwrap()],
            ..GateConfig::default()
        });
        g.admit(ip("203.0.113.10"), 0, 0).unwrap();
        assert_eq!(g.admit(ip("203.0.113.10"), 0, 0), Err(Reject::Full));
    }

    #[test]
    fn bans_hold_until_they_expire_or_are_lifted() {
        let mut g = Gatekeeper::new(GateConfig::default());
        let a = ip("203.0.113.1");
        assert_eq!(g.ban(ban("203.0.113.1", Some(1_000))), None);
        assert_eq!(g.admit(a, 0, 999), Err(Reject::Banned));
        assert_eq!(
            g.admit(ip("::ffff:203.0.113.1"), 0, 999),
            Err(Reject::Banned)
        );
        assert_eq!(g.admit(a, 0, 1_000), Ok(()), "a ban ends at its expiry");
        assert_eq!(g.admit(ip("203.0.113.2"), 0, 0), Ok(()));

        g.ban(ban("203.0.113.1", None));
        assert_eq!(g.admit(a, 0, u64::MAX), Err(Reject::Banned));
        assert!(g.unban(&"203.0.113.1".parse().unwrap()).is_some());
        assert!(g.unban(&"203.0.113.1".parse().unwrap()).is_none());
        assert_eq!(g.admit(a, 0, 0), Ok(()));
    }

    #[test]
    fn range_bans() {
        let mut g = Gatekeeper::new(GateConfig::default());
        g.ban(ban("203.0.113.0/24", None));
        g.ban(ban("2001:db8::/32", Some(50)));
        assert_eq!(g.admit(ip("203.0.113.200"), 0, 0), Err(Reject::Banned));
        assert_eq!(g.admit(ip("2001:db8::7"), 0, 0), Err(Reject::Banned));
        assert_eq!(g.admit(ip("2001:db8::7"), 0, 50), Ok(()));
        assert_eq!(g.admit(ip("203.0.114.1"), 0, 0), Ok(()));
        // Replacing a range ban does not double-count it, and lifting it
        // lets the range back in.
        assert!(g.ban(ban("203.0.113.0/24", None)).is_some());
        assert!(g.unban(&"203.0.113.0/24".parse().unwrap()).is_some());
        assert_eq!(g.admit(ip("203.0.113.200"), 0, 0), Ok(()));
        assert!(g.unban(&"2001:db8::/32".parse().unwrap()).is_some());
        assert_eq!(g.range_bans, 0);
    }

    #[test]
    fn lists_the_bans_that_hold() {
        let mut g = Gatekeeper::new(GateConfig::default());
        let mut late = ban("203.0.113.9", None);
        late.created_unix = 500;
        g.ban(late);
        g.ban(ban("203.0.113.1", Some(1_000)));
        g.ban(ban("203.0.113.2", Some(10)));
        let listed: Vec<String> = g.bans(100).iter().map(|b| b.target.to_string()).collect();
        assert_eq!(listed, ["203.0.113.1", "203.0.113.9"]);
    }

    #[test]
    fn sweeps_what_is_no_longer_needed() {
        let rate = Rate {
            burst: 1,
            per_second: 1.0,
        };
        let mut g = Gatekeeper::new(GateConfig {
            connect_rate: Some(rate),
            ..GateConfig::default()
        });
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        g.release(ip("203.0.113.1"));
        g.ban(ban("203.0.113.2", Some(10)));
        g.ban(ban("203.0.113.0/24", Some(10)));
        g.ban(ban("203.0.113.3", None));

        assert!(g.sweep(500, 5).is_empty());
        assert_eq!(g.connect.len(), 1, "the bucket is not full yet");

        let gone = g.sweep(1_000, 10);
        assert_eq!(gone.len(), 2);
        assert_eq!(g.connect.len(), 0);
        assert_eq!(g.bans(10).len(), 1);
        assert_eq!(g.range_bans, 0);
    }

    #[test]
    fn a_reload_keeps_the_open_connections() {
        let mut g = Gatekeeper::new(GateConfig::default());
        g.admit(ip("203.0.113.1"), 0, 0).unwrap();
        g.set_config(GateConfig {
            max_per_ip: 1,
            ..GateConfig::default()
        });
        assert_eq!(g.connections(), 1);
        assert_eq!(
            g.admit(ip("203.0.113.1"), 0, 0),
            Err(Reject::TooManyFromAddress)
        );
    }

    #[test]
    fn validates() {
        assert!(GateConfig::default().validate().is_ok());
        assert!(GateConfig {
            max_connections: 0,
            ..GateConfig::default()
        }
        .validate()
        .is_err());
        assert!(GateConfig {
            connect_rate: Some(Rate {
                burst: 0,
                per_second: 1.0
            }),
            ..GateConfig::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn a_ban_survives_a_round_trip_through_json() {
        let b = ban("203.0.113.0/24", Some(99));
        let json = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Ban>(&json).unwrap(), b);
    }
}
