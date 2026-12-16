//! Silk per hour: who has been in the game long enough to be paid.
//!
//! The program reads the game server's player list once a minute and hands
//! it to [`Earnings::minute`], which says whose time has come. Nothing here
//! reads a clock or pays anyone: a minute is a call, and the paying is the
//! program's, through the game server.
//!
//! A player earns while one of the account's characters is in the world at
//! the level asked for. Time is counted per account and starts over when
//! none of its characters is there at a reading. With `one_per` at `address`
//! or `device`, only one account per address or PC earns at a time: the one
//! that has been earning longest, so a second account logged in beside it
//! does not take its place.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::accounts::account_key;
use crate::automation::{Balance, ITEM_COUNT_MAX, PLUS_MAX, SILK_MAX};

/// The longest wait between two payments, in minutes: a day.
pub const EVERY_MAX_MINUTES: u32 = 1_440;

/// What players are counted by, when several play from one place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnePer {
    /// Every account earns.
    Account,
    /// One account per address.
    Address,
    /// One account per PC (the device tag the client reports), or per
    /// address when there is none.
    #[default]
    Device,
}

/// `[silk_per_hour]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SilkPerHour {
    /// How much is paid each time (0: off).
    pub amount: i64,
    /// To which balance.
    pub balance: Balance,
    /// Minutes in the game for one payment.
    pub every_minutes: u32,
    /// The lowest level that earns (0: any).
    pub min_level: u32,
    /// One earner per account, address or PC.
    pub one_per: OnePer,
    /// Whether characters with a declared bot earn too.
    pub bots: bool,
}

impl Default for SilkPerHour {
    fn default() -> Self {
        SilkPerHour {
            amount: 0,
            balance: Balance::Silk,
            every_minutes: 60,
            min_level: 0,
            one_per: OnePer::Device,
            bots: false,
        }
    }
}

impl SilkPerHour {
    /// Whether it pays anyone.
    pub fn on(&self) -> bool {
        self.amount > 0
    }

    /// Why it cannot be used (`Ok` when it can).
    pub fn validate(&self) -> Result<(), String> {
        if !(0..=SILK_MAX).contains(&self.amount) {
            return Err(format!("amount: 0 (off) to {SILK_MAX}"));
        }
        if self.every_minutes == 0 || self.every_minutes > EVERY_MAX_MINUTES {
            return Err(format!("every_minutes: 1 to {EVERY_MAX_MINUTES}"));
        }
        Ok(())
    }
}

/// One character in the world, as the game server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Online {
    /// Its account.
    pub account: String,
    /// The character's name, when listed.
    pub character: Option<String>,
    /// Its level.
    pub level: u32,
    /// The player's address, when known.
    pub ip: Option<String>,
    /// The PC's tag, when the client sent one.
    pub device: Option<String>,
    /// Whether it runs a declared bot.
    pub bot: bool,
}

/// The minutes each account has earned toward its next payment.
#[derive(Clone, Debug, Default)]
pub struct Earnings {
    minutes: HashMap<String, u32>,
}

impl Earnings {
    /// A minute went by with `online` in the world. Answers the accounts to
    /// pay now, by name as listed, in order; their count starts again.
    pub fn minute(&mut self, cfg: &SilkPerHour, online: &[Online]) -> Vec<String> {
        if !cfg.on() {
            self.minutes.clear();
            return Vec::new();
        }
        // Each account once, at the first place it is listed from.
        let mut accounts: BTreeMap<String, (String, String)> = BTreeMap::new();
        for p in online {
            if p.account.is_empty() || p.level < cfg.min_level || (p.bot && !cfg.bots) {
                continue;
            }
            let key = account_key(&p.account);
            let known = |v: &Option<String>| v.clone().filter(|s| !s.is_empty() && s != "-");
            let place = match cfg.one_per {
                OnePer::Account => None,
                OnePer::Address => known(&p.ip).map(|ip| format!("ip {ip}")),
                OnePer::Device => known(&p.device)
                    .map(|d| format!("pc {d}"))
                    .or_else(|| known(&p.ip).map(|ip| format!("ip {ip}"))),
            }
            .unwrap_or_else(|| format!("account {key}"));
            accounts
                .entry(key)
                .and_modify(|(_, at)| {
                    if place < *at {
                        at.clone_from(&place);
                    }
                })
                .or_insert((p.account.clone(), place));
        }
        // One earner per place: the longest earning, then the first name.
        let mut earners: BTreeMap<String, (u32, String, String)> = BTreeMap::new();
        for (key, (name, place)) in accounts {
            let had = self.minutes.get(&key).copied().unwrap_or(0);
            let better = earners
                .get(&place)
                .is_none_or(|(best, best_key, _)| had > *best || (had == *best && key < *best_key));
            if better {
                earners.insert(place, (had, key, name));
            }
        }
        let mut next = HashMap::new();
        let mut due = Vec::new();
        for (had, key, name) in earners.into_values() {
            let now = had + 1;
            if now >= cfg.every_minutes {
                due.push(name);
                next.insert(key, 0);
            } else {
                next.insert(key, now);
            }
        }
        // Whoever did not earn this minute starts over.
        self.minutes = next;
        due.sort();
        due
    }

