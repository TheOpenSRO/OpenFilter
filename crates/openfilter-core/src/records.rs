//! What the filter remembers about each account across restarts: the
//! addresses and PCs it logged in from and the characters it played, each
//! with when it was first and last seen. From these come the accounts that
//! share an address or a PC with another one: alts, or a household, or a
//! net cafe. Which of those it is, a person decides.
//!
//! No I/O and no clock: the time is passed in.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::accounts::account_key;

/// The most accounts remembered: past it, the one seen longest ago makes
/// room (DECIDED, not measured; a large private server has fewer).
pub const MAX_ACCOUNTS: usize = 50_000;
/// The most addresses remembered for one account: the oldest makes room.
pub const ADDRESSES_MAX: usize = 32;
/// The most PCs remembered for one account.
pub const DEVICES_MAX: usize = 16;
/// The most characters remembered for one account.
pub const CHARACTERS_MAX: usize = 32;
/// The most other accounts [`Records::alts`] names.
pub const ALTS_MAX: usize = 100;
/// The most accounts [`Records::search`] answers with.
pub const SEARCH_MAX: usize = 200;
/// The longest search string taken, in characters.
pub const NEEDLE_MAX: usize = 64;

/// One address, PC or character, and when it was seen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    /// The address, the PC's tag or the character's name.
    pub value: String,
    /// When it was first seen, in Unix seconds.
    pub first_unix: u64,
    /// When it was last seen.
    pub last_unix: u64,
    /// How many logins (or, for a character, entries into the world).
    pub times: u64,
}

/// What is remembered about one account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The name, as it last logged in.
    pub account: String,
    /// Its first login the filter saw, in Unix seconds.
    pub first_unix: u64,
    /// When it was last seen: a login or a character entering the world.
    pub last_unix: u64,
    /// How many logins the filter saw.
    pub logins: u64,
    /// The addresses it logged in from, in the order first seen.
    #[serde(default)]
    pub addresses: Vec<Seen>,
    /// The PCs it logged in from, by the tag of the id the client sent.
    #[serde(default)]
    pub devices: Vec<Seen>,
    /// The characters it took into the world.
    #[serde(default)]
    pub characters: Vec<Seen>,
}

/// Another account that shares an address or a PC with one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Alt {
    /// Its name.
    pub account: String,
    /// When it was last seen.
    pub last_unix: u64,
    /// The PCs both logged in from: the stronger sign.
    pub devices: Vec<String>,
    /// The addresses both logged in from (not necessarily at the same time).
    pub addresses: Vec<String>,
}

/// One account found by [`Records::search`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hit {
    /// Its name.
    pub account: String,
    /// When it was first seen.
    pub first_unix: u64,
    /// When it was last seen.
    pub last_unix: u64,
    /// How many logins.
    pub logins: u64,
    /// Its characters, the most recently played first.
    pub characters: Vec<String>,
    /// What matched: `account`, `character`, `address` or `device`;
    /// `None` when there was nothing to search for.
    pub matched: Option<&'static str>,
    /// The character, address or PC that matched.
    pub value: Option<String>,
}

/// Every account remembered, by its name without regard to case.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Records {
    accounts: BTreeMap<String, Record>,
}

/// Notes `value` in `list` at `now`, making room for it if need be.
fn touch(list: &mut Vec<Seen>, value: &str, now: u64, max: usize) {
    if let Some(seen) = list.iter_mut().find(|s| s.value == value) {
        seen.last_unix = seen.last_unix.max(now);
        seen.times += 1;
        return;
    }
    if list.len() >= max {
        if let Some(oldest) = list
            .iter()
            .enumerate()
            .min_by_key(|(_, s)| s.last_unix)
            .map(|(i, _)| i)
        {
            list.remove(oldest);
        }
    }
    list.push(Seen {
        value: value.to_string(),
        first_unix: now,
        last_unix: now,
        times: 1,
    });
}

fn values(list: &[Seen]) -> impl Iterator<Item = &str> {
    list.iter().map(|s| s.value.as_str())
}

