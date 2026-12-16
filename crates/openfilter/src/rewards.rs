//! Silk per hour (`[silk_per_hour]`). Once a minute the game server's player
//! list is read (`GET /v1/players`) and `openfilter_core::reward` says whom
//! to pay; the payment is the game server's own (`POST /v1/silk`, OpenSRO
//! round 921), sent with a `request_id` made of the account and the minute,
//! so that a payment asked for twice is made once.
//!
//! What has been earned toward the next payment is kept in memory: a
//! restart of the filter starts every count again.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use openfilter_core::event::Event;
use openfilter_core::reward::{Earnings, Handout, Online, SilkPerHour, HANDOUT_MAX};
use openfilter_proxy::Hub;
use serde_json::{json, Value};

use crate::control::{Control, ControlError};

/// The most accounts an event names; the rest are counted.
const NAMED_MAX: usize = 100;
/// The most failures an event spells out.
const FAILED_MAX: usize = 10;

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn trouble(e: &ControlError) -> String {
    match e {
        ControlError::Token(_) => "the control token could not be read".to_string(),
        ControlError::Unreachable(why) | ControlError::Answer(why) => why.clone(),
    }
}

/// The characters in the world, from `GET /v1/players`, and each account's
/// id by its name, for the request ids.
fn read_players(body: &[u8]) -> Option<(Vec<Online>, HashMap<String, u64>)> {
    let page: Value = serde_json::from_slice(body).ok()?;
    let mut online = Vec::new();
    let mut ids = HashMap::new();
    for p in page.get("players")?.as_array()? {
        let Some(account) = p["account"].as_str() else {
            continue;
        };
        let text = |key: &str| p[key].as_str().map(str::to_string);
        if let Some(id) = p["account_id"].as_u64() {
            ids.insert(account.to_string(), id);
        }
        online.push(Online {
            account: account.to_string(),
            character: text("name"),
            level: p["level"]
                .as_u64()
                .map_or(0, |l| u32::try_from(l).unwrap_or(u32::MAX)),
            ip: text("ip"),
            device: text("device"),
            bot: p["bot"].as_str().is_some_and(|b| !b.is_empty()),
        });
    }
    Some((online, ids))
}

/// A request id for paying `account` in `minute`: by its id when the
/// server gave one, else by its name kept to the characters an id may hold.
fn request_id(account: &str, id: Option<u64>, minute: u64) -> String {
    let who = match id {
        Some(id) => id.to_string(),
        None => account
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(32)
            .collect(),
    };
    format!("of-sph-{who}-{minute}")
}

/// The rule, what has been earned, and the server it pays through.
pub struct Rewarder {
    rule: Mutex<SilkPerHour>,
    earnings: Mutex<Earnings>,
    said: Mutex<String>,
    hub: Arc<Hub>,
    control: Option<Control>,
}

impl Rewarder {
    /// A rewarder for `rule`, paying through `control`.
    pub fn new(hub: Arc<Hub>, control: Option<Control>, rule: SilkPerHour) -> Arc<Rewarder> {
        Arc::new(Rewarder {
            rule: Mutex::new(rule),
            earnings: Mutex::new(Earnings::default()),
            said: Mutex::new(String::new()),
            hub,
            control,
        })
    }

    /// Puts a new rule in force (a reload). A changed rule starts every
    /// count again.
    pub fn set(&self, rule: SilkPerHour) {
        let mut now = guard(&self.rule);
        if *now != rule {
            guard(&self.earnings).clear();
            *now = rule;
        }
    }

    /// The rule in force, and how many accounts are earning.
    pub fn state(&self) -> Value {
        let rule = guard(&self.rule).clone();
        json!({
            "on": rule.on() && self.control.is_some(),
            "rule": rule,
            "earning": guard(&self.earnings).earning(),
        })
    }

    /// Says a trouble in the log once, until it changes.
    fn say(&self, what: String) {
        let mut said = guard(&self.said);
        if *said != what {
            if !what.is_empty() {
                tracing::warn!("silk per hour: {what}");
            }
            *said = what;
        }
    }