    /// How many accounts are earning now.
    pub fn earning(&self) -> usize {
        self.minutes.len()
    }

    /// Forgets every count.
    pub fn clear(&mut self) {
        self.minutes.clear();
    }
}

/// The most players one hand-out reaches. A starting point, not measured:
/// each is one request to the game server.
pub const HANDOUT_MAX: usize = 5_000;

/// Silk in a hand-out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SilkGift {
    /// How much, 1 to [`SILK_MAX`].
    pub amount: i64,
    /// To which balance.
    #[serde(default)]
    pub balance: Balance,
}

/// An item in a hand-out, into each character's bag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemGift {
    /// The item, by its id or code name.
    pub item: String,
    /// How many.
    #[serde(default = "one")]
    pub count: u32,
    /// Its plus, for equipment.
    #[serde(default)]
    pub plus: u8,
}

fn one() -> u32 {
    1
}

/// Something given at once to everyone in the world: silk to each account
/// or an item to each character, perhaps only from a level, and one per
/// account, address or PC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handout {
    /// Silk, or ...
    #[serde(default)]
    pub silk: Option<SilkGift>,
    /// ... an item: one of the two.
    #[serde(default)]
    pub item: Option<ItemGift>,
    /// The lowest level given to (0: any).
    #[serde(default)]
    pub min_level: u32,
    /// One per account, address or PC.
    #[serde(default)]
    pub one_per: OnePer,
    /// Whether characters with a declared bot get it too.
    #[serde(default)]
    pub bots: bool,
    /// Why, kept with each silk grant (at most 256 bytes).
    #[serde(default)]
    pub reason: String,
    /// The hand-out's own id: sent again, each player still gets it once.
    /// 1 to 64 of `A-Za-z0-9._:-`, as the game server takes. Needed when
    /// given now; a planned hand-out leaves it out and each run gets one.
    #[serde(default)]
    pub request_id: String,
    /// Only say who would get it.
    #[serde(default)]
    pub dry_run: bool,
}