impl Records {
    /// How many accounts are remembered.
    pub fn len(&self) -> usize {
        self.accounts.len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    fn record(&mut self, account: &str, now: u64) -> &mut Record {
        let key = account_key(account);
        if !self.accounts.contains_key(&key) && self.accounts.len() >= MAX_ACCOUNTS {
            if let Some(oldest) = self
                .accounts
                .iter()
                .min_by_key(|(_, r)| r.last_unix)
                .map(|(k, _)| k.clone())
            {
                self.accounts.remove(&oldest);
            }
        }
        let record = self.accounts.entry(key).or_insert_with(|| Record {
            account: account.to_string(),
            first_unix: now,
            last_unix: now,
            logins: 0,
            addresses: Vec::new(),
            devices: Vec::new(),
            characters: Vec::new(),
        });
        record.last_unix = record.last_unix.max(now);
        record
    }

    /// `account` logged in from `address`, on the PC tagged `device` if the
    /// client sent one.
    pub fn login(&mut self, account: &str, address: &str, device: Option<&str>, now: u64) {
        let record = self.record(account, now);
        record.account = account.to_string();
        record.logins += 1;
        touch(&mut record.addresses, address, now, ADDRESSES_MAX);
        if let Some(device) = device {
            touch(&mut record.devices, device, now, DEVICES_MAX);
        }
    }

    /// `account` took `character` into the world.
    pub fn character(&mut self, account: &str, character: &str, now: u64) {
        let record = self.record(account, now);
        touch(&mut record.characters, character, now, CHARACTERS_MAX);
    }

    /// What is remembered about `account`.
    pub fn get(&self, account: &str) -> Option<&Record> {
        self.accounts.get(&account_key(account))
    }

    /// Forgets what was last seen before `cutoff`: addresses, PCs and
    /// characters, and accounts not seen since. Returns whether anything
    /// was forgotten.
    pub fn forget_before(&mut self, cutoff: u64) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|_, r| r.last_unix >= cutoff);
        let mut changed = self.accounts.len() != before;
        for record in self.accounts.values_mut() {
            for list in [
                &mut record.addresses,
                &mut record.devices,
                &mut record.characters,
            ] {
                let had = list.len();
                list.retain(|s| s.last_unix >= cutoff);
                changed |= list.len() != had;
            }
        }
        changed
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.accounts.clear();
    }

    /// The other accounts that logged in from an address or a PC `account`
    /// did: those sharing a PC first, then by how much they share, then the
    /// most recently seen. At most [`ALTS_MAX`].
    pub fn alts(&self, account: &str) -> Vec<Alt> {
        let key = account_key(account);
        let Some(me) = self.accounts.get(&key) else {
            return Vec::new();
        };
        let mut alts: Vec<Alt> = self
            .accounts
            .iter()
            .filter(|(k, _)| **k != key)
            .filter_map(|(_, other)| {
                let devices: Vec<String> = values(&other.devices)
                    .filter(|d| values(&me.devices).any(|m| m == *d))
                    .map(str::to_string)
                    .collect();
                let addresses: Vec<String> = values(&other.addresses)
                    .filter(|a| values(&me.addresses).any(|m| m == *a))
                    .map(str::to_string)
                    .collect();
                (!devices.is_empty() || !addresses.is_empty()).then(|| Alt {
                    account: other.account.clone(),
                    last_unix: other.last_unix,
                    devices,
                    addresses,
                })
            })
            .collect();
        alts.sort_by(|a, b| {
            b.devices
                .len()
                .cmp(&a.devices.len())
                .then(b.addresses.len().cmp(&a.addresses.len()))
                .then(b.last_unix.cmp(&a.last_unix))
                .then(a.account.cmp(&b.account))
        });
        alts.truncate(ALTS_MAX);
        alts
    }

    /// What of `r` matches: nothing to search for matches all; `None` when
    /// nothing does.
    fn matches<'a>(
        key: &str,
        r: &'a Record,
        needle: &str,
        lower: &str,
    ) -> Option<(Option<&'static str>, Option<&'a str>)> {
        if lower.is_empty() {
            return Some((None, None));
        }
        if key.contains(lower) {
            return Some((Some("account"), None));
        }
        if let Some(c) = values(&r.characters).find(|c| c.to_lowercase().contains(lower)) {
            return Some((Some("character"), Some(c)));
        }
        if let Some(a) = values(&r.addresses).find(|a| a.starts_with(needle)) {
            return Some((Some("address"), Some(a)));
        }
        values(&r.devices)
            .find(|d| d.starts_with(lower))
            .map(|d| (Some("device"), Some(d)))
    }

    /// The accounts whose name or a character's name holds `needle`
    /// (without regard to case), or that logged in from an address or a PC
    /// that starts with it; with an empty `needle`, every account. The most
    /// recently seen first, at most `limit` (held to [`SEARCH_MAX`]).
    pub fn search(&self, needle: &str, limit: usize) -> Vec<Hit> {
        let mut hits = self.find(needle);
        hits.truncate(limit.min(SEARCH_MAX));
        hits
    }

    /// Every account [`Records::search`] would find, in its order.
    pub fn find(&self, needle: &str) -> Vec<Hit> {
        let needle: String = needle.trim().chars().take(NEEDLE_MAX).collect();
        let lower = needle.to_lowercase();
        let mut hits: Vec<Hit> = self
            .accounts
            .iter()
            .filter_map(|(key, r)| {
                let (matched, value) = Self::matches(key, r, &needle, &lower)?;
                let mut characters: Vec<&Seen> = r.characters.iter().collect();
                characters.sort_by_key(|s| std::cmp::Reverse(s.last_unix));
                Some(Hit {
                    account: r.account.clone(),
                    first_unix: r.first_unix,
                    last_unix: r.last_unix,
                    logins: r.logins,
                    characters: characters.iter().map(|s| s.value.clone()).collect(),
                    matched,
                    value: value.map(str::to_string),
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.last_unix
                .cmp(&a.last_unix)
                .then(a.account.cmp(&b.account))
        });
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;

    fn sample() -> Records {
        let mut r = Records::default();
        r.login("Pain", "198.51.100.4", Some("a0b1c2d3e4f5"), 1_000);
        r.character("pain", "Nagato", 1_010);
        r.login("Konan", "198.51.100.4", None, 2_000);
        r.character("Konan", "Paper", 2_010);
        r.login("Mule_A", "203.0.113.9", Some("a0b1c2d3e4f5"), 3_000);
        r.login("Stranger", "192.0.2.77", Some("ffffffffffff"), 4_000);
        r
    }

    #[test]
    fn logins_and_characters_are_remembered_by_account() {
        let mut r = sample();
        r.login("PAIN", "198.51.100.5", Some("a0b1c2d3e4f5"), 5_000);
        let pain = r.get("pain").unwrap();
        assert_eq!(pain.account, "PAIN", "the name as it last logged in");
        assert_eq!(
            (pain.first_unix, pain.last_unix, pain.logins),
            (1_000, 5_000, 2)
        );
        assert_eq!(
            pain.addresses
                .iter()
                .map(|s| (s.value.as_str(), s.times))
                .collect::<Vec<_>>(),
            [("198.51.100.4", 1), ("198.51.100.5", 1)]
        );
        assert_eq!(pain.devices[0].times, 2);
        assert_eq!(
            (pain.devices[0].first_unix, pain.devices[0].last_unix),
            (1_000, 5_000)
        );
        assert_eq!(pain.characters[0].value, "Nagato");
        assert_eq!(r.len(), 4);
    }

    #[test]
    fn alts_share_a_pc_or_an_address() {
        let r = sample();
        let alts = r.alts("Pain");
        assert_eq!(
            alts,
            [
                Alt {
                    account: "Mule_A".into(),
                    last_unix: 3_000,
                    devices: vec!["a0b1c2d3e4f5".into()],
                    addresses: vec![],
                },
                Alt {
                    account: "Konan".into(),
                    last_unix: 2_010,
                    devices: vec![],
                    addresses: vec!["198.51.100.4".into()],
                },
            ],
            "a shared PC first"
        );
        assert!(r.alts("Stranger").is_empty());
        assert!(r.alts("nobody").is_empty());
    }

    #[test]
    fn search_finds_names_characters_addresses_and_pcs() {
        let r = sample();
        let found = |n: &str| {
            r.search(n, 10)
                .into_iter()
                .map(|h| (h.account, h.matched, h.value))
                .collect::<Vec<_>>()
        };
        assert_eq!(found("mule"), [("Mule_A".into(), Some("account"), None)]);
        assert_eq!(
            found("NAGA"),
            [("Pain".into(), Some("character"), Some("Nagato".into()))]
        );
        assert_eq!(
            found("198.51.100."),
            [
                ("Konan".into(), Some("address"), Some("198.51.100.4".into())),
                ("Pain".into(), Some("address"), Some("198.51.100.4".into())),
            ]
        );
        assert_eq!(
            found("A0B1"),
            [
                ("Mule_A".into(), Some("device"), Some("a0b1c2d3e4f5".into())),
                ("Pain".into(), Some("device"), Some("a0b1c2d3e4f5".into())),
            ]
        );
        assert!(found("zzz").is_empty());
        let all = r.search("", 2);
        assert_eq!(all.len(), 2, "held to the limit");
        assert_eq!(all[0].account, "Stranger", "the most recently seen first");
        assert_eq!(all[0].matched, None);
        assert_eq!(r.search("", 10_000).len(), 4);
    }

    #[test]
    fn old_things_are_forgotten() {
        let mut r = sample();
        r.login("Pain", "198.51.100.200", None, 400 * DAY);
        assert!(r.forget_before(300 * DAY));
        assert_eq!(r.len(), 1, "accounts not seen since are gone");
        let pain = r.get("Pain").unwrap();
        assert_eq!(pain.addresses.len(), 1);
        assert_eq!(pain.addresses[0].value, "198.51.100.200");
        assert!(pain.devices.is_empty() && pain.characters.is_empty());
        assert_eq!(pain.logins, 2, "the count stays");
        assert!(!r.forget_before(300 * DAY), "nothing more to forget");
    }

    #[test]
    fn full_lists_make_room_for_the_new() {
        let mut r = Records::default();
        for i in 0..ADDRESSES_MAX as u64 + 3 {
            r.login("busy", &format!("192.0.2.{i}"), None, 1_000 + i);
        }
        let busy = r.get("busy").unwrap();
        assert_eq!(busy.addresses.len(), ADDRESSES_MAX);
        assert_eq!(
            busy.addresses[0].value, "192.0.2.3",
            "the three oldest went"
        );
        assert_eq!(busy.addresses.last().unwrap().value, "192.0.2.34");
    }

    #[test]
    fn a_full_table_drops_the_account_seen_longest_ago() {
        let mut r = Records::default();
        for i in 0..MAX_ACCOUNTS as u64 {
            r.login(&format!("a{i}"), "192.0.2.1", None, 10 + i);
        }
        r.login("a0", "192.0.2.1", None, 1_000_000);
        r.login("newcomer", "192.0.2.1", None, 1_000_001);
        assert_eq!(r.len(), MAX_ACCOUNTS);
        assert!(r.get("a0").is_some(), "seen again, so kept");
        assert!(r.get("a1").is_none(), "seen longest ago");
        assert!(r.get("newcomer").is_some());
    }

    #[test]
    fn kept_as_json_and_read_back() {
        let r = sample();
        let text = serde_json::to_string(&r).unwrap();
        let back: Records = serde_json::from_str(&text).unwrap();
        assert_eq!(back, r);
        assert!(serde_json::from_str::<Records>(r#"{"accounts":{},"extra":1}"#).is_err());
    }
}