    /// One minute: reads who is in the world and pays whoever is due.
    pub async fn tick(&self, now_unix: u64) {
        let rule = guard(&self.rule).clone();
        if !rule.on() {
            guard(&self.earnings).clear();
            return;
        }
        let Some(control) = &self.control else {
            self.say(
                "it pays through the game server's control API, which is not set up ([control])"
                    .to_string(),
            );
            return;
        };
        let answer = match control.call("GET", "players", None).await {
            Ok(answer) if answer.status == 200 => answer,
            // A minute that cannot be read is not counted, for anyone.
            Ok(answer) => {
                self.say(format!("the player list answered {}", answer.status));
                return;
            }
            Err(e) => {
                self.say(format!(
                    "the player list could not be read: {}",
                    trouble(&e)
                ));
                return;
            }
        };
        let Some((online, ids)) = read_players(&answer.body) else {
            self.say("the player list is not what was expected".to_string());
            return;
        };
        self.say(String::new());
        let due = guard(&self.earnings).minute(&rule, &online);
        if due.is_empty() {
            return;
        }
        let minute = now_unix / 60;
        let (mut paid, mut failed) = (Vec::new(), Vec::new());
        for account in due {
            let body = json!({
                "account": account,
                "amount": rule.amount,
                "kind": rule.balance.as_str(),
                "reason": "silk per hour",
                "request_id": request_id(&account, ids.get(&account).copied(), minute),
            })
            .to_string();
            match control.call("POST", "silk", Some(body.as_bytes())).await {
                Ok(answer) if (200..300).contains(&answer.status) => paid.push(account),
                Ok(answer) => failed.push(format!(
                    "{account}: {}",
                    crate::api::control_message(&answer.body)
                        .unwrap_or_else(|| format!("the game server answered {}", answer.status))
                )),
                Err(e) => failed.push(format!("{account}: {}", trouble(&e))),
            }
        }
        let count = u32::try_from(paid.len()).unwrap_or(u32::MAX);
        paid.truncate(NAMED_MAX);
        failed.truncate(FAILED_MAX);
        self.hub.emit(Event::SilkPerHour {
            accounts: paid,
            paid: count,
            amount: rule.amount,
            balance: rule.balance.as_str(),
            failed,
        });
    }
}

/// A hand-out's id for one account: the hand-out's own id, shortened to a
/// hash so the whole fits in 64 bytes, and the account.
fn handout_id(batch: &str, account: &str, id: Option<u64>) -> String {
    // FNV-1a: stable, and only to tell hand-outs apart.
    let hash = batch.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let who = request_id(account, id, 0);
    let who = who.trim_start_matches("of-sph-").trim_end_matches("-0");
    format!("of-all-{:012x}-{who}", hash & 0xffff_ffff_ffff)
}