impl Handout {
    /// Why it cannot be given (`Ok` when it can).
    pub fn validate(&self) -> Result<(), String> {
        match (&self.silk, &self.item) {
            (Some(silk), None) => {
                if !(1..=SILK_MAX).contains(&silk.amount) {
                    return Err(format!("silk: amount 1 to {SILK_MAX}"));
                }
            }
            (None, Some(item)) => {
                let name = item.item.trim();
                if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
                    return Err("item: its id or code name, 1 to 64 characters".to_string());
                }
                if item.count == 0 || item.count > ITEM_COUNT_MAX {
                    return Err(format!("item: count 1 to {ITEM_COUNT_MAX}"));
                }
                if item.plus > PLUS_MAX {
                    return Err(format!("item: plus 0 to {PLUS_MAX}"));
                }
            }
            _ => return Err("give silk or an item: one of the two".to_string()),
        }
        if self.reason.len() > 256 {
            return Err("reason: at most 256 bytes".to_string());
        }
        let id_ok = (1..=64).contains(&self.request_id.len())
            && self
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
        if !id_ok {
            return Err("request_id: 1 to 64 of A-Z a-z 0-9 . _ : -".to_string());
        }
        Ok(())
    }

    /// Who gets it, from `online`: each account once, at the level asked
    /// for and without a bot unless asked; with `one_per` at `address` or
    /// `device`, one account per place, the highest level and then the first
    /// account by name. In the order of the accounts' names. An item goes to
    /// a character, so one listed without its name is left out.
    pub fn who<'a>(&self, online: &'a [Online]) -> Vec<&'a Online> {
        let known = |v: &Option<String>| v.clone().filter(|s| !s.is_empty() && s != "-");
        let mut accounts: BTreeMap<String, &Online> = BTreeMap::new();
        for p in online {
            if p.account.is_empty()
                || p.level < self.min_level
                || (p.bot && !self.bots)
                || (self.item.is_some() && known(&p.character).is_none())
            {
                continue;
            }
            accounts
                .entry(account_key(&p.account))
                .and_modify(|had| {
                    if p.level > had.level {
                        *had = p;
                    }
                })
                .or_insert(p);
        }
        let mut places: BTreeMap<String, (String, &Online)> = BTreeMap::new();
        for (key, p) in accounts {
            let place = match self.one_per {
                OnePer::Account => None,
                OnePer::Address => known(&p.ip).map(|ip| format!("ip {ip}")),
                OnePer::Device => known(&p.device)
                    .map(|d| format!("pc {d}"))
                    .or_else(|| known(&p.ip).map(|ip| format!("ip {ip}"))),
            }
            .unwrap_or_else(|| format!("account {key}"));
            let better = places.get(&place).is_none_or(|(k, best)| {
                p.level > best.level || (p.level == best.level && key < *k)
            });
            if better {
                places.insert(place, (key, p));
            }
        }
        let mut chosen: Vec<(String, &Online)> = places.into_values().collect();
        chosen.sort_by(|a, b| a.0.cmp(&b.0));
        chosen.into_iter().map(|(_, p)| p).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(account: &str, level: u32, ip: &str, device: &str) -> Online {
        Online {
            account: account.into(),
            character: Some(format!("{account}'s")),
            level,
            ip: Some(ip.into()),
            device: Some(device.into()),
            bot: false,
        }
    }

    fn cfg(every: u32) -> SilkPerHour {
        SilkPerHour {
            amount: 10,
            every_minutes: every,
            ..SilkPerHour::default()
        }
    }

    #[test]
    fn pays_after_the_minutes_and_starts_again() {
        let mut e = Earnings::default();
        let on = [player("Bob", 40, "198.51.100.1", "a0b1c2d3e4f5")];
        for _ in 0..2 {
            assert!(e.minute(&cfg(3), &on).is_empty());
        }
        assert_eq!(e.minute(&cfg(3), &on), ["Bob"]);
        assert!(e.minute(&cfg(3), &on).is_empty());
        assert_eq!(e.earning(), 1);
    }

    #[test]
    fn leaving_starts_the_count_over() {
        let mut e = Earnings::default();
        let on = [player("bob", 40, "198.51.100.1", "-")];
        e.minute(&cfg(2), &on);
        e.minute(&cfg(2), &[]);
        assert!(e.minute(&cfg(2), &on).is_empty());
        assert_eq!(e.minute(&cfg(2), &on), ["bob"]);
    }

    #[test]
    fn one_account_per_pc_and_the_longest_keeps_its_place() {
        let mut e = Earnings::default();
        let first = player("zed", 40, "198.51.100.1", "a0b1c2d3e4f5");
        let second = player("amy", 40, "198.51.100.2", "a0b1c2d3e4f5");
        e.minute(&cfg(3), std::slice::from_ref(&first));
        // amy comes first by name, but zed has been earning.
        assert!(e
            .minute(&cfg(3), &[second.clone(), first.clone()])
            .is_empty());
        assert_eq!(e.minute(&cfg(3), &[second.clone(), first.clone()]), ["zed"]);
        // Counted per account, both earn.
        let each = SilkPerHour {
            one_per: OnePer::Account,
            ..cfg(1)
        };
        assert_eq!(e.minute(&each, &[second, first]), ["amy", "zed"]);
    }

    #[test]
    fn per_address_and_without_a_pc_tag_the_address_counts() {
        let mut e = Earnings::default();
        let a = player("one", 40, "198.51.100.1", "-");
        let b = player("two", 40, "198.51.100.1", "-");
        let c = player("three", 40, "198.51.100.9", "-");
        assert_eq!(e.minute(&cfg(1), &[a, b, c]), ["one", "three"]);
    }

    #[test]
    fn low_levels_and_bots_do_not_earn_and_two_characters_pay_once() {
        let mut e = Earnings::default();
        let mut bot = player("botter", 90, "198.51.100.3", "b0b1c2d3e4f5");
        bot.bot = true;
        let low = player("newbie", 4, "198.51.100.4", "c0b1c2d3e4f5");
        let twice = [
            player("main", 50, "198.51.100.5", "d0b1c2d3e4f5"),
            player("MAIN", 60, "198.51.100.6", "e0b1c2d3e4f5"),
        ];
        let rule = SilkPerHour {
            min_level: 10,
            ..cfg(1)
        };
        let mut all = vec![bot.clone(), low];
        all.extend(twice);
        assert_eq!(e.minute(&rule, &all), ["main"]);
        let bots = SilkPerHour { bots: true, ..rule };
        assert_eq!(e.minute(&bots, &[bot]), ["botter"]);
        // Off: nothing, and the counts are dropped.
        assert!(e.minute(&SilkPerHour::default(), &all).is_empty());
        assert_eq!(e.earning(), 0);
    }

    #[test]
    fn settings_are_checked() {
        assert!(cfg(60).validate().is_ok());
        assert!(SilkPerHour::default().validate().is_ok());
        assert!(cfg(0).validate().is_err());
        assert!(cfg(1441).validate().is_err());
        let much = SilkPerHour {
            amount: SILK_MAX + 1,
            ..cfg(60)
        };
        assert!(much.validate().is_err());
        let negative = SilkPerHour {
            amount: -1,
            ..cfg(60)
        };
        assert!(negative.validate().is_err());
    }

    fn handout(json: &str) -> Handout {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_handout_is_one_of_silk_or_an_item_and_is_checked() {
        let ok =
            handout(r#"{"silk": {"amount": 100, "balance": "gift"}, "request_id": "panel-1"}"#);
        assert!(ok.validate().is_ok());
        assert_eq!(ok.one_per, OnePer::Device);
        for bad in [
            r#"{"request_id": "x"}"#,
            r#"{"silk": {"amount": 0}, "request_id": "x"}"#,
            r#"{"silk": {"amount": 1000001}, "request_id": "x"}"#,
            r#"{"silk": {"amount": 5}, "item": {"item": "A"}, "request_id": "x"}"#,
            r#"{"item": {"item": " "}, "request_id": "x"}"#,
            r#"{"item": {"item": "A", "count": 0}, "request_id": "x"}"#,
            r#"{"item": {"item": "A"}, "request_id": "has space"}"#,
            r#"{"item": {"item": "A"}, "request_id": ""}"#,
        ] {
            assert!(handout(bad).validate().is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<Handout>(r#"{"gold": 5, "request_id": "x"}"#).is_err());
        assert_eq!(
            handout(r#"{"item": {"item": "A"}, "request_id": "x"}"#)
                .item
                .unwrap()
                .count,
            1
        );
    }

    #[test]
    fn a_handout_goes_once_per_account_and_per_place() {
        let mut online = vec![
            player("cara", 50, "198.51.100.1", "pc1"),
            player("bob", 80, "198.51.100.1", "pc1"),
            player("amy", 10, "198.51.100.2", "pc2"),
            player("dan", 30, "198.51.100.3", "-"),
            player("eve", 30, "198.51.100.3", "-"),
        ];
        online.push(Online {
            bot: true,
            ..player("fay", 99, "198.51.100.9", "pc9")
        });
        let names = |h: &Handout| {
            h.who(&online)
                .iter()
                .map(|p| p.account.clone())
                .collect::<Vec<_>>()
        };
        let mut h = handout(r#"{"silk": {"amount": 1}, "request_id": "x"}"#);
        // One per PC: bob (the higher level) for pc1; dan and eve share an
        // address and no PC, so dan, the first by name.
        assert_eq!(names(&h), ["amy", "bob", "dan"]);
        h.one_per = OnePer::Account;
        assert_eq!(names(&h), ["amy", "bob", "cara", "dan", "eve"]);
        h.bots = true;
        assert_eq!(names(&h).len(), 6);
        h.min_level = 40;
        assert_eq!(names(&h), ["bob", "cara", "fay"]);
        // An item needs a character's name.
        online[1].character = None;
        let item = handout(r#"{"item": {"item": "A"}, "one_per": "account", "request_id": "x"}"#);
        assert!(!item.who(&online).iter().any(|p| p.account == "bob"));
    }
}