impl Rewarder {
    /// Gives `handout` to everyone in the world now, for `by`; or, with
    /// `dry_run`, says who would get it. `Err` when the game server cannot
    /// be asked.
    pub async fn hand_out(&self, handout: &Handout, by: &str) -> Result<Value, String> {
        let Some(control) = &self.control else {
            return Err("the game server's control API is not set up ([control])".to_string());
        };
        let answer = match control.call("GET", "players", None).await {
            Ok(answer) if answer.status == 200 => answer,
            Ok(answer) => return Err(format!("the player list answered {}", answer.status)),
            Err(e) => {
                return Err(format!(
                    "the player list could not be read: {}",
                    trouble(&e)
                ))
            }
        };
        let Some((online, ids)) = read_players(&answer.body) else {
            return Err("the player list is not what was expected".to_string());
        };
        let chosen = handout.who(&online);
        if handout.dry_run {
            let names: Vec<&str> = chosen
                .iter()
                .take(NAMED_MAX)
                .map(|p| p.account.as_str())
                .collect();
            return Ok(json!({ "would": chosen.len(), "online": online.len(), "accounts": names }));
        }
        if chosen.len() > HANDOUT_MAX {
            return Err(format!(
                "{} players: one hand-out reaches at most {HANDOUT_MAX}",
                chosen.len()
            ));
        }
        let what = match (&handout.silk, &handout.item) {
            (Some(silk), _) => format!("{} {}", silk.amount, silk.balance.as_str()),
            (_, Some(item)) => format!(
                "{}{}{}",
                if item.count > 1 {
                    format!("{} x ", item.count)
                } else {
                    String::new()
                },
                item.item.trim(),
                if item.plus > 0 {
                    format!(" +{}", item.plus)
                } else {
                    String::new()
                }
            ),
            _ => return Err("give silk or an item".to_string()),
        };
        let reason = if handout.reason.trim().is_empty() {
            "for everyone online".to_string()
        } else {
            handout.reason.trim().to_string()
        };
        let (mut given, mut already, mut failed, mut failures) =
            (Vec::new(), 0u32, Vec::new(), 0u32);
        for p in chosen {
            let id = handout_id(
                &handout.request_id,
                &p.account,
                ids.get(&p.account).copied(),
            );
            let (route, body) = match (&handout.silk, &handout.item) {
                (Some(silk), _) => (
                    "silk",
                    json!({ "account": p.account, "amount": silk.amount, "kind": silk.balance.as_str(),
                            "reason": reason, "request_id": id }),
                ),
                (_, Some(item)) => {
                    let mut body = json!({ "character": p.character, "item": item.item.trim(),
                                           "count": item.count, "request_id": id });
                    if item.plus > 0 {
                        body["plus"] = json!(item.plus);
                    }
                    ("items", body)
                }
                _ => unreachable!("checked above"),
            };
            match control
                .call("POST", route, Some(body.to_string().as_bytes()))
                .await
            {
                Ok(answer) if (200..300).contains(&answer.status) => {
                    let duplicate = serde_json::from_slice::<Value>(&answer.body)
                        .is_ok_and(|v| v["duplicate"] == true);
                    if duplicate {
                        already += 1;
                    } else {
                        given.push(p.account.clone());
                    }
                }
                Ok(answer) => {
                    failures += 1;
                    failed.push(format!(
                        "{}: {}",
                        p.account,
                        crate::api::control_message(&answer.body).unwrap_or_else(|| format!(
                            "the game server answered {}",
                            answer.status
                        ))
                    ));
                }
                Err(e) => {
                    failures += 1;
                    failed.push(format!("{}: {}", p.account, trouble(&e)));
                }
            }
        }
        let count = u32::try_from(given.len()).unwrap_or(u32::MAX);
        let mut named = given;
        named.truncate(NAMED_MAX);
        failed.truncate(FAILED_MAX);
        self.hub.emit(Event::Handout {
            by: by.to_string(),
            what: what.clone(),
            given: count,
            already,
            accounts: named.clone(),
            failed: failed.clone(),
        });
        Ok(
            json!({ "what": what, "given": count, "already": already, "failures": failures,
                   "failed": failed, "accounts": named }),
        )
    }
}

/// Counts a minute every minute until `until` completes. The first comes a
/// minute after the start.
pub async fn run(rewarder: Arc<Rewarder>, until: impl std::future::Future<Output = ()>) {
    tokio::pin!(until);
    let mut every = tokio::time::interval(Duration::from_secs(60));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    every.tick().await;
    loop {
        tokio::select! {
            () = &mut until => return,
            _ = every.tick() => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                rewarder.tick(now).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_player_list() {
        let body = br#"{"players": [
            {"name": "Aria", "account": "bob", "account_id": 7, "level": 41, "ip": "198.51.100.1", "device": "a0b1c2d3e4f5", "bot": "builtin"},
            {"name": "Bram", "account": "amy", "level": 9, "ip": "198.51.100.2", "device": "-"},
            {"name": "Ghost"}]}"#;
        let (online, ids) = read_players(body).unwrap();
        assert_eq!(online.len(), 2);
        assert_eq!(online[0].account, "bob");
        assert_eq!(online[0].level, 41);
        assert!(online[0].bot);
        assert!(!online[1].bot);
        assert_eq!(online[1].device.as_deref(), Some("-"));
        assert_eq!(ids.get("bob"), Some(&7));
        assert!(read_players(b"[]").is_none());
    }

    #[test]
    fn handout_ids_are_by_handout_and_account() {
        let a = handout_id("panel-abc", "bob", Some(7));
        assert!(a.starts_with("of-all-") && a.ends_with("-7"), "{a}");
        assert_eq!(a, handout_id("panel-abc", "bob", Some(7)));
        assert_ne!(a, handout_id("panel-abd", "bob", Some(7)));
        let long = handout_id(&"x".repeat(64), &"y".repeat(200), None);
        assert!(long.len() <= 64, "{long}");
        assert!(long
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-')));
    }

    #[test]
    fn request_ids_are_by_account_and_minute() {
        assert_eq!(request_id("bob", Some(7), 100), "of-sph-7-100");
        assert_eq!(request_id("b o/b", None, 100), "of-sph-bob-100");
        let long = "x".repeat(200);
        assert!(request_id(&long, None, u64::MAX).len() <= 64);
    }
}
